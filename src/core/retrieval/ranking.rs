use super::{Note, PageId};
use std::cmp::Reverse;
use std::collections::BTreeSet;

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

pub(super) fn direct_hits(
    notes: &[Note],
    terms: &[String],
    literal_count: usize,
    project: Option<&PageId>,
) -> Vec<usize> {
    let mut scores = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        let (literal, translated) = n.lexical.unwrap_or_else(|| {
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
    scores.into_iter().map(|(_, _, _, i)| i).collect()
}

fn descendant(child: &PageId, parent: &PageId) -> bool {
    child != parent && child.segments().starts_with(parent.segments())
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

pub(super) fn similar<'a>(
    notes: &'a [Note<'a>],
    anchor: &Note,
    query: &super::NoteQuery,
) -> Vec<&'a Note<'a>> {
    let mut terms = super::query::terms(anchor.text);
    terms.extend_from_slice(&query.terms);
    terms.extend_from_slice(&query.alternatives);
    notes
        .iter()
        .filter(|n| {
            let body = n.text.to_lowercase();
            terms.iter().any(|t| matches(&body, t))
                || query.semantic.is_some_and(|s| s.related(anchor, n))
        })
        .collect()
}
