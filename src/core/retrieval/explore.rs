//! Read-only second passes. The caller supplies the original time constraint
//! and locators it has already sent, never a model-supplied path or date.
use super::{
    Lexical, NaiveDate, Note, NoteLocator, NoteSearch, WorkspaceCache, collect, evidence, query,
    ranking, resolve,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExploreMode {
    Search,
    Links,
    Timeline,
    Read,
}

pub struct Exploration<'a> {
    pub mode: ExploreMode,
    pub keywords: &'a str,
    /// A soft search preference, applied after all hard date restrictions.
    pub near: Option<NaiveDate>,
    pub periods: &'a [(NaiveDate, NaiveDate)],
    /// Zero-based index in the current turn's source list.
    pub source: Option<usize>,
    pub sent: &'a [NoteLocator],
}

const MAX_MORE: usize = 8;
const MAX_READ: usize = 9600;

pub(crate) fn run(cache: &WorkspaceCache, index: &Lexical, request: Exploration<'_>) -> NoteSearch {
    let mut result = NoteSearch::default();
    let mut notes = collect(cache);
    notes.retain(|n| super::in_periods(n, request.periods));
    let terms = query::terms(&request.keywords.to_lowercase());
    let anchor = if request.mode == ExploreMode::Search {
        if terms.is_empty() || request.source.is_some() {
            return result;
        }
        None
    } else {
        let Some(anchor) = request
            .source
            .and_then(|i| request.sent.get(i))
            .and_then(|locator| resolve(cache, locator))
            .and_then(|(p, block)| {
                notes
                    .iter()
                    .find(|n| *n.page == p.page_id && n.span == block.block_span)
            })
        else {
            result.needs_target = true;
            return result;
        };
        if request.mode == ExploreMode::Read {
            let mut item = evidence(anchor, "agent read", &terms);
            let start = if anchor.text.len() > MAX_READ {
                let lower = anchor.text.to_lowercase();
                terms.iter().find_map(|t| lower.find(t)).map_or(0, |pos| {
                    lower[..pos].chars().count().saturating_sub(MAX_READ / 3)
                })
            } else {
                0
            };
            let count = anchor.text.chars().count();
            item.text = anchor
                .text
                .chars()
                .skip(start.min(count.saturating_sub(MAX_READ)))
                .take(MAX_READ)
                .collect();
            item.trimmed = count > MAX_READ;
            result.truncated = item.trimmed;
            result.notes.push(item);
            return result;
        }
        Some(anchor)
    };

    let scores = if terms.is_empty() {
        None
    } else {
        index.scores(cache, &notes, &terms, terms.len()).ok()
    };
    let sent: std::collections::BTreeSet<_> = request
        .sent
        .iter()
        .map(|s| (&s.page_id, s.offset))
        .collect();
    let topics = anchor.map(ranking::thread_topics).unwrap_or_default();
    let mut candidates = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        if sent.contains(&(n.page, n.span.start())) || anchor.is_some_and(|a| std::ptr::eq(a, n)) {
            continue;
        }
        if request.mode == ExploreMode::Timeline && n.date.is_none() {
            continue;
        }
        let link = if let Some(a) = anchor {
            match connection(a, &topics, n) {
                Some(priority) => priority,
                None => continue,
            }
        } else {
            0
        };
        let score = if let Some(rows) = &scores {
            rows[i].0
        } else if !terms.is_empty()
            && terms
                .iter()
                .any(|term| ranking::matches(&n.text.to_lowercase(), term))
        {
            -1.0
        } else {
            0.0
        };
        if !terms.is_empty() && score == 0.0 {
            continue;
        }
        candidates.push((link, score, i));
    }
    result.truncated = candidates.len() > MAX_MORE;
    let reason = match request.mode {
        ExploreMode::Timeline => {
            candidates.sort_unstable_by_key(|&(_, _, i)| (notes[i].date, i));
            "agent timeline"
        }
        ExploreMode::Links | ExploreMode::Search => {
            let distance = |i: usize| match (request.mode, request.near, notes[i].date) {
                (ExploreMode::Search, Some(target), Some(day)) => (day - target).num_days().abs(),
                _ => i64::MAX,
            };
            candidates.sort_unstable_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| distance(a.2).cmp(&distance(b.2)))
                    .then_with(|| a.1.total_cmp(&b.1))
                    .then_with(|| notes[b.2].date.cmp(&notes[a.2].date))
                    .then(a.2.cmp(&b.2))
            });
            if anchor.is_some() {
                "agent links"
            } else {
                "agent search"
            }
        }
        ExploreMode::Read => unreachable!(),
    };
    for n in 0..MAX_MORE.min(candidates.len()) {
        let pos = if request.mode == ExploreMode::Timeline && result.truncated {
            n * (candidates.len() - 1) / (MAX_MORE - 1)
        } else {
            n
        };
        result
            .notes
            .push(evidence(&notes[candidates[pos].2], reason, &terms));
    }
    result
}

