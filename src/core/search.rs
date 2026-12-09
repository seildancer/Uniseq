use std::cmp::Ordering;
use std::ops::Range;

use super::{Page, PageId, PageLocation, SourceSpan, WorkspaceCache};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchScope {
    #[default]
    All,
    Pages,
    Streams,
}

#[derive(Debug, Clone, Copy)]
pub struct SearchOptions {
    pub scope: SearchScope,
    pub limit: usize,
    pub include_diary_content: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub page_id: PageId,
    pub title: String,
    pub location: PageLocation,
    pub matched_field: SearchMatchField,
    pub snippet: Option<String>,
    /// The matched text's UTF-8 byte span within the snippet.
    pub snippet_match: Option<SourceSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SearchMatchField {
    Title,
    PageId,
    Content,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MatchRank {
    ExactTitle,
    TitlePrefix,
    TitlePhrase,
    TitleTerms,
    PathPhrase,
    PathTerms,
    ContentPhrase,
    ContentTerms,
}

impl MatchRank {
    fn field(self) -> SearchMatchField {
        match self {
            Self::ExactTitle | Self::TitlePrefix | Self::TitlePhrase | Self::TitleTerms => {
                SearchMatchField::Title
            }
            Self::PathPhrase | Self::PathTerms => SearchMatchField::PageId,
            Self::ContentPhrase | Self::ContentTerms => SearchMatchField::Content,
        }
    }
}

struct RankedMatch<'a> {
    page: &'a Page,
    rank: MatchRank,
    starts_word: bool,
    span: Range<usize>,
}

impl RankedMatch<'_> {
    fn compare(&self, other: &Self) -> Ordering {
        (
            self.rank,
            !self.starts_word,
            self.span.start,
            &self.page.title,
            &self.page.page_id,
        )
            .cmp(&(
                other.rank,
                !other.starts_word,
                other.span.start,
                &other.page.title,
                &other.page.page_id,
            ))
    }

    fn into_result(self) -> SearchResult {
        let matched_field = self.rank.field();
        let (snippet, snippet_match) = if matched_field == SearchMatchField::Content {
            build_snippet(&self.page.text, self.span)
                .map_or((None, None), |(text, span)| (Some(text), Some(span)))
        } else {
            (None, None)
        };
        SearchResult {
            page_id: self.page.page_id.clone(),
            title: self.page.title.clone(),
            location: self.page.location.clone(),
            matched_field,
            snippet,
            snippet_match,
        }
    }
}

pub(super) fn search_pages(
    cache: &WorkspaceCache,
    query: &str,
    options: SearchOptions,
) -> SearchResponse {
    let phrase = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if phrase.is_empty() || options.limit == 0 {
        return SearchResponse::default();
    }
    let mut terms = phrase.split_whitespace().collect::<Vec<_>>();
    terms.sort_unstable();
    terms.dedup();

    let mut matches = cache
        .pages()
        .values()
        .filter(|page| match options.scope {
            SearchScope::All => true,
            SearchScope::Pages => page.location.is_page_backed(),
            SearchScope::Streams => page.location.is_stream_backed(),
        })
        .filter_map(|page| rank_page(page, &phrase, &terms, options.include_diary_content))
        .collect::<Vec<_>>();

    let total = matches.len();
    if total > options.limit {
        matches.select_nth_unstable_by(options.limit, RankedMatch::compare);
        matches.truncate(options.limit);
    }
    matches.sort_unstable_by(RankedMatch::compare);
    SearchResponse {
        results: matches.into_iter().map(RankedMatch::into_result).collect(),
        total,
    }
}

