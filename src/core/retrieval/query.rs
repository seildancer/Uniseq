//! The model supplies intent and calendar ranges. This layer only handles
//! normalized terms, evidence budgets and verifiable file date boundaries.
use super::{NaiveDate, NoteLocator, PageId, SemanticQuery};
use std::collections::BTreeSet;

pub type Period = (NaiveDate, NaiveDate);

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FollowUp {
    #[default]
    Independent,
    Before,
    After,
    Related,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Lookup,
    Explore,
    Timeline,
    Aggregate,
    Page,
    Backlinks,
}

#[derive(Clone, Debug, Default)]
pub struct NoteQuery<'a> {
    pub mode: SearchMode,
    pub terms: Vec<String>,
    pub alternatives: Vec<String>,
    /// Inclusive dates. For events these are priorities, not exclusion filters.
    pub periods: Vec<Period>,
    pub strict: bool,
    /// A named Page, never inferred from the current editor.
    pub page: Option<PageId>,
    pub follow_up: FollowUp,
    pub anchor: Option<&'a NoteLocator>,
    pub semantic: Option<SemanticQuery<'a>>,
}

impl NoteQuery<'_> {
    pub fn keywords(input: &str) -> Self {
        Self {
            terms: terms(input),
            ..Self::default()
        }
    }

    pub(super) fn limit(&self) -> usize {
        match self.mode {
            SearchMode::Lookup => 12,
            SearchMode::Aggregate => super::MAX_EXAMPLES,
            _ => super::MAX_NOTES,
        }
    }
}

pub(super) fn terms(input: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(100).collect::<String>().to_lowercase())
        .filter(|s| seen.insert(s.clone()))
        .take(24)
        .collect()
}
