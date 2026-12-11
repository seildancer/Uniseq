use super::{PageId, PageLocation, WorkspaceCache};
use std::collections::BTreeSet;

#[cfg(test)]
mod evaluation;

#[derive(Debug)]
pub struct NoteEvidence {
    pub source: String,
    pub reason: &'static str,
    pub text: String,
    pub trimmed: bool,
}

struct Note<'a> {
    page: &'a PageId,
    date: Option<&'a str>,
    offset: usize,
    text: &'a str,
    topics: BTreeSet<&'a PageId>,
}

fn collect(cache: &WorkspaceCache) -> Vec<Note<'_>> {
    let mut notes = Vec::new();
    for page in cache.pages().values() {
        let date = match &page.location {
            PageLocation::Stream { stream_name }
                if stream_name.as_str().eq_ignore_ascii_case("diary") =>
            {
                continue;
            }
            PageLocation::Stream { .. } => Some(page.title.as_str()),
            PageLocation::Pages => None,
        };
        // Keep an outline and its children together, even if several tags point to it.
        for block in &page.blocks {
            let span = block.block_span;
            let Ok(text) = span.slice(&page.text) else {
                continue;
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let mut topics = BTreeSet::new();
            if date.is_none() {
                topics.insert(&page.page_id);
            }
            topics.extend(
                block
                    .outgoing_refs_recursive()
                    .map(|r| &r.target_page_id)
                    .filter(|id| id.is_page_backed()),
            );
            notes.push(Note {
                page: &page.page_id,
                date,
                offset: span.start(),
                text,
                topics,
            });
        }
    }
    notes
}

// Seed ranking is independent of the graph walk. A semantic index can supply
// ranked block IDs here without changing how supporting evidence is selected.
fn seeds(notes: &[Note], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let terms: BTreeSet<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .map(|word| {
            for suffix in [
                "에서는",
                "에서",
                "으로",
                "은",
                "는",
                "이",
                "가",
                "을",
                "를",
                "의",
            ] {
                if let Some(base) = word.strip_suffix(suffix) {
                    if base.chars().count() >= 2 {
                        return base;
                    }
                }
            }
            word
        })
        .filter(|w| {
            w.chars().count() >= 2
                && !matches!(
                    *w,
                    "what"
                        | "the"
                        | "how"
                        | "was"
                        | "did"
                        | "and"
                        | "for"
                        | "about"
                        | "어떻게"
                        | "알려줘"
                        | "관련"
                        | "이후"
                        | "이전"
                )
        })
        .take(24)
        .collect();
    let mut scores = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        let text = n.text.to_lowercase();
        let path = n
            .page
            .page_hierarchy_display()
            .unwrap_or_default()
            .to_lowercase();
        let score: usize = terms
            .iter()
            .map(|w| {
                if text.contains(w) {
                    3
                } else if path.contains(w) {
                    2
                } else {
                    0
                }
            })
            .sum();
        if score > 0 {
            scores.push((std::cmp::Reverse(score), std::cmp::Reverse(n.date), i));
        }
    }
    scores.sort_unstable();
    scores.into_iter().take(4).map(|(_, _, i)| i).collect()
}

