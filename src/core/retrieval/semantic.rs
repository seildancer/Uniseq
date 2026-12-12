//! Optional, local embeddings. The live outline is always the source of the
//! excerpt. A removed or edited block cannot be resurrected by the index.
use super::{FileFingerprint, Note, WorkspaceCache, collect};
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
    collect(cache, None, None)
        .into_iter()
        .map(|n| (FileFingerprint::from_text(n.text), n.text.to_owned()))
        .collect()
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

    /// Reserve at most two seed slots for strong paraphrases. Nearest-neighbour
    /// search always returns something, even when the new subject is absent.
    /// Gate on similarity and separation to allow an empty result. Thresholds
    /// are specific to the bundled normalized E5 Korean v2 model.
    pub(super) fn augment(
        &self,
        notes: &[Note],
        seeds: &mut Vec<usize>,
        text: &str,
    ) -> HashMap<usize, usize> {
        // Only the winner and runner-up participate in confidence and fusion.
        let mut matches: Vec<(f32, usize, usize)> = Vec::with_capacity(2);
        for (i, n) in notes.iter().enumerate() {
            if let Some((score, offset)) = self
                .chunks(n)
                .iter()
                .map(|(start, vector)| (dot(vector, self.question), *start))
                .max_by(|a, b| a.0.total_cmp(&b.0))
            {
                let pos = matches.partition_point(|m| m.0 >= score);
                if pos < 2 && score.is_finite() {
                    matches.truncate(1);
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
        for (rank, (score, i, offset)) in matches.into_iter().take(2).enumerate() {
            if rank > 0 && (score < 0.62 || score < top - 0.035) {
                break;
            }
            if !seeds.contains(&i) {
                let position = (rank + 1).min(seeds.len());
                seeds.insert(position, i);
                seeds.truncate(4);
                offsets.insert(i, offset);
            }
        }
        offsets
    }
}
