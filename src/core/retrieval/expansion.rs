//! Context selection after retrieval. Direct links are strong evidence of
//! relevance. A shared project ancestor is only a reason to look for more
//! evidence; by itself it cannot pull in unrelated conversations.
use super::{MAX_NOTES, NaiveDate, Note, PageId, Query, in_period, query, ranking};
use std::collections::{BTreeSet, VecDeque};

type Hit = (usize, &'static str);

// A Page name inside a tag must not count as independent confirmation.
// Use the parser's byte spans so nesting, aliases and hashtags work exactly
// as in the editor.
fn prose(note: &Note) -> String {
    let mut ranges: Vec<_> = note
        .block
        .outgoing_refs_recursive()
        .filter_map(|r| {
            let from = r.ref_span.start().checked_sub(note.text_start)?;
            let to = r.ref_span.end().checked_sub(note.text_start)?;
            note.text.get(from..to).map(|_| (from, to))
        })
        .collect();
    ranges.sort_unstable();
    let mut body = String::new();
    let mut start = 0;
    for (from, to) in ranges {
        if let Some(piece) = note.text.get(start..from) {
            body.push_str(piece);
            body.push(' ');
            start = to;
        }
    }
    body.push_str(&note.text[start..]);
    body.to_lowercase()
}

fn milestone(body: &str) -> bool {
    [
        "결정",
        "전환",
        "변경",
        "폐기",
        "출시",
        "배포",
        "구현",
        "decided",
        "decision",
        "changed",
        "replaced",
        "shipped",
        "implemented",
    ]
    .iter()
    .any(|word| body.contains(word))
}

fn focus_terms(topics: &BTreeSet<PageId>, query: &Query) -> Vec<String> {
    let mut terms = query.terms.clone();
    for id in topics {
        terms.extend(query::terms(&id.leaf_name().as_str().to_lowercase()));
    }
    // Project names and generic decision words also occur in unrelated branches.
    let ancestors: BTreeSet<_> = topics
        .iter()
        .flat_map(|id| id.segments().iter().rev().skip(1))
        .flat_map(|s| query::terms(&s.as_str().to_lowercase()))
        .collect();
    terms.retain(|w| !ancestors.contains(w) && !milestone(w));
    terms.sort_unstable();
    terms.dedup();
    ranking::search_terms(&terms)
}

/// The incoming anchor is either an ordinary seed or a revalidated citation.
/// Follow-ups admit optional corroborated context only outside aggregate mode.
pub(super) fn neighbours(
    notes: &[Note],
    anchor: &Note,
    topics: &BTreeSet<PageId>,
    query: &Query,
    period: Option<(NaiveDate, NaiveDate)>,
) -> Vec<Hit> {
    if topics.is_empty() {
        return vec![];
    }
    let follow = query.follow_up.is_some();
    let terms = focus_terms(topics, query);
    let mut supporting = query::terms(&prose(anchor));
    supporting.retain(|s| !milestone(s));
    supporting.sort_unstable();
    supporting.dedup();
    let mut dated = Vec::new();
    let mut pages = Vec::new();
    let mut context = Vec::new();
    let mut same_day = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        let same = anchor.date.is_some() && anchor.date == n.date;
        let background = follow && same && !in_period(n, period) && query.allow_same_day_context;
        if (!background && !in_period(n, period))
            || std::ptr::eq(n, anchor) && (!follow || background)
        {
            continue;
        }
        let exact = topics.iter().any(|t| n.topics.contains(t));
        let descendant = || {
            topics.iter().any(|t| {
                n.topics
                    .iter()
                    .any(|id| id.segments().starts_with(t.segments()))
            })
        };
        let ancestor = || {
            n.page.is_page_backed()
                && topics
                    .iter()
                    .any(|t| t.segments().starts_with(n.page.segments()))
        };
        let direct = exact || descendant() || !follow && ancestor();
        if direct && !background {
            let reason = if follow {
                "prior topic"
            } else if exact {
                "shared topic"
            } else {
                "page hierarchy"
            };
            if let Some(day) = n.date {
                dated.push((day, i, reason));
            } else {
                pages.push((i, reason));
            }
            continue;
        }
        let family = topics.iter().any(|t| {
            n.topics
                .iter()
                .any(|id| id.segments()[0] == t.segments()[0])
        });
        if !(family || same && n.topics.is_empty()) {
            continue;
        }
        let body = prose(n);
        let overlap = terms.iter().filter(|w| ranking::matches(&body, w)).count();
        let parent = topics.iter().any(|t| {
            n.topics
                .iter()
                .any(|id| t.segments().starts_with(id.segments()))
        });
        // One query or leaf-topic match suffices. If the only overlap is
        // with the seed's prose, require two independent terms.
        if !(overlap > 0
            || same && (direct || parent) && milestone(&body)
            || supporting
                .iter()
                .filter(|w| ranking::matches(&body, w))
                .nth(1)
                .is_some())
        {
            continue;
        }
        let distance = anchor
            .date
            .zip(n.date)
            .map_or(i64::MAX, |(a, b)| (a - b).num_days().abs());
        let group = if background {
            &mut same_day
        } else {
            &mut context
        };
        group.push((std::cmp::Reverse(overlap), distance, i));
    }
    dated.sort_unstable();
    context.sort_unstable();
    same_day.sort_unstable();

    // Keep both ends and immediate temporal neighbours before sampling.
    // Interleave Page content and corroborating evidence even on busy topics.
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    let mut add = |hit: Hit| {
        if seen.insert(hit.0) {
            selected.push(hit)
        }
    };
    let mut add_date = |&(_, i, reason): &(NaiveDate, usize, &'static str)| add((i, reason));
    if query.timeline || follow || anchor.date.is_none() {
        if let Some(first) = dated.first() {
            add_date(first);
        }
        if let Some(last) = dated.last() {
            add_date(last);
        }
    }
    if let Some(day) = anchor.date {
        if let Some(before) = dated.iter().rev().find(|(d, _, _)| *d < day) {
            add_date(before);
        }
        if let Some(after) = dated.iter().find(|(d, _, _)| *d > day) {
            add_date(after);
        }
        for row in dated.iter().filter(|(d, _, _)| *d == day).take(4) {
            add_date(row);
        }
    }
    for &hit in pages.iter().take(3) {
        add(hit);
    }
    for &(_, _, i) in same_day.iter().take(3) {
        add((i, "same-day background"));
    }
    for &(_, _, i) in context.iter().take(6) {
        add((i, "related context"));
    }
    if query.timeline || follow {
        for &(_, i, reason) in dated
            .iter()
            .filter(|(_, i, _)| milestone(&notes[*i].text.to_lowercase()))
            .take(6)
        {
            add((i, reason));
        }
    }
    // In a focused dated query retain terse status stubs at the nearest
    // dates only. Page-wide, follow-up and timeline searches include them all.
    if anchor.date.is_some() && !query.timeline && !follow {
        dated.retain(|(day, i, _)| {
            Some(*day) == anchor.date || {
                let body = prose(&notes[*i]);
                body.split_whitespace()
                    .filter(|w| w.chars().any(char::is_alphanumeric))
                    .nth(1)
                    .is_some()
                    || milestone(&body)
            }
        });
    }
    // A seed's final quota depends on the other seeds. Bisecting in
    // breadth-first order gives every prefix coverage of the whole range.
    let mut intervals = VecDeque::new();
    intervals.push_back(0..dated.len());
    for k in 0..dated.len().max(pages.len()).min(MAX_NOTES + 1) {
        if let Some(range) = intervals.pop_front().filter(|r| !r.is_empty()) {
            let pos = range.start + range.len() / 2;
            let (_, i, reason) = dated[pos];
            add((i, reason));
            intervals.extend(
                [range.start..pos, pos + 1..range.end]
                    .into_iter()
                    .filter(|r| !r.is_empty()),
            );
        }
        if let Some(&hit) = pages.get(k) {
            add(hit);
        }
    }
    selected
}

pub(super) fn expand(notes: &[Note], seeds: &[usize], query: &Query) -> Vec<Hit> {
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    let mut queues = Vec::new();
    for (rank, &i) in seeds.iter().enumerate() {
        selected.push((
            i,
            if rank == 0 {
                "match"
            } else {
                "additional match"
            },
        ));
        seen.insert(i);
        let anchor = &notes[i];
        queues.push(
            neighbours(
                notes,
                anchor,
                &ranking::thread_topics(anchor),
                query,
                query.period,
            )
            .into_iter(),
        );
    }
    // One unique neighbour per seed per round. Keep a single overflow
    // witness so the caller can tell the model that coverage is partial.
    while selected.len() <= MAX_NOTES {
        let previous = selected.len();
        for queue in &mut queues {
            if let Some(hit) = queue.find(|(i, _)| seen.insert(*i)) {
                selected.push(hit);
            }
        }
        if selected.len() == previous {
            break;
        }
    }
    selected
}