fn rank_page<'a>(
    page: &'a Page,
    phrase: &str,
    terms: &[&str],
    include_diary_content: bool,
) -> Option<RankedMatch<'a>> {
    let ranked = |rank, text: &str, start, len| RankedMatch {
        page,
        rank,
        starts_word: text[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric()),
        span: start..start + len,
    };

    let title = page.title.to_lowercase();
    if let Some(start) = title.find(phrase) {
        let rank = if title == phrase {
            MatchRank::ExactTitle
        } else if start == 0 {
            MatchRank::TitlePrefix
        } else {
            MatchRank::TitlePhrase
        };
        return Some(ranked(rank, &title, start, phrase.len()));
    }
    if terms.iter().all(|term| title.contains(term)) {
        return Some(ranked(MatchRank::TitleTerms, &title, 0, 0));
    }

    let canonical_id = page.page_id.canonical_identity_display().to_lowercase();
    let path = if terms
        .iter()
        .any(|term| term.starts_with("pages:") || term.starts_with("stream:"))
    {
        canonical_id.as_str()
    } else {
        canonical_id
            .split_once(':')
            .expect("page IDs have a location prefix")
            .1
    };
    let iso_date;
    let searchable_path = if page.location.is_stream_backed() && phrase.contains('-') {
        iso_date = format!("{path} {}", title.replace('_', "-"));
        iso_date.as_str()
    } else {
        path
    };
    if let Some(start) = searchable_path.find(phrase) {
        return Some(ranked(
            MatchRank::PathPhrase,
            searchable_path,
            start,
            phrase.len(),
        ));
    }
    if terms.iter().all(|term| searchable_path.contains(term)) {
        return Some(ranked(MatchRank::PathTerms, searchable_path, 0, 0));
    }

    if !include_diary_content
        && matches!(&page.location, PageLocation::Stream { stream_name } if stream_name.as_str() == "diary")
    {
        return None;
    }
    let body = page.text.to_lowercase();
    if let Some(start) = body.find(phrase) {
        return Some(ranked(MatchRank::ContentPhrase, &body, start, phrase.len()));
    }

    if terms.len() == 1 {
        return None;
    }

    let mut best: Option<RankedMatch<'_>> = None;
    for &term in terms {
        if title.contains(term) || searchable_path.contains(term) {
            continue;
        }
        let start = body.find(term)?;
        let candidate = ranked(MatchRank::ContentTerms, &body, start, term.len());
        if best.as_ref().is_none_or(|current| {
            candidate.compare(current).is_lt()
                || (candidate.span.start == current.span.start
                    && candidate.span.end > current.span.end)
        }) {
            best = Some(candidate);
        }
    }
    best
}

fn build_snippet(text: &str, lowercase_match: Range<usize>) -> Option<(String, SourceSpan)> {
    const MAX_CHARS: usize = 144;
    const LEADING_CHARS: usize = 42;

    let matched = original_range(text, lowercase_match)?;
    let before = &text[..matched.start];
    let start = before
        .char_indices()
        .rev()
        .nth(LEADING_CHARS - 1)
        .map_or(0, |(offset, _)| offset);
    let visible = &text[start..];
    let end = start
        + visible
            .char_indices()
            .nth(MAX_CHARS)
            .map_or(visible.len(), |(offset, _)| offset);
    let match_end = matched.end.min(end);
    let prefix = if start == 0 { "" } else { "…" };
    let suffix = if end == text.len() { "" } else { "…" };
    let snippet = format!(
        "{prefix}{}{suffix}",
        text[start..end].replace(['\r', '\n', '\t'], " ")
    );
    let highlight_start = prefix.len() + matched.start - start;
    Some((
        snippet,
        SourceSpan::unchecked(highlight_start, prefix.len() + match_end - start),
    ))
}

