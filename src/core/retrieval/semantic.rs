//! Optional, local embeddings. The live outline is always the source of the
//! excerpt. A removed or edited block cannot be resurrected by the index.
use super::{FileFingerprint, MAX_SEEDS, Note, WorkspaceCache, allowed};
use std::collections::HashMap;
use std::sync::Arc;

/// Character offset within the trimmed outline, then a unit vector.
pub type NoteVectors = HashMap<FileFingerprint, Vec<(usize, Arc<[f32]>)>>;

#[derive(Clone, Copy, Debug)]
pub struct SemanticQuery<'a> {
    pub vectors: &'a NoteVectors,
    pub question: &'a [f32],
}

pub(crate) fn blocks(cache: &WorkspaceCache) -> HashMap<FileFingerprint, String> {
    // Refresh needs outline text only. Do not build date/topic projections
    // (including every descendant link) just to check for changed embeddings.
    let mut blocks = HashMap::new();
    for page in cache.pages().values().filter(|p| allowed(&p.page_id)) {
        for block in &page.blocks {
            if let Ok(raw) = block.block_span.slice(&page.text) {
                let text = raw.trim();
                if !text.is_empty() {
                    blocks
                        .entry(FileFingerprint::from_text(text))
                        .or_insert_with(|| text.to_owned());
                }
            }
        }
    }
    blocks
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.;
    }
    a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>()
}

impl SemanticQuery<'_> {
    fn chunks(&self, note: &Note) -> &[(usize, Arc<[f32]>)] {
        self.vectors
            .get(&FileFingerprint::from_text(note.text))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Compare two source notes directly for "more like this" and untagged follow-ups.
    pub(super) fn related(&self, a: &Note, b: &Note) -> bool {
        let left = self.chunks(a);
        let right = self.chunks(b);
        left.iter()
            .any(|(_, x)| right.iter().any(|(_, y)| dot(x, y) >= 0.73))
    }

    /// Keep the first two lexical hits when available, filling any vacant
    /// slots with similarly strong paraphrases. Nearest-neighbour
    /// search always returns something, even when the new subject is absent.
    /// Gate on similarity and separation to allow an empty result. Thresholds
    /// are specific to the bundled normalized E5 Korean v2 model.
    pub(super) fn augment(
        &self,
        notes: &[Note],
        seeds: &mut Vec<usize>,
        text: &str,
    ) -> HashMap<usize, usize> {
        let mut matches: Vec<(f32, usize, usize)> = Vec::with_capacity(MAX_SEEDS);
        for (i, n) in notes.iter().enumerate() {
            if let Some((score, offset)) = self
                .chunks(n)
                .iter()
                .map(|(start, vector)| (dot(vector, self.question), *start))
                // SQLite reload and worker batches can deliver windows in
                // different orders. Prefer the earliest equally strong excerpt.
                .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
            {
                let pos = matches.partition_point(|m| m.0 >= score);
                if pos < MAX_SEEDS && score.is_finite() {
                    matches.truncate(MAX_SEEDS - 1);
                    matches.insert(pos, (score, i, offset));
                }
            }
        }
        let mut offsets = HashMap::new();
        let Some(&(top, best, _)) = matches.first() else {
            return offsets;
        };
        // A translation often scores lower than a same-language match. Require a
        // distinct winner before accepting that weaker signal.
        let korean = |text: &str| text.chars().any(|ch| ('가'..='힣').contains(&ch));
        let translated = korean(text) != korean(notes[best].text);
        let margin = matches.get(1).map_or(0., |m| top - m.0);
        let confident = top >= 0.60
            || top >= 0.55 && margin >= 0.06
            || translated && top >= 0.48 && margin >= 0.015;
        if !confident {
            return offsets;
        }
        for (rank, (score, i, offset)) in matches.into_iter().enumerate() {
            if rank > 0 && (score < 0.62 || score < top - 0.035) {
                break;
            }
            if rank >= 2 && seeds.len() == MAX_SEEDS {
                break;
            }
            let position = (rank + 1).min(seeds.len());
            if let Some(current) = seeds.iter().position(|&index| index == i) {
                if current <= position {
                    continue;
                }
                seeds.remove(current);
            } else {
                offsets.insert(i, offset);
            }
            seeds.insert(position, i);
            seeds.truncate(MAX_SEEDS);
        }
        offsets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::retrieval::tests::file;

    #[test]
    fn strong_paraphrases_fill_four_slots_without_displacing_the_first_two_literal_hits() {
        let cache = WorkspaceCache::from_pages([file(
            "pages/Topic.md",
            "- apple\n- pear\n- mango\n- lime\n- literal\n- second",
        )]);
        let notes = super::super::collect(&cache, None, None);
        let vectors = notes
            .iter()
            .take(4)
            .map(|n| {
                (
                    FileFingerprint::from_text(n.text),
                    vec![(0, Arc::<[f32]>::from([1., 0.]))],
                )
            })
            .collect();
        let search = SemanticQuery {
            vectors: &vectors,
            question: &[1., 0.],
        };
        let mut seeds = vec![];
        search.augment(&notes, &mut seeds, "fruits");
        assert_eq!(seeds, [0, 1, 2, 3]);
        let mut mixed = vec![4, 5];
        search.augment(&notes, &mut mixed, "fruits");
        assert_eq!(mixed, [4, 0, 1, 5]);
        let mut overlap = vec![4, 5, 3, 0];
        search.augment(&notes, &mut overlap, "fruits");
        assert_eq!(overlap, [4, 0, 1, 5]);
    }

    #[test]
    fn equally_scored_windows_keep_the_same_excerpt_across_reload() {
        let cache = WorkspaceCache::from_pages([file("pages/Topic.md", "- sample")]);
        let notes = super::super::collect(&cache, None, None);
        let mut vectors = NoteVectors::from([(
            FileFingerprint::from_text(notes[0].text),
            vec![(320, Arc::from([1.0, 0.])), (0, Arc::from([1.0, 0.]))],
        )]);
        for _ in 0..2 {
            let search = SemanticQuery {
                vectors: &vectors,
                question: &[1., 0.],
            };
            assert_eq!(
                search.augment(&notes, &mut Vec::new(), "question").get(&0),
                Some(&0)
            );
            vectors.values_mut().next().unwrap().reverse();
        }
    }
}
