use super::{Note, PageId, Query, in_period, query};
use std::cmp::Reverse;
use std::collections::BTreeSet;

// A small local vocabulary for common workspace concepts. Prefer literal
// matches; translated terms can recall prose written in the other language.
const CONCEPTS: &[&[&str]] = &[
    &[
        "인터넷",
        "internet",
        "네트워크",
        "network",
        "offline",
        "오프라인",
    ],
    &["동기화", "sync", "synchronization"],
    &["검색", "search", "retrieval"],
    &["저장", "storage", "저장소"],
    &["충돌", "conflict"],
    &["보안", "security"],
    &["암호화", "encryption"],
    &["폰트", "글꼴", "font", "typeface"],
    &["접근성", "accessibility"],
    &["성능", "performance", "latency", "지연"],
    &["배포", "출시", "release", "shipped", "rollout"],
    &["아이디어", "idea", "proposal", "제안"],
    &["결정", "decision"],
    &["일정", "schedule", "calendar", "달력"],
    &["회의", "meeting"],
    &["여행", "travel", "trip"],
    &["운동", "exercise", "workout"],
    &["독서", "reading"],
];

pub(super) fn search_terms(terms: &[String]) -> Vec<String> {
    let mut expanded = terms.to_vec();
    for group in CONCEPTS {
        if terms.iter().any(|t| group.contains(&t.as_str())) {
            for &term in *group {
                if !expanded.iter().any(|s| s == term) {
                    expanded.push(term.to_owned());
                }
            }
        }
    }
    expanded
}

pub(super) fn matches(text: &str, term: &str) -> bool {
    if term.is_ascii() {
        text.match_indices(term).any(|(at, _)| {
            !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric())
                && !text[at + term.len()..].starts_with(|c: char| c.is_ascii_alphanumeric())
        })
    } else {
        text.contains(term)
    }
}

pub(super) fn seeds(
    bm25: Option<Vec<(f64, f64)>>,
    notes: &[Note],
    terms: &[String],
    literal_count: usize,
    project: Option<&PageId>,
) -> Vec<usize> {
    let mut scores = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        let (literal, translated) = bm25.as_ref().map(|v| v[i]).unwrap_or_else(|| {
            if terms.is_empty() {
                return (0., 0.);
            }
            let body = n.text.to_lowercase();
            let path = n
                .page
                .page_hierarchy_display()
                .unwrap_or_default()
                .to_lowercase();
            let hit = |terms: &[String]| {
                if terms.iter().any(|t| matches(&body, t) || matches(&path, t)) {
                    -1.0
                } else {
                    0.0
                }
            };
            (hit(&terms[..literal_count]), hit(&terms[literal_count..]))
        });
        let in_project = project.filter(|p| p.is_page_backed()).is_some_and(|p| {
            n.topics
                .iter()
                .any(|id| id.segments().starts_with(p.segments()))
        });
        if literal + translated < 0.0 || terms.is_empty() && in_project {
            scores.push((
                Reverse(in_project),
                (literal, translated),
                Reverse(n.date),
                i,
            ));
        }
    }
    scores.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    scores.into_iter().take(4).map(|(_, _, _, i)| i).collect()
}

fn descendant(child: &PageId, parent: &PageId) -> bool {
    child != parent && child.segments().starts_with(parent.segments())
}

// A note tagged with both Project and Project/Search should not bring in
// every dated Project note when exploring Search.
pub(super) fn shares_topic(seed: &Note, other: &Note) -> bool {
    seed.topics
        .intersection(&other.topics)
        .any(|tag| !seed.topics.iter().any(|id| descendant(id, tag)))
}

/// Continue a dated thread when later entries move into a more specific
/// subpage. A broad co-tag must never admit siblings of the specific tag.
pub(super) fn thread_topics(anchor: &Note) -> BTreeSet<PageId> {
    anchor
        .topics
        .iter()
        .filter(|tag| !anchor.topics.iter().any(|id| descendant(id, tag)))
        .map(|id| (*id).clone())
        .collect()
}