fn expand(notes: &[Note], seeds: &[usize]) -> Vec<(usize, &'static str)> {
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    let mut add = |i, reason| {
        if seen.insert(i) {
            selected.push((i, reason));
        }
    };
    for &i in seeds {
        add(i, "match");
    }
    for &i in seeds {
        let seed = &notes[i];
        let ancestors: BTreeSet<_> = seed.topics.iter().flat_map(|id| id.ancestors()).collect();
        let mut related = Vec::new();
        for (j, n) in notes.iter().enumerate() {
            if i == j {
                continue;
            }
            let direct = !seed.topics.is_disjoint(&n.topics);
            if direct
                || n.topics.iter().any(|id| {
                    ancestors.contains(*id)
                        || id
                            .ancestors()
                            .iter()
                            .any(|parent| seed.topics.contains(parent))
                })
            {
                related.push((!direct, j));
            }
        }
        // Prefer exact shared tags over broader parent/descendant relationships.
        for broader in [false, true] {
            let mut group = related
                .iter()
                .filter(|(b, _)| *b == broader)
                .map(|&(_, j)| j);
            let dated = group.clone().filter_map(|j| Some((notes[j].date?, j)));
            let reason = if broader {
                "page hierarchy"
            } else {
                "shared topic"
            };
            if let Some((_, j)) = dated
                .clone()
                .filter(|(d, _)| seed.date.is_none_or(|s| *d < s))
                .max()
            {
                add(j, reason);
            }
            if let Some((_, j)) = dated
                .filter(|(d, _)| seed.date.is_none_or(|s| *d > s))
                .min()
            {
                add(j, reason);
            }
            let mut pages = BTreeSet::new();
            for j in group
                .clone()
                .filter(|&j| notes[j].date.is_none() && pages.insert(notes[j].page))
                .take(3)
            {
                add(j, reason);
            }
            if let Some(j) =
                group.find_map(|j| (notes[j].date == seed.date && seed.date.is_some()).then_some(j))
            {
                add(j, reason);
            }
        }
    }
    selected.truncate(20);
    selected
}

pub(super) fn retrieve(cache: &WorkspaceCache, query: &str) -> Vec<NoteEvidence> {
    let notes = collect(cache);
    expand(&notes, &seeds(&notes, query))
        .into_iter()
        .map(|(i, reason)| {
            let note = &notes[i];
            let text: String = note.text.chars().take(2400).collect();
            NoteEvidence {
                source: format!(
                    "{} @{}",
                    note.page.canonical_identity_display(),
                    note.offset
                ),
                reason,
                trimmed: text.len() < note.text.len(),
                text,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, parse_blocks};

    fn file(path: &str, text: &str) -> Page {
        let id = PageId::from_workspace_path(path).unwrap();
        let location = id.location().clone();
        Page::new_in_location(id, location, text)
            .unwrap()
            .with_blocks(parse_blocks(text).unwrap())
    }

    #[test]
    fn expands_across_streams_and_hierarchy_without_leaking_unrelated_blocks() {
        let cache = WorkspaceCache::from_pages([
            file("pages/Project.md", "- overview"),
            file("pages/Project___Search.md", "- design"),
            file(
                "work/2026_01_04.md",
                "- 검색엔진 [[Project/Search]] [[Project]]\n  - details\n- unrelated",
            ),
            file("work/2026_01_01.md", "- stale [[Project/Search]]"),
            file("ideas/2026_01_02.md", "- before [[Project/Search]]"),
            file("work/2026_01_05.md", "- after [[Project/Search]]"),
            file(
                "diary/2026_01_03.md",
                "- 검색엔진 secret [[Project/Search]]",
            ),
        ]);
        let hits = retrieve(&cache, "검색엔진은 어떻게 바뀌었어?");
        assert!(hits[0].text.contains("details"));
        for expected in ["before", "after", "overview", "design", "검색엔진"] {
            assert_eq!(
                hits.iter().filter(|h| h.text.contains(expected)).count(),
                1,
                "{expected}: {hits:?}"
            );
        }
        for excluded in ["stale", "secret", "unrelated"] {
            assert!(!hits.iter().any(|h| h.text.contains(excluded)));
        }
        assert!(retrieve(&cache, "secret").is_empty());
    }

    #[test]
    fn parent_query_finds_dated_descendant_evidence() {
        let cache = WorkspaceCache::from_pages([
            file("pages/Project.md", "- roadmap"),
            file("ideas/2026_01_02.md", "- proposal [[Project/Search]]"),
        ]);
        let hits = retrieve(&cache, "roadmap");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].reason, "page hierarchy");
    }
}