// Prefer actual backlinks and shared Page references. Do not cross into
// arbitrary siblings just because their paths have a common prefix.
fn connection(
    a: &Note,
    topics: &std::collections::BTreeSet<super::PageId>,
    b: &Note,
) -> Option<u8> {
    if topics.contains(b.page) || b.topics.contains(a.page) {
        return Some(0);
    }
    if topics.iter().any(|id| b.topics.contains(id)) {
        return Some(1);
    }
    if topics.iter().any(|x| {
        b.topics
            .iter()
            .any(|y| y.segments().starts_with(x.segments()))
            || (b.page.is_page_backed() && x.segments().starts_with(b.page.segments()))
    }) {
        return Some(2);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::tests::file;
    use super::*;

    #[test]
    fn search_and_expansion_keep_original_dates_and_check_live_anchors() {
        let mut cache = WorkspaceCache::from_pages([
            file(
                "work/2026_01_02.md",
                "- anchor [[Atlas/Search]] [[Atlas]]\n- second [[Atlas/Search]]",
            ),
            file(
                "ideas/2026_01_03.md",
                "- vendor [[Atlas/Billing]] [[Atlas]]\n- child [[Atlas/Search/Mobile]]",
            ),
            file("work/2026_01_04.md", "- vendor beyond [[Atlas/Search]]"),
            file("Diary/2026_01_03.md", "- vendor private [[Atlas/Search]]"),
            file("pages/Atlas___Search.md", "- vendor page"),
        ]);
        let index = Lexical::default();
        let period = Some(("2026-01-02".parse().unwrap(), "2026-01-03".parse().unwrap()));
        let lookup = |cache: &WorkspaceCache, mode, keywords: &str, sent: &[NoteLocator]| {
            run(
                cache,
                &index,
                Exploration {
                    near: None,
                    mode,
                    keywords,
                    periods: period.as_slice(),
                    sent,
                    source: (!sent.is_empty()).then_some(0),
                },
            )
        };
        let first = lookup(&cache, ExploreMode::Search, "anchor", &[]);
        let sent = [first.notes[0].locator.clone()];
        let vendor = lookup(&cache, ExploreMode::Search, "vendor", &[]);
        assert_eq!(vendor.notes.len(), 1);
        assert!(vendor.notes[0].text.contains("Billing"));
        for mode in [ExploreMode::Links, ExploreMode::Timeline] {
            let hits = lookup(&cache, mode, "", &sent);
            assert_eq!(hits.notes.len(), 2);
            assert!(
                hits.notes
                    .iter()
                    .all(|n| n.text.contains("child") || n.text.contains("second"))
            );
        }
        cache.upsert_page(file("work/2026_01_02.md", "- overwritten [[Atlas/Search]]"));
        for mode in [ExploreMode::Links, ExploreMode::Timeline, ExploreMode::Read] {
            let result = lookup(&cache, mode, "", &sent);
            assert!(result.needs_target && result.notes.is_empty());
        }
    }

    #[test]
    fn long_read_reuses_the_block_and_can_refocus_away_from_the_initial_match() {
        let cache = WorkspaceCache::from_pages([file(
            "pages/Long.md",
            &format!("- needle {} conclusion", "가".repeat(12000)),
        )]);
        let index = Lexical::default();
        let mut hits = run(
            &cache,
            &index,
            Exploration {
                near: None,
                mode: ExploreMode::Search,
                keywords: "needle",
                source: None,
                sent: &[],
                periods: &[],
            },
        );
        let first = hits.notes.remove(0);
        assert!(!first.text.contains("conclusion"));
        let read = run(
            &cache,
            &index,
            Exploration {
                near: None,
                mode: ExploreMode::Read,
                keywords: "conclusion",
                source: Some(0),
                sent: std::slice::from_ref(&first.locator),
                periods: &[],
            },
        );
        assert_eq!(read.notes[0].locator, first.locator);
        assert!(read.notes[0].text.ends_with("conclusion"));
        assert_eq!(read.notes[0].text.chars().count(), MAX_READ);
    }
}
