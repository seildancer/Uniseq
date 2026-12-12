//! Optional semantic ranking. The live outline is always the source of the
//! excerpt. A removed or edited block cannot be resurrected by the index.
use super::{FileFingerprint, MAX_SEEDS, Note, WorkspaceCache, allowed};
use std::collections::HashMap;
use std::sync::Arc;

// Without a similarity floor nearest-neighbour search would always return a
// candidate, including for questions unrelated to this workspace. Re-evaluate
// this model setting when the embedding model or dimensionality changes.
const MIN_COSINE: f32 = 0.30;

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

    pub(super) fn related(&self, a: &Note, b: &Note) -> bool {
        let right = self.chunks(b);
        self.chunks(a)
            .iter()
            .any(|(_, x)| right.iter().any(|(_, y)| dot(x, y) >= MIN_COSINE))
    }

    /// Fuse short, independently ranked BM25 and vector lists. Scores from the
    /// two engines are not comparable. Reserve the strongest two lexical hits
    /// so exact names and codes survive even when paraphrases rank highly.
    pub(super) fn augment(&self, notes: &[Note], seeds: &mut Vec<usize>) -> HashMap<usize, usize> {
        let mut matches: Vec<(f32, usize, usize)> = Vec::with_capacity(MAX_SEEDS);
        for (i, n) in notes.iter().enumerate() {
            if let Some((score, offset)) = self
                .chunks(n)
                .iter()
                .map(|(start, vector)| (dot(vector, self.question), *start))
                .filter(|(score, _)| score.is_finite() && *score >= MIN_COSINE)
                .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
            {
                let pos = matches.partition_point(|m| m.0 >= score);
                if pos < MAX_SEEDS {
                    matches.truncate(MAX_SEEDS - 1);
                    matches.insert(pos, (score, i, offset));
                }
            }
        }

        // Reciprocal rank fusion, with lexical order breaking score ties.
        let mut fused: Vec<(usize, f32)> = Vec::new();
        let semantic: Vec<_> = matches.iter().map(|&(_, i, _)| i).collect();
        for list in [seeds.as_slice(), semantic.as_slice()] {
            for (rank, &id) in list.iter().enumerate() {
                let weight = 1. / (60. + (rank + 1) as f32);
                if let Some((_, score)) = fused.iter_mut().find(|(i, _)| *i == id) {
                    *score += weight;
                } else {
                    fused.push((id, weight));
                }
            }
        }
        fused.sort_by(|a, b| b.1.total_cmp(&a.1));
        // Only pure semantic additions need vector offsets. Lexical results
        // should keep their term-based snippet and verified Page provenance.
        let mut offsets: HashMap<_, _> = matches
            .into_iter()
            .filter(|(_, i, _)| !seeds.contains(i))
            .map(|(_, i, start)| (i, start))
            .collect();
        seeds.truncate(2);
        for (i, _) in fused {
            if seeds.len() == MAX_SEEDS {
                break;
            }
            if !seeds.contains(&i) {
                seeds.push(i);
            }
        }
        offsets.retain(|i, _| seeds.contains(i));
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
        let notes = super::super::collect(&cache);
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
        search.augment(&notes, &mut seeds);
        assert_eq!(seeds, [0, 1, 2, 3]);
        let mut mixed = vec![4, 5];
        search.augment(&notes, &mut mixed);
        assert_eq!(mixed, [4, 5, 0, 1]);
        let mut overlap = vec![4, 5, 3, 0];
        search.augment(&notes, &mut overlap);
        assert_eq!(overlap, [4, 5, 0, 3]);
    }

    #[test]
    fn unrelated_vectors_never_replace_direct_matches() {
        let cache = WorkspaceCache::from_pages([file("pages/Topic.md", "- 첫 번째\n- second")]);
        let notes = super::super::collect(&cache);
        let vectors = NoteVectors::from([
            (
                FileFingerprint::from_text(notes[0].text),
                vec![(0, Arc::from([0., 1.]))],
            ),
            (
                FileFingerprint::from_text(notes[1].text),
                vec![(0, Arc::from([1., 0.]))],
            ),
        ]);
        let search = SemanticQuery {
            vectors: &vectors,
            question: &[-1., 0.],
        };
        let mut direct = vec![0];
        assert!(search.augment(&notes, &mut direct).is_empty());
        assert_eq!(direct, [0]);
        assert!(!search.related(&notes[0], &notes[1]));
    }

    #[test]
    fn equally_scored_windows_keep_the_same_excerpt_across_reload() {
        let cache = WorkspaceCache::from_pages([file("pages/Topic.md", "- sample")]);
        let notes = super::super::collect(&cache);
        let mut vectors = NoteVectors::from([(
            FileFingerprint::from_text(notes[0].text),
            vec![(320, Arc::from([1.0, 0.])), (0, Arc::from([1.0, 0.]))],
        )]);
        for _ in 0..2 {
            let search = SemanticQuery {
                vectors: &vectors,
                question: &[1., 0.],
            };
            assert_eq!(search.augment(&notes, &mut Vec::new()).get(&0), Some(&0));
            vectors.values_mut().next().unwrap().reverse();
        }
    }
}
