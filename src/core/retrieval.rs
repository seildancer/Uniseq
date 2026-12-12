use super::{FileFingerprint, Page, PageId, PageLocation, SourceSpan, WorkspaceCache};
use chrono::NaiveDate;
pub use query::{FollowUp, NoteQuery, Period, SearchMode};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod evaluation;
mod expansion;
pub(super) mod explore;
mod lexical;
#[cfg(test)]
mod period_tests;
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

#[derive(Debug, Default)]
pub struct NoteSearch {
    pub notes: Vec<NoteEvidence>,
    pub periods: Vec<Period>,
    pub strict: bool,
    /// Literal OR filter for totals, so the answer can describe exactly what was counted.
    pub count_terms: Vec<String>,
    pub aggregates: Vec<(Option<Period>, TopicCounts)>,
    pub page_only: bool,
    pub conversation: bool,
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

#[derive(Clone)]
struct Note<'a> {
    page: &'a PageId,
    date: Option<NaiveDate>,
    span: SourceSpan,
    block: &'a super::Block,
    text_start: usize,
    text: &'a str,
    topics: BTreeSet<&'a PageId>,
    lexical: Option<(f64, f64)>,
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

fn collect(cache: &WorkspaceCache) -> Vec<Note<'_>> {
    let mut notes = Vec::new();
    for page in cache.pages().values().filter(|page| allowed(&page.page_id)) {
        let date = match &page.location {
            PageLocation::Stream { .. } => NaiveDate::parse_from_str(&page.title, "%Y_%m_%d").ok(),
            PageLocation::Pages => None,
        };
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
                lexical: None,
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

fn sampled<'a>(
    mut notes: Vec<&'a Note<'a>>,
    reason: &'static str,
    terms: &[String],
    target: Option<&PageId>,
    limit: usize,
    truncated: &mut bool,
) -> Vec<NoteEvidence> {
    notes.sort_by_key(|note| note.date);
    *truncated |= notes.len() > limit;
    (0..notes.len().min(limit))
        .map(|i| {
            let index = if notes.len() > limit {
                i * (notes.len() - 1) / (limit - 1)
            } else {
                i
            };
            let note = notes[index];
            let position = target
                .and_then(|id| note.link_to(id))
                .and_then(|span| span.start().checked_sub(note.text_start))
                .and_then(|offset| note.text.get(..offset))
                .map(|before| before.chars().count());
            evidence_at(note, reason, terms, position)
        })
        .collect()
}

fn in_periods(note: &Note, periods: &[Period]) -> bool {
    periods.is_empty()
        || note.date.is_some_and(|date| {
            periods
                .iter()
                .any(|&(start, end)| start <= date && date <= end)
        })
}

fn in_thread(note: &Note, topics: &BTreeSet<PageId>) -> bool {
    topics.iter().any(|tag| {
        note.topics
            .iter()
            .any(|id| id.segments().starts_with(tag.segments()))
    })
}

#[cfg(test)]
pub(super) fn retrieve(cache: &WorkspaceCache, request: NoteQuery<'_>) -> NoteSearch {
    indexed(cache, request, &Lexical::default())
}

pub(super) fn indexed(cache: &WorkspaceCache, query: NoteQuery<'_>, index: &Lexical) -> NoteSearch {
    let clarify = || NoteSearch {
        needs_target: true,
        ..Default::default()
    };
    let mode = query.mode;
    if mode == SearchMode::Conversation {
        return NoteSearch {
            conversation: true,
            ..Default::default()
        };
    }
    if mode == SearchMode::Clarify || query.periods.iter().any(|(a, b)| a > b) {
        return clarify();
    }
    let aggregate = mode == SearchMode::Aggregate;
    let linked = mode == SearchMode::Backlinks || (aggregate && query.page.is_some());
    let page_only = mode == SearchMode::Page;
    if (linked || page_only)
        && query
            .page
            .as_ref()
            .is_none_or(|id| !id.is_page_backed() || cache.page(id).is_none())
    {
        return clarify();
    }
    let mut result = NoteSearch {
        periods: query.periods.clone(),
        strict: query.strict || aggregate,
        linked_only: linked,
        page_only,
        ..Default::default()
    };
    if let Some(page) = &query.page {
        result.thread_topics.insert(page.clone());
    }
    let mut terms = query.terms.clone();
    terms.extend_from_slice(&query.alternatives);
    if aggregate {
        result.count_terms = terms.clone();
    }
    let mut all = collect(cache);
    // Query FTS once per turn. The per-period candidate lists only partition
    // these live rows, avoiding another DB scan for every comparison interval.
    if !terms.is_empty()
        && !aggregate
        && !page_only
        && !linked
        && let Ok(scores) = index.scores(cache, &all, &terms, query.terms.len())
    {
        for (n, score) in all.iter_mut().zip(scores) {
            n.lexical = Some(score);
        }
    }
    let anchor = anchor_note(cache, &all, &query, &mut result);
    if query.follow_up.is_some() && anchor.is_none() {
        return clarify();
    }
    let (groups, outside) = partition(&all, &query, &result);
    // Rank each requested interval independently. A busy recent month cannot
    // occupy the older period's slots. Retrospectives stay explicitly separate.
    let mut lanes = Vec::new();
    let mut matched_topics = BTreeSet::new();
    for (i, group) in groups.iter().enumerate() {
        let rows = in_window(
            group,
            i,
            anchor,
            &query,
            &terms,
            &mut result,
            &mut matched_topics,
        );
        lanes.push(rows.into_iter());
    }
    if let Some(anchor) = anchor
        && !query.strict
        && !aggregate
        && query.periods.is_empty()
        && query.follow_up != Some(FollowUp::Related)
        && !result.thread_topics.is_empty()
    {
        let day: Vec<_> = all
            .iter()
            .filter(|n| n.date == anchor.date && n.page != anchor.page)
            .cloned()
            .collect();
        let background = expansion::neighbours(&day, anchor, &result.thread_topics, &query)
            .into_iter()
            .map(|(i, _)| evidence(&day[i], "same-day background", &terms))
            .collect::<Vec<_>>();
        lanes.push(background.into_iter());
    }

    matched_topics.extend(result.thread_topics.iter().cloned());
    for (period, group) in outside {
        if linked || page_only {
            let reason = if linked { "linked reference" } else { "page" };
            let rows = sampled(
                group.iter().collect(),
                reason,
                &terms,
                query.page.as_ref(),
                query.limit(),
                &mut result.truncated,
            );
            lanes.push(rows.into_iter());
            continue;
        }
        let other = outside_window(
            period,
            &group,
            &query,
            &terms,
            &matched_topics,
            &mut result.truncated,
        );
        lanes.push(other.into_iter());
    }
    merge(lanes, query.limit(), result)
}

fn anchor_note<'a>(
    cache: &WorkspaceCache,
    all: &'a [Note<'a>],
    query: &NoteQuery,
    result: &mut NoteSearch,
) -> Option<&'a Note<'a>> {
    let direction = query.follow_up?;
    let (page, span) = resolve(cache, query.anchor?)?;
    let note = all
        .iter()
        .find(|n| n.page == &page.page_id && n.span == span)?;
    result.thread_topics = ranking::thread_topics(note);
    if query.mode == SearchMode::Aggregate
        && result.thread_topics.is_empty()
        && query.terms.is_empty()
    {
        return None;
    }
    if direction != FollowUp::Related {
        let day = note.date?;
        if result.periods.is_empty() {
            result.periods.push((NaiveDate::MIN, NaiveDate::MAX));
        }
        for (start, end) in &mut result.periods {
            if direction == FollowUp::After {
                *start = (*start).max(day.succ_opt()?);
            } else {
                *end = (*end).min(day.pred_opt()?);
            }
        }
        result.periods.retain(|(start, end)| start <= end);
        if result.periods.is_empty() {
            return None;
        }
        result.strict = true;
    }
    Some(note)
}

