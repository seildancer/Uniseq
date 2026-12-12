use super::{FileFingerprint, Page, PageId, PageLocation, SourceSpan, WorkspaceCache};
use chrono::NaiveDate;
use query::{FollowUp, Query};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod evaluation;
mod expansion;
pub(super) mod explore;
mod lexical;
pub(super) use lexical::Lexical;
pub use lexical::rank_statements;
mod query;
mod ranking;
mod semantic;
pub(super) use semantic::blocks as embedding_blocks;
pub use semantic::{NoteVectors, SemanticQuery};

const MAX_SEEDS: usize = 4;
const MAX_NOTES: usize = 64;
const MAX_EXAMPLES: usize = 20;
const EXCERPT_CHARS: usize = 2400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteLocator {
    pub page_id: PageId,
    pub offset: usize,
    pub fingerprint: FileFingerprint,
}

#[derive(Debug)]
pub struct NoteEvidence {
    pub locator: NoteLocator,
    pub reason: &'static str,
    pub text: String,
    pub trimmed: bool,
}

#[derive(Clone, Debug)]
pub struct NoteQuery<'a> {
    pub question: &'a str,
    pub today: NaiveDate,
    pub current_page: Option<&'a PageId>,
    /// Last editor cursor in UTF-8 bytes. A missing cursor may mean an ambiguous Stream.
    pub cursor: Option<usize>,
    pub current_revision: Option<FileFingerprint>,
    pub anchor: Option<&'a NoteLocator>,
    pub semantic: Option<SemanticQuery<'a>>,
}

impl<'a> NoteQuery<'a> {
    pub fn new(question: &'a str, today: NaiveDate) -> Self {
        Self {
            question,
            today,
            current_page: None,
            cursor: None,
            current_revision: None,
            anchor: None,
            semantic: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct NoteSearch {
    pub notes: Vec<NoteEvidence>,
    pub period: Option<(NaiveDate, NaiveDate)>,
    pub aggregate: Option<TopicCounts>,
    pub truncated: bool,
    pub needs_target: bool,
    /// Explicit backlinks allow only the selected Page's references, including an empty set.
    pub linked_only: bool,
    /// Most specific Page links from a revalidated follow-up anchor.
    pub thread_topics: BTreeSet<PageId>,
}

#[derive(Debug)]
pub struct TopicCounts {
    pub total: usize,
    pub untagged: usize,
    pub topics: Vec<(PageId, usize)>,
}

struct Note<'a> {
    page: &'a PageId,
    date: Option<NaiveDate>,
    span: SourceSpan,
    block: &'a super::Block,
    text_start: usize,
    text: &'a str,
    topics: BTreeSet<&'a PageId>,
}

impl Note<'_> {
    fn link_to(&self, target: &PageId) -> Option<SourceSpan> {
        self.block.outgoing_refs_recursive().find_map(|r| {
            let id = &r.target_page_id;
            (id.is_page_backed() && id.segments().starts_with(target.segments()))
                .then_some(r.ref_span)
        })
    }
}

fn allowed(page: &PageId) -> bool {
    !matches!(page.location(), PageLocation::Stream { stream_name }
        if stream_name.as_str().eq_ignore_ascii_case("diary"))
}

fn collect<'a>(
    cache: &'a WorkspaceCache,
    period: Option<(NaiveDate, NaiveDate)>,
    only_page: Option<&PageId>,
) -> Vec<Note<'a>> {
    let mut notes = Vec::new();
    for page in cache
        .pages()
        .values()
        .filter(|page| allowed(&page.page_id) && only_page.is_none_or(|id| id == &page.page_id))
    {
        let date = match &page.location {
            PageLocation::Stream { .. } => NaiveDate::parse_from_str(&page.title, "%Y_%m_%d").ok(),
            PageLocation::Pages => None,
        };
        if period.is_some_and(|(start, end)| date.is_none_or(|d| !(start..=end).contains(&d))) {
            continue;
        }
        // Keep an outline and its children together, even if several tags point to it.
        for block in &page.blocks {
            let span = block.block_span;
            let Ok(text) = span.slice(&page.text) else {
                continue;
            };
            let trimmed = text.trim_start();
            let text_start = span.start() + (text.len() - trimmed.len());
            let text = trimmed.trim_end();
            if text.is_empty() {
                continue;
            }
            let mut topics = BTreeSet::new();
            if page.page_id.is_page_backed() {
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
                span,
                block,
                text_start,
                text,
                topics,
            });
        }
    }
    notes
}