fn hierarchy(seed: &Note, other: &Note) -> bool {
    seed.topics.iter().any(|tag| {
        other.page.is_page_backed() && descendant(tag, other.page)
            || seed.page.is_page_backed() && other.topics.iter().any(|id| descendant(id, tag))
    })
}

pub(super) fn similar<'a>(
    notes: &'a [Note],
    selected: &[&Note],
    query: &Query,
    semantic: Option<super::SemanticQuery>,
) -> Vec<&'a Note<'a>> {
    let terms: BTreeSet<_> = selected
        .iter()
        .flat_map(|n| query::terms(&n.text.to_lowercase()))
        .take(48)
        .collect();
    let terms = search_terms(&terms.into_iter().collect::<Vec<_>>());
    let before = selected.iter().filter_map(|n| n.date).min();
    let mut scored = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        if !in_period(n, query.period)
            || selected.iter().any(|s| std::ptr::eq(*s, n))
            || query.past && before.is_some_and(|date| n.date.is_none_or(|d| d >= date))
        {
            continue;
        }
        let shared = selected.iter().any(|s| shares_topic(s, n));
        let body = n.text.to_lowercase();
        let overlap = terms.iter().filter(|term| matches(&body, term)).count();
        let similar = semantic.is_some_and(|search| selected.iter().any(|s| search.related(s, n)));
        if shared || overlap > 0 || similar {
            scored.push((
                Reverse(shared),
                Reverse(similar),
                Reverse(overlap),
                Reverse(n.date),
                i,
            ));
        }
    }
    scored.sort_unstable();
    scored
        .into_iter()
        .map(|(_, _, _, _, i)| &notes[i])
        .collect()
}

pub(super) fn expand(
    notes: &[Note],
    seeds: &[usize],
    timeline: bool,
) -> Vec<(usize, &'static str)> {
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    let mut add = |i, reason| {
        if seen.insert(i) {
            selected.push((i, reason));
        }
    };
    for (rank, &i) in seeds.iter().enumerate() {
        add(
            i,
            if rank == 0 {
                "match"
            } else {
                "additional match"
            },
        );
    }
    for &i in seeds {
        let seed = &notes[i];
        for broader in [false, true] {
            let reason = if broader {
                "page hierarchy"
            } else {
                "shared topic"
            };
            let group = notes.iter().enumerate().filter(|(j, n)| {
                i != *j
                    && if broader {
                        hierarchy(seed, n)
                    } else {
                        shares_topic(seed, n)
                    }
            });
            let mut dated: Vec<_> = group
                .clone()
                .filter_map(|(j, n)| Some((n.date?, j)))
                .collect();
            dated.sort_unstable();
            if timeline || seed.date.is_none() {
                if let Some(&(_, j)) = dated.first() {
                    add(j, reason);
                }
                if let Some(&(_, j)) = dated.last() {
                    add(j, reason);
                }
            }
            if let Some(day) = seed.date {
                if let Some(&(_, j)) = dated.iter().rev().find(|(d, _)| *d < day) {
                    add(j, reason);
                }
                if let Some(&(_, j)) = dated.iter().find(|(d, _)| *d > day) {
                    add(j, reason);
                }
                for &(_, j) in dated.iter().filter(|(d, _)| *d == day).take(2) {
                    add(j, reason);
                }
            }
            if timeline {
                for &(_, j) in dated
                    .iter()
                    .filter(|(_, j)| {
                        let text = notes[*j].text.to_lowercase();
                        ["결정", "전환", "변경", "decided", "decision", "changed"]
                            .iter()
                            .any(|s| text.contains(s))
                    })
                    .take(3)
                {
                    add(j, reason);
                }
            }
            let mut pages = BTreeSet::new();
            for (j, _) in group
                .filter(|(_, n)| n.page.is_page_backed() && pages.insert(n.page))
                .take(3)
            {
                add(j, reason);
            }
        }
    }
    selected
}