fn in_window(
    group: &[Note],
    i: usize,
    anchor: Option<&Note>,
    query: &NoteQuery,
    terms: &[String],
    result: &mut NoteSearch,
    matched_topics: &mut BTreeSet<PageId>,
) -> Vec<NoteEvidence> {
    if query.mode == SearchMode::Aggregate || result.linked_only || result.page_only {
        let eligible: Vec<_> = group
            .iter()
            .filter(|n| {
                if anchor.is_some()
                    && !result.thread_topics.is_empty()
                    && !in_thread(n, &result.thread_topics)
                {
                    return false;
                }
                if query.mode != SearchMode::Aggregate || terms.is_empty() {
                    return true;
                }
                let text = n.text.to_lowercase();
                terms.iter().any(|term| ranking::matches(&text, term))
            })
            .collect();
        if query.mode == SearchMode::Aggregate {
            result
                .aggregates
                .push((result.periods.get(i).copied(), count_topics(&eligible)));
        }
        let reason = if result.linked_only {
            "linked reference"
        } else if result.page_only {
            "page"
        } else {
            "period"
        };
        sampled(
            eligible,
            reason,
            terms,
            query.page.as_ref(),
            query.limit(),
            &mut result.truncated,
        )
    } else if let Some(a) = anchor {
        if result.thread_topics.is_empty() {
            let selected = ranking::similar(group, a, query);
            sampled(
                selected,
                "prior topic",
                terms,
                None,
                query.limit(),
                &mut result.truncated,
            )
        } else {
            let mut hits = expansion::neighbours(group, a, &result.thread_topics, query);
            result.truncated |= hits.len() > query.limit();
            hits.truncate(query.limit());
            hits.sort_by_key(|&(i, _)| (group[i].date.is_none(), group[i].date, i));
            hits.into_iter()
                .map(|(i, why)| evidence(&group[i], why, terms))
                .collect()
        }
    } else if terms.is_empty()
        && query.page.is_none()
        && (!result.periods.is_empty()
            || matches!(query.mode, SearchMode::Explore | SearchMode::Timeline))
    {
        sampled(
            group.iter().collect(),
            "period",
            terms,
            None,
            query.limit(),
            &mut result.truncated,
        )
    } else {
        ranked(group, query, terms, &mut result.truncated, matched_topics)
    }
}