// Never jump to an arbitrary block just because its offset was reused. When a
// file moves, accept only a unique match in the accessible workspace.
pub(super) fn resolve<'a>(
    cache: &'a WorkspaceCache,
    locator: &NoteLocator,
) -> Option<(&'a Page, SourceSpan)> {
    if !allowed(&locator.page_id) {
        return None;
    }
    let original = cache.page(&locator.page_id);
    let matches = |page: &Page, span: SourceSpan| {
        span.slice(&page.text).is_ok_and(|raw| {
            let text = raw.trim();
            text.len() == locator.fingerprint.len_bytes()
                && FileFingerprint::from_text(text) == locator.fingerprint
        })
    };
    if let Some(page) = original
        && let Some(block) = page
            .blocks
            .iter()
            .find(|b| b.block_span.start() == locator.offset && matches(page, b.block_span))
    {
        return Some((page, block.block_span));
    }
    let mut found = None;
    for page in cache.pages().values().filter(|p| {
        allowed(&p.page_id) && original.is_none_or(|original| original.page_id == p.page_id)
    }) {
        for block in &page.blocks {
            let span = block.block_span;
            if !matches(page, span) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some((page, span));
        }
    }
    found
}

fn evidence(note: &Note, reason: &'static str, terms: &[String]) -> NoteEvidence {
    evidence_at(note, reason, terms, None)
}

fn evidence_at(
    note: &Note,
    reason: &'static str,
    terms: &[String],
    position: Option<usize>,
) -> NoteEvidence {
    let locator = NoteLocator {
        page_id: note.page.clone(),
        offset: note.span.start(),
        fingerprint: FileFingerprint::from_text(note.text),
    };
    let len = note.text.chars().count();
    let trimmed = len > EXCERPT_CHARS;
    let text = if trimmed {
        let lower = note.text.to_lowercase();
        let hit = terms.iter().find_map(|term| lower.find(term)).unwrap_or(0);
        let start = position
            .unwrap_or_else(|| lower[..hit].chars().count())
            .saturating_sub(EXCERPT_CHARS / 3)
            .min(len - EXCERPT_CHARS);
        note.text.chars().skip(start).take(EXCERPT_CHARS).collect()
    } else {
        note.text.to_owned()
    };
    NoteEvidence {
        locator,
        reason,
        text,
        trimmed,
    }
}

fn count_topics(notes: &[&Note]) -> TopicCounts {
    let mut counts = BTreeMap::new();
    for note in notes {
        // The containing Page contributes to matching, but is not itself
        // an outgoing link. Count only distinct references in the outline.
        let targets: BTreeSet<_> = note
            .block
            .outgoing_refs_recursive()
            .map(|r| &r.target_page_id)
            .filter(|id| id.is_page_backed())
            .collect();
        for topic in targets {
            *counts.entry(topic).or_insert(0) += 1;
        }
    }
    let mut topics: Vec<_> = counts.into_iter().collect();
    topics.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    TopicCounts {
        total: notes.len(),
        untagged: notes.iter().filter(|n| n.topics.is_empty()).count(),
        topics: topics
            .into_iter()
            .take(10)
            .map(|(t, n)| (t.clone(), n))
            .collect(),
    }
}