fn original_range(text: &str, lowercase_match: Range<usize>) -> Option<Range<usize>> {
    if text.is_ascii() {
        return Some(lowercase_match);
    }

    // Lowercasing can expand a character (İ becomes i plus a combining dot).
    // If a match lands inside the expansion, highlight the entire source character.
    let mut lowercase_offset = 0;
    let mut original_start = None;
    for (offset, ch) in text.char_indices() {
        lowercase_offset += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if lowercase_offset > lowercase_match.start && original_start.is_none() {
            original_start = Some(offset);
        }
        if lowercase_offset >= lowercase_match.end {
            return original_start.map(|start| start..offset + ch.len_utf8());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(path: &str, text: &str) -> Page {
        Page::new(PageId::new(path.split('/')).unwrap(), text)
    }

    fn stream(name: &str, text: &str) -> Page {
        let id = PageId::from_workspace_path(format!("{name}/2026_12_09.md")).unwrap();
        let location = id.location().clone();
        Page::new_in_location(id, location, text).unwrap()
    }

    fn options(scope: SearchScope) -> SearchOptions {
        SearchOptions {
            scope,
            limit: 50,
            include_diary_content: false,
        }
    }

    #[test]
    fn search_ranks_phrases_and_requires_every_term_in_the_same_note() {
        let cache = WorkspaceCache::from_pages([
            page("Launch Plan", ""),
            page("Plan for Launch", ""),
            page("Launch/Plan", ""),
            page("Meeting", "The launch plan is ready"),
            page("Status", "Launch tomorrow. Confirm the plan."),
            page("Launch", "The plan is ready"),
            page("Plan", "Waiting for another draft"),
        ]);

        let reply = search_pages(&cache, " Launch  PLAN ", options(SearchScope::All));
        assert_eq!(reply.total, 6);
        assert_eq!(
            reply
                .results
                .iter()
                .map(|hit| (hit.title.as_str(), hit.matched_field))
                .collect::<Vec<_>>(),
            [
                ("Launch Plan", SearchMatchField::Title),
                ("Plan for Launch", SearchMatchField::Title),
                ("Plan", SearchMatchField::PageId),
                ("Meeting", SearchMatchField::Content),
                ("Status", SearchMatchField::Content),
                ("Launch", SearchMatchField::Content),
            ]
        );
        assert_eq!(
            search_pages(&cache, "pages:launch/plan", options(SearchScope::Pages)).total,
            1
        );
    }

    #[test]
    fn search_filters_before_limiting_and_excludes_locked_diary_text() {
        let cache = WorkspaceCache::from_pages([
            page("Check-in", "observatory"),
            page("Visit", "observatory"),
            stream("journal", "observatory at dusk"),
            stream("diary", "observatory after dark"),
        ]);
        let pages = SearchOptions {
            limit: 1,
            ..options(SearchScope::Pages)
        };
        let reply = search_pages(&cache, "observatory", pages);
        assert_eq!(reply.total, 2);
        assert_eq!(reply.results[0].title, "Check-in");
        assert_eq!(reply.results.len(), 1);

        let streams = options(SearchScope::Streams);
        let reply = search_pages(&cache, "observatory", streams);
        assert_eq!(reply.total, 1);
        assert_eq!(
            reply.results[0].page_id.to_string(),
            "stream:journal/2026_12_09"
        );
        assert_eq!(search_pages(&cache, "diary observatory", streams).total, 0);
        assert_eq!(search_pages(&cache, "diary 2026-12-09", streams).total, 1);
        assert_eq!(
            search_pages(
                &cache,
                "observatory",
                SearchOptions {
                    include_diary_content: true,
                    ..streams
                }
            )
            .total,
            2
        );
    }

    #[test]
    fn search_highlights_original_characters_after_lowercase_expansions() {
        let cache = WorkspaceCache::from_pages([page("Notes", "🦀 İSTANBUL\n  CAFÉ")]);
        let options = options(SearchScope::All);
        for (query, expected) in [
            ("café", "CAFÉ"),
            ("i", "İ"),
            ("i\u{307}stanbul", "İSTANBUL"),
        ] {
            let result = search_pages(&cache, query, options).results.remove(0);
            let snippet = result.snippet.unwrap();
            assert_eq!(
                result.snippet_match.unwrap().slice(&snippet).unwrap(),
                expected
            );
            assert!(!snippet.contains('\n'));
        }
    }

    #[test]
    fn search_caps_excerpts_even_when_a_match_is_long() {
        let phrase = "界".repeat(160);
        let cache = WorkspaceCache::from_pages([page(
            "Notes",
            &format!("{} {phrase} end", "é".repeat(70)),
        )]);
        let result = search_pages(&cache, &phrase, options(SearchScope::All))
            .results
            .remove(0);
        let snippet = result.snippet.unwrap();
        assert_eq!(snippet.chars().count(), 146);
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        assert_eq!(
            result.snippet_match.unwrap().slice(&snippet).unwrap(),
            "界".repeat(102)
        );
    }
}