fn outside_window(
    period: Option<Period>,
    group: &[Note],
    query: &NoteQuery,
    terms: &[String],
    matched_topics: &BTreeSet<PageId>,
    truncated: &mut bool,
) -> Vec<NoteEvidence> {
    let mut other = ranked(group, query, terms, truncated, &mut BTreeSet::new());
    if let Some((start, end)) = period {
        // Preserve overlapping topics even if the vocabulary changed.
        // With no topic filter, use the closest entries on each side.
        let eligible = group.iter().filter(|n| {
            in_thread(n, matched_topics)
                || (terms.is_empty() && matched_topics.is_empty())
                || n.lexical.is_some_and(|(primary, _)| primary < 0.)
        });
        let before = eligible
            .clone()
            .filter(|n| n.date.is_some_and(|d| d < start))
            .max_by_key(|n| n.date);
        let after = eligible
            .filter(|n| n.date.is_some_and(|d| d > end))
            .min_by_key(|n| n.date);
        for n in [before, after].into_iter().flatten() {
            other.insert(0, evidence(n, "outside period", terms));
        }
    }
    for n in &mut other {
        n.reason = "outside period";
    }
    other
}

type Outside<'a> = BTreeMap<Option<Period>, Vec<Note<'a>>>;

fn partition<'a>(
    all: &[Note<'a>],
    query: &NoteQuery,
    result: &NoteSearch,
) -> (Vec<Vec<Note<'a>>>, Outside<'a>) {
    let mut groups: Vec<Vec<Note>> = (0..result.periods.len().max(1))
        .map(|_| Vec::new())
        .collect();
    // Each outside record belongs to its nearest focus interval. Undated Pages
    // have their own group, so page matches cannot crowd out dated evidence.
    let mut outside: BTreeMap<Option<Period>, Vec<Note>> = BTreeMap::new();
    for note in all {
        if result.linked_only && note.link_to(query.page.as_ref().unwrap()).is_none()
            || result.page_only && Some(note.page) != query.page.as_ref()
            || query.mode == SearchMode::Aggregate && !result.linked_only && note.date.is_none()
        {
            continue;
        }
        if result.periods.is_empty() {
            groups[0].push(note.clone());
        } else {
            let mut matched = false;
            for (i, &(start, end)) in result.periods.iter().enumerate() {
                if note.date.is_some_and(|date| (start..=end).contains(&date)) {
                    groups[i].push(note.clone());
                    matched = true;
                }
            }
            if !matched && !result.strict {
                let nearest = note.date.and_then(|day| {
                    result
                        .periods
                        .iter()
                        .copied()
                        .min_by_key(|&(a, b)| (day - day.clamp(a, b)).num_days().abs())
                });
                outside.entry(nearest).or_default().push(note.clone());
            }
        }
    }

    (groups, outside)
}

fn merge(
    mut lanes: Vec<std::vec::IntoIter<NoteEvidence>>,
    limit: usize,
    mut result: NoteSearch,
) -> NoteSearch {
    let mut seen = BTreeSet::new();
    loop {
        let len = result.notes.len();
        for lane in &mut lanes {
            if let Some(hit) =
                lane.find(|hit| seen.insert((hit.locator.page_id.clone(), hit.locator.offset)))
            {
                if result.notes.len() >= limit {
                    result.truncated = true;
                    return result;
                }
                result.notes.push(hit)
            }
        }
        if result.notes.len() == len {
            break;
        }
    }
    result
}