fn ordered<'a>(
    mut notes: Vec<&'a Note<'a>>,
    reason: &'static str,
    terms: &[String],
    result: &mut NoteSearch,
) {
    notes.sort_by_key(|note| note.date);
    let cap = if result.aggregate.is_some() {
        MAX_EXAMPLES
    } else {
        MAX_NOTES
    };
    result.truncated = notes.len() > cap;
    // Sample the entire time range, including both ends, after computing totals.
    for i in 0..notes.len().min(cap) {
        let index = if result.truncated {
            i * (notes.len() - 1) / (cap - 1)
        } else {
            i
        };
        let note = notes[index];
        let position = if result.linked_only && note.text.len() > EXCERPT_CHARS {
            result
                .thread_topics
                .first()
                .and_then(|target| note.link_to(target))
                .and_then(|span| span.start().checked_sub(note.text_start))
                .and_then(|offset| note.text.get(..offset))
                .map(|before| before.chars().count())
        } else {
            None
        };
        result
            .notes
            .push(evidence_at(note, reason, terms, position));
    }
}

// Keep the same strict bounds for the local pass and any subsequent tool
// call, including comparisons whose anchor lies outside the requested range.
fn anchored_period(
    period: Option<(NaiveDate, NaiveDate)>,
    day: NaiveDate,
    direction: FollowUp,
) -> Option<(NaiveDate, NaiveDate)> {
    let (mut start, mut end) = period.unwrap_or((NaiveDate::MIN, NaiveDate::MAX));
    match direction {
        FollowUp::After => start = start.max(day.succ_opt()?),
        FollowUp::Before => end = end.min(day.pred_opt()?),
        FollowUp::Related => return period,
    }
    (start <= end).then_some((start, end))
}

#[cfg(test)]
pub(super) fn retrieve(cache: &WorkspaceCache, request: NoteQuery<'_>) -> NoteSearch {
    indexed(cache, request, &Lexical::default())
}

pub(super) fn indexed(
    cache: &WorkspaceCache,
    request: NoteQuery<'_>,
    index: &Lexical,
) -> NoteSearch {
    let query = Query::parse(request.question, request.today);
    let mut result = NoteSearch {
        period: query.period,
        linked_only: query.linked_only,
        ..NoteSearch::default()
    };
    if query.invalid_date || (query.current && request.current_page.is_none()) {
        result.needs_target = true;
        return result;
    }
    let only_page = request
        .current_page
        .filter(|_| query.current && !query.similar && !query.linked_only);
    // A comparison may use today's note to find examples from another period.
    let notes = collect(
        cache,
        query
            .period
            .filter(|_| !query.similar && query.follow_up.is_none()),
        only_page,
    );
    if let Some(direction) = query.follow_up {
        let anchor = request
            .anchor
            .and_then(|locator| resolve(cache, locator))
            .and_then(|(page, span)| {
                notes
                    .iter()
                    .find(|n| n.page == &page.page_id && n.span == span)
            });
        let Some(anchor) = anchor else {
            result.needs_target = true;
            return result;
        };
        if direction != FollowUp::Related {
            let Some(day) = anchor.date else {
                result.needs_target = true;
                return result;
            };
            result.period = anchored_period(query.period, day, direction);
            if result.period.is_none() {
                result.needs_target = true;
                return result;
            }
        }
        result.thread_topics = ranking::thread_topics(anchor);
        if !query.aggregate && !result.thread_topics.is_empty() {
            let mut selected =
                expansion::neighbours(&notes, anchor, &result.thread_topics, &query, result.period);
            result.truncated = selected.len() > MAX_NOTES;
            selected.truncate(MAX_NOTES);
            selected.sort_by_key(|&(i, _)| (notes[i].date.is_none(), notes[i].date, i));
            result.notes = selected
                .into_iter()
                .map(|(i, reason)| evidence(&notes[i], reason, &query.terms))
                .collect();
            return result;
        }
        let related_by_text = if anchor.topics.is_empty() {
            ranking::similar(&notes, &[anchor], &query, request.semantic)
        } else {
            vec![]
        };
        let related: Vec<_> = notes
            .iter()
            .filter(|n| {
                in_period(n, result.period)
                    && (std::ptr::eq(*n, anchor)
                        || result.thread_topics.iter().any(|tag| {
                            n.topics
                                .iter()
                                .any(|id| id.segments().starts_with(tag.segments()))
                        })
                        || related_by_text.iter().any(|other| std::ptr::eq(*other, *n)))
            })
            .collect();
        if query.aggregate {
            result.aggregate = Some(count_topics(&related));
        }
        ordered(related, "prior topic", &query.terms, &mut result);
        return result;
    }
    if query.current {
        let Some(page) = request
            .current_page
            .filter(|id| allowed(id))
            .and_then(|id| cache.page(id))
            .filter(|p| {
                request
                    .current_revision
                    .is_none_or(|rev| rev == p.fingerprint)
            })
        else {
            result.needs_target = true;
            return result;
        };
        if query.linked_only {
            if !page.page_id.is_page_backed() {
                result.needs_target = true;
                return result;
            }
            // An empty materialized Page can still have many backlinks.
            // Only a real reference counts, never just a child filename.
            // Treat repeated and nested links as one source outline.
            let target = &page.page_id;
            result.thread_topics.insert(target.clone());
            let linked: Vec<_> = notes
                .iter()
                .filter(|n| n.link_to(target).is_some())
                .collect();
            if query.aggregate {
                result.aggregate = Some(count_topics(&linked));
            }
            ordered(linked, "linked reference", &query.terms, &mut result);
            return result;
        }
        let selected: Vec<_> = notes
            .iter()
            .filter(|note| {
                note.page == &page.page_id
                    && (query.whole_page
                        || request.cursor.is_none_or(|cursor| {
                            note.span.contains_offset(cursor)
                                || cursor == note.span.end()
                                    && (cursor == page.text.len()
                                        || page.text[cursor..].starts_with(['\r', '\n']))
                        }))
            })
            .collect();
        if selected.is_empty() || (!query.whole_page && selected.len() != 1) {
            result.needs_target = true;
            return result;
        }
        if !query.similar {
            ordered(selected, "current", &query.terms, &mut result);
            return result;
        }
        if query.past
            && let Some(day) = selected.iter().filter_map(|n| n.date).min()
        {
            result.period = anchored_period(query.period, day, FollowUp::Before);
            if result.period.is_none() {
                result.needs_target = true;
                return result;
            }
        }
        let similar = ranking::similar(&notes, &selected, &query, request.semantic);
        result.truncated = similar.len() > MAX_NOTES;
        result.notes = similar
            .into_iter()
            .take(MAX_NOTES)
            .map(|n| evidence(n, "similar", &[]))
            .collect();
        return result;
    }
    if query.aggregate || (query.period.is_some() && query.terms.is_empty()) {
        let terms = ranking::search_terms(&query.terms);
        let eligible: Vec<_> = notes
            .iter()
            .filter(|n| {
                if terms.is_empty() {
                    return true;
                }
                let text = n.text.to_lowercase();
                terms.iter().any(|term| ranking::matches(&text, term))
            })
            .collect();
        if query.aggregate {
            result.aggregate = Some(count_topics(&eligible));
        }
        ordered(eligible, "period", &query.terms, &mut result);
        return result;
    }
    let terms = ranking::search_terms(&query.terms);
    let scores = if terms.is_empty() {
        None
    } else {
        index.scores(cache, &notes, &terms, query.terms.len()).ok()
    };
    let mut seeds = ranking::seeds(
        scores,
        &notes,
        &terms,
        query.terms.len(),
        request.current_page.filter(|_| query.project),
    );
    let semantic_hits = request
        .semantic
        .filter(|_| !query.project || request.current_page.is_none() || seeds.is_empty())
        .map(|search| search.augment(&notes, &mut seeds, request.question))
        .unwrap_or_default();
    let mut selected = expansion::expand(&notes, &seeds, &query);
    result.truncated = selected.len() > MAX_NOTES;
    selected.truncate(MAX_NOTES);
    if query.timeline {
        selected.sort_by_key(|&(i, _)| (notes[i].date.is_none(), notes[i].date));
    }
    result.notes = selected
        .into_iter()
        .map(|(i, reason)| {
            if let Some(&offset) = semantic_hits.get(&i) {
                evidence_at(
                    &notes[i],
                    if reason == "match" {
                        "match"
                    } else {
                        "semantic match"
                    },
                    &terms,
                    Some(offset),
                )
            } else {
                evidence(&notes[i], reason, &terms)
            }
        })
        .collect();
    result
}