fn ranked(
    notes: &[Note],
    query: &NoteQuery<'_>,
    terms: &[String],
    truncated: &mut bool,
    topics: &mut BTreeSet<PageId>,
) -> Vec<NoteEvidence> {
    if notes.is_empty() {
        return Vec::new();
    }
    let direct = ranking::direct_hits(notes, terms, query.terms.len(), query.page.as_ref());
    let mut seeds: Vec<_> = direct.iter().take(MAX_SEEDS).copied().collect();
    let semantic_hits = query
        .semantic
        .map(|search| search.augment(notes, &mut seeds))
        .unwrap_or_default();
    for &i in &seeds {
        topics.extend(ranking::thread_topics(&notes[i]))
    }
    let mut selected = expansion::expand(notes, &seeds, query);
    // A four-seed expansion bounds link traversal, not the number of literal
    // matches. Untagged timelines otherwise lose every entry except four.
    if matches!(query.mode, SearchMode::Explore | SearchMode::Timeline) {
        let mut seen: BTreeSet<_> = selected.iter().map(|(i, _)| *i).collect();
        let mut remaining: Vec<_> = direct.into_iter().filter(|i| seen.insert(*i)).collect();
        if query.mode == SearchMode::Timeline && remaining.len() > query.limit() {
            remaining.sort_by_key(|&i| notes[i].date);
            let end = remaining.len() - 1;
            remaining = (0..=query.limit())
                .map(|i| remaining[i * end / query.limit()])
                .collect();
        }
        for i in remaining {
            if selected.len() > query.limit() {
                break;
            }
            selected.push((i, "additional match"));
        }
    } else {
        *truncated |= direct.len() > selected.len();
    }
    *truncated |= selected.len() > query.limit();
    selected.truncate(query.limit());
    if query.mode == SearchMode::Timeline && query.periods.is_empty() {
        selected.sort_by_key(|&(i, _)| (notes[i].date.is_none(), notes[i].date))
    }
    selected
        .into_iter()
        .map(|(i, reason)| {
            let offset = semantic_hits.get(&i).copied();
            let reason = if offset.is_some() && reason != "match" {
                "semantic match"
            } else {
                reason
            };
            evidence_at(&notes[i], reason, terms, offset)
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, parse_blocks};

    fn hits_for(cache: &WorkspaceCache, question: &str) -> Vec<NoteEvidence> {
        retrieve(cache, NoteQuery::keywords(question)).notes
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
        let hits = hits_for(&cache, "검색엔진");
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
    fn unspecified_note_requires_clarification_and_never_defaults_to_open_page() {
        let cache = WorkspaceCache::from_pages([file("pages/Project.md", "- unrelated")]);
        for mode in [SearchMode::Page, SearchMode::Backlinks, SearchMode::Clarify] {
            let r = retrieve(
                &cache,
                NoteQuery {
                    mode,
                    ..Default::default()
                },
            );
            assert!(r.needs_target && r.notes.is_empty());
        }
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
        let make = |direction| NoteQuery {
            anchor: Some(&anchor),
            follow_up: Some(direction),
            strict: true,
            ..Default::default()
        };
        for (direction, expected) in [(FollowUp::Before, "previous"), (FollowUp::After, "next")] {
            let result = retrieve(&cache, make(direction));
            assert_eq!(result.notes.len(), 1);
            assert!(result.notes[0].text.contains(expected));
        }
        assert!(hits_for(&cache, "unmatched").is_empty());
        cache.upsert_page(file(
            "work/2026_02_08.md",
            "- child [[P/Q/Mobile]]\n- sibling [[P/R]]\n- prefix [[P/QA]]",
        ));
        let after = retrieve(&cache, make(FollowUp::After));
        assert_eq!(after.notes.len(), 2);
        assert_eq!(
            after.thread_topics,
            BTreeSet::from([PageId::new(["P", "Q"]).unwrap()])
        );
        assert!(after.notes[1].text.contains("child"));
        cache.remove_page(&anchor.page_id);
        let result = retrieve(&cache, make(FollowUp::After));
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
            NoteQuery {
                mode: SearchMode::Aggregate,
                periods: vec![("2026-11-01".parse().unwrap(), "2026-11-30".parse().unwrap())],
                ..Default::default()
            },
        );
        let stats = &result.aggregates[0].1;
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
        let d = "2026-11-10".parse().unwrap();
        let single = retrieve(
            &cache,
            NoteQuery {
                periods: vec![(d, d)],
                strict: true,
                ..NoteQuery::keywords("sample")
            },
        )
        .notes;
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].locator.page_id.leaf_name().as_str(), "2026_11_10");
    }
}