fn in_period(note: &Note, period: Option<(NaiveDate, NaiveDate)>) -> bool {
    period.is_none_or(|(start, end)| note.date.is_some_and(|d| (start..=end).contains(&d)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, parse_blocks};

    fn hits_for(cache: &WorkspaceCache, question: &str) -> Vec<NoteEvidence> {
        retrieve(
            cache,
            NoteQuery::new(question, "2026-12-11".parse().unwrap()),
        )
        .notes
    }

    pub(super) fn file(path: &str, text: &str) -> Page {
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
        let hits = hits_for(&cache, "검색엔진은 어떻게 바뀌었어?");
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
        assert!(hits_for(&cache, "secret").is_empty());
    }

    #[test]
    fn parent_query_finds_dated_descendant_evidence() {
        let cache = WorkspaceCache::from_pages([
            file("pages/Project.md", "- roadmap"),
            file("ideas/2026_01_02.md", "- proposal [[Project/Search]]"),
        ]);
        let hits = hits_for(&cache, "roadmap");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].reason, "page hierarchy");
    }

    #[test]
    fn current_note_requires_a_valid_unambiguous_target_and_never_locks_the_next_search() {
        let current = file(
            "work/2026_08_02.md",
            "- 하나🌏\r\n- 글꼴 [[UI]]\r\n  - 선택",
        );
        let id = current.page_id.clone();
        let cache = WorkspaceCache::from_pages([
            current,
            file("ideas/2026_01_01.md", "- typeface picker"),
            file("ideas/2026_09_01.md", "- a later font"),
            file("DIARY/2026_03_15.md", "- typeface [[UI]]"),
        ]);
        let today = "2026-12-11".parse().unwrap();
        let make = |question| NoteQuery {
            current_page: Some(&id),
            cursor: Some("- 하나🌏\r\n- 글꼴".len()),
            ..NoteQuery::new(question, today)
        };
        let result = retrieve(&cache, make("이 노트 요약해줘"));
        assert_eq!(result.notes.len(), 1);
        assert!(result.notes[0].text.contains("선택"));
        let related = retrieve(&cache, make("이거랑 비슷한 아이디어 예전에 쓴 적 있나?"));
        assert_eq!(related.notes.len(), 1);
        assert!(related.notes[0].text.contains("picker"));
        assert_eq!(retrieve(&cache, make("this page")).notes.len(), 2);
        assert!(
            retrieve(
                &cache,
                NoteQuery {
                    cursor: None,
                    ..make("this note")
                }
            )
            .needs_target
        );
        assert!(
            retrieve(
                &cache,
                NoteQuery {
                    current_revision: Some(FileFingerprint::from_text("changed")),
                    ..make("this note")
                }
            )
            .needs_target
        );
        assert!(
            retrieve(&cache, make("picker")).notes[0]
                .text
                .contains("picker")
        );
    }

    #[test]
    fn followups_require_a_live_anchor_and_observe_strict_boundaries() {
        let mut cache = WorkspaceCache::from_pages([
            file("ideas/2026_02_04.md", "- previous [[P/Q]]"),
            file(
                "work/2026_02_05.md",
                "- pivot [[P/Q]] [[P]]\n- same [[P/Q]]",
            ),
            file("ideas/2026_02_06.md", "- unrelated [[P]]"),
            file("work/2026_02_07.md", "- next [[P/Q]]"),
            file("pages/P.md", "- undated"),
        ]);
        let anchor = hits_for(&cache, "pivot").remove(0).locator;
        let make = |question| NoteQuery {
            anchor: Some(&anchor),
            ..NoteQuery::new(question, "2026-12-11".parse().unwrap())
        };
        for (q, expected) in [
            ("그 결정 이전에는?", "previous"),
            ("그 뒤에 실제로 구현한 건?", "next"),
        ] {
            let result = retrieve(&cache, make(q));
            assert_eq!(result.notes.len(), 1);
            assert!(result.notes[0].text.contains(expected));
        }
        assert!(
            retrieve(&cache, make("what happened after launch?"))
                .notes
                .is_empty()
        );
        assert!(retrieve(&cache, make("2026-02-30 pivot")).needs_target);
        cache.upsert_page(file(
            "work/2026_02_08.md",
            "- child [[P/Q/Mobile]]\n- sibling [[P/R]]\n- prefix [[P/QA]]",
        ));
        let after = retrieve(&cache, make("after that"));
        assert_eq!(after.notes.len(), 2);
        assert_eq!(
            after.thread_topics,
            BTreeSet::from([PageId::new(["P", "Q"]).unwrap()])
        );
        assert!(after.notes[1].text.contains("child"));
        cache.remove_page(&anchor.page_id);
        let result = retrieve(&cache, make("after that"));
        assert!(result.needs_target && result.notes.is_empty());
    }

    #[test]
    fn locators_survive_shift_and_move_but_never_reuse_an_offset_or_private_copy() {
        let mut cache = WorkspaceCache::from_pages([file("pages/A.md", "- original\n")]);
        let locator = hits_for(&cache, "original").remove(0).locator;
        cache.upsert_page(file("pages/A.md", "- 새로 삽입\n- original\n"));
        assert_eq!(
            resolve(&cache, &locator).unwrap().1.start(),
            "- 새로 삽입\n".len()
        );
        cache.upsert_page(file("pages/A.md", "- replacement"));
        assert!(resolve(&cache, &locator).is_none());
        assert!(hits_for(&cache, "original").is_empty());
        cache.remove_page(&locator.page_id);
        cache.upsert_page(file("Diary/2026_01_01.md", "- original"));
        assert!(resolve(&cache, &locator).is_none());
        cache.upsert_page(file("pages/B.md", "- original"));
        assert_eq!(resolve(&cache, &locator).unwrap().0.title, "B");
        cache.upsert_page(file("pages/C.md", "- original"));
        assert!(resolve(&cache, &locator).is_none());
    }

    #[test]
    fn period_counts_cover_all_notes_even_when_only_some_are_shown() {
        let mut pages: Vec<_> = (1..=30)
            .map(|i| {
                file(
                    &format!("work/2026_11_{i:02}.md"),
                    "- sample [[Topic]] [[Topic]]",
                )
            })
            .collect();
        pages.extend([
            file("work/2026_10_31.md", "- before [[Topic]]"),
            file("work/2026_12_01.md", "- after [[Topic]]"),
            file("Diary/2026_11_23.md", "- private [[Topic]]"),
            file("pages/Topic.md", "- undated"),
        ]);
        let cache = WorkspaceCache::from_pages(pages);
        let result = retrieve(
            &cache,
            NoteQuery::new(
                "지난달 가장 자주 고민한 건 뭐야?",
                "2026-12-11".parse().unwrap(),
            ),
        );
        let stats = result.aggregate.unwrap();
        assert_eq!(stats.total, 30);
        assert_eq!(stats.topics, vec![(PageId::new(["Topic"]).unwrap(), 30)]);
        assert!(result.truncated);
        assert_eq!(result.notes.len(), MAX_EXAMPLES);
        assert_eq!(
            result
                .notes
                .first()
                .unwrap()
                .locator
                .page_id
                .leaf_name()
                .as_str(),
            "2026_11_01"
        );
        assert_eq!(
            result
                .notes
                .last()
                .unwrap()
                .locator
                .page_id
                .leaf_name()
                .as_str(),
            "2026_11_30"
        );
        let single = hits_for(&cache, "2026-11-10 sample");
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].locator.page_id.leaf_name().as_str(), "2026_11_10");
    }
}
