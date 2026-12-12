//! A normal answer performs no workspace search. A model may request one
//! search, then refine only the evidence and permissions returned by it.
use super::{
    ai::ChatRequest,
    ai_context::{self, Prepared, Source},
    ai_index, ai_memory,
};
use chrono::NaiveDate;
use schemars::{JsonSchema, r#gen::SchemaSettings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;
use uniseq_backend::{
    Exploration, ExploreMode, FollowUp, NoteQuery, PageId, SearchMode, WorkspaceSearch,
};

const EXTRA_CHARS: usize = 12000;
pub(super) const FIND: &str = "search_notes";
pub(super) const MORE: &str = "explore_notes";
pub(super) const REMEMBER: &str = "reply_with_memory";

// The same Rust types define the wire format and validate incoming arguments.
// Inline nested types and drop the Rust-specific unsigned integer format.
fn function<T: JsonSchema>(name: &str, description: &str) -> Value {
    let mut schema = SchemaSettings::draft07()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    let mut parameters = json!(schema.subschema_for::<T>());
    if let Some(source) = parameters["properties"]
        .get_mut("source")
        .and_then(Value::as_object_mut)
    {
        source.remove("format");
    }
    json!({"type":"function","name":name,"strict":true,"description":description,"parameters":parameters})
}

pub(super) fn search_tool() -> Value {
    function::<Search>(
        FIND,
        "Search notes with their linked Pages, descendants and surrounding dates in one pass.",
    )
}

pub(super) fn memory_tool() -> Value {
    function::<Remember>(
        REMEMBER,
        "Only when no lookup is required, give a final reply and remember one explicit lasting preference or confirmed decision from the latest user message. Copy a complete line verbatim (max 600 characters). Never select a question, one-off request, quoted material, credentials or identifiers. Only use language, tone, format or length for a global response preference. Otherwise use context. Do not claim that saving succeeded. When unsure give a normal reply.",
    )
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Remember {
    pub reply: String,
    pub memory: ai_memory::Selection,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    /// lookup for facts, explore for synthesis, timeline for change, aggregate for exact outline or link counts. page or backlinks restricts to a named Page or references to it.
    mode: SearchMode,
    /// Up to 12 terms without grammatical endings, empty for a whole period. Counts use literal OR.
    keywords: Vec<String>,
    /// Synonyms or translations for mixed-language notes. Empty for counts.
    alternatives: Vec<String>,
    /// Up to four distinct inclusive YYYY-MM-DD ranges. Keep comparison years separate. An empty endpoint is open. [] for no dates.
    periods: Vec<Interval>,
    /// True only for explicit recording date limits. False for events so earlier plans and later retrospectives remain available.
    strict: bool,
    /// Explicit Page path without brackets, otherwise empty. For aggregate use only for link counts.
    page: String,
    /// Use independent unless following a single citation from the last answer.
    relation: FollowUp,
    /// Citation number from the preceding answer, or zero for an independent query.
    source: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Interval {
    start: String,
    end: String,
}

fn terms(input: Vec<String>) -> Option<Vec<String>> {
    if input.len() > 12 {
        return None;
    }
    let mut terms = Vec::new();
    for value in input {
        let term = value.trim().to_lowercase();
        if term.is_empty() || term.chars().count() > 100 {
            return None;
        }
        if !terms.contains(&term) {
            terms.push(term);
        }
    }
    Some(terms)
}

impl Search {
    fn query(self) -> Option<NoteQuery<'static>> {
        if self.periods.len() > 4 || (self.relation == FollowUp::Independent && self.source != 0) {
            return None;
        }
        let mut q = NoteQuery {
            mode: self.mode,
            strict: self.strict,
            follow_up: self.relation,
            terms: terms(self.keywords)?,
            ..Default::default()
        };
        if self.mode != SearchMode::Aggregate {
            q.alternatives = terms(self.alternatives)?;
            q.alternatives.retain(|t| !q.terms.contains(t));
        }
        if !self.page.trim().is_empty() {
            q.page = Some(PageId::new(self.page.trim().split('/')).ok()?)
        }
        for range in &self.periods {
            let date = |s: &str, bound| {
                if s.is_empty() {
                    Some(bound)
                } else {
                    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
                }
            };
            let start = date(&range.start, NaiveDate::MIN)?;
            let end = date(&range.end, NaiveDate::MAX)?;
            if start > end || (range.start.is_empty() && range.end.is_empty()) {
                return None;
            }
            if !q.periods.contains(&(start, end)) {
                q.periods.push((start, end));
            }
        }
        if self.mode == SearchMode::Lookup
            && self.relation == FollowUp::Independent
            && q.terms.is_empty()
            && q.alternatives.is_empty()
            && q.periods.is_empty()
            && q.page.is_none()
        {
            return None;
        }
        Some(q)
    }
}

pub(super) fn definition(read_only: bool) -> Value {
    if read_only {
        let mut tool = function::<Lookup>(
            MORE,
            "Read one supplied excerpt by number. Use keywords to focus a long note. Leave near empty.",
        );
        tool["parameters"]["properties"]["mode"]["enum"] = json!(["read"]);
        return tool;
    }
    function::<Lookup>(
        MORE,
        "Only if evidence is insufficient. search uses alternative keywords or translation, source 0 and optionally near (YYYY-MM-DD) for date proximity. links and timeline follow a numbered source from this turn. read expands one excerpt. Leave unused strings empty. Cannot change recording-date limits.",
    )
}

#[derive(Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Lookup {
    mode: ExploreMode,
    source: usize,
    keywords: String,
    near: String,
}

#[derive(Clone, Serialize)]
pub(super) struct Progress<'a> {
    pub request_id: &'a str,
    pub round: usize,
    pub mode: &'a str,
    pub added: usize,
    pub total: usize,
}

pub(super) struct Turn {
    reader: WorkspaceSearch,
    pub prepared: Prepared,
    pub selection: Option<ai_memory::Selection>,
    lookups: Vec<Lookup>,
}

impl Turn {
    pub fn new(reader: WorkspaceSearch) -> Self {
        Self {
            reader,
            prepared: Prepared::default(),
            selection: None,
            lookups: Vec::new(),
        }
    }

    pub fn available(&self) -> bool {
        self.prepared.allow_exploration && self.lookups.len() < 2
    }

    pub async fn find(
        &mut self,
        args: &str,
        request: &ChatRequest<'_>,
        base: &str,
        cancelled: watch::Receiver<bool>,
        progress: impl Fn(usize, &str, usize, usize) -> bool,
    ) -> Value {
        if args.len() > 16 * 1024 {
            return json!({"error":"Search arguments too long"});
        }
        let Ok(search) = serde_json::from_str::<Search>(args) else {
            return json!({"error":"Invalid search arguments"});
        };
        let anchor = if search.relation != FollowUp::Independent {
            let Some(source) =
                ai_context::previous_anchor(request.messages, request.question, search.source)
            else {
                return json!({"error":"Please ask which previous citation the user means."});
            };
            Some(source)
        } else {
            None
        };
        let Some(query) = search.query() else {
            return json!({"error":"Invalid search scope. Ask for clarification."});
        };
        let vectors = if request.memory.is_some()
            && matches!(
                query.mode,
                SearchMode::Lookup | SearchMode::Explore | SearchMode::Timeline
            )
            && ai_index::enabled(request.root, request.api_key)
            && match &anchor {
                Some(locator) => self.reader.is_unlinked_entry(locator),
                None => !query.terms.is_empty() || !query.alternatives.is_empty(),
            } {
            let result = ai_index::request(
                base,
                self.reader.clone(),
                request.root.to_owned(),
                request.api_key,
                request.question,
                cancelled.clone(),
                |done, total| {
                    progress(0, "indexing", done, total);
                },
            )
            .await;
            if result.is_none() && !*cancelled.borrow() {
                progress(0, "embedding_unavailable", 0, 0);
            }
            result
        } else {
            None
        };
        let reader = self.reader.clone();
        let Ok(prepared) = tauri::async_runtime::spawn_blocking(move || {
            let mut q = query;
            q.anchor = anchor.as_ref();
            q.semantic = vectors.as_ref().map(|v| v.semantic());
            let mut result = reader.retrieve_notes(q);
            result.truncated |= vectors.is_some_and(|v| v.remaining > 0);
            ai_context::prepare(result, crate::AI_EXCERPT_CHARS)
        })
        .await
        else {
            return json!({"error":"Local lookup unavailable"});
        };
        self.prepared = prepared;
        let memory = request
            .memory
            .as_ref()
            .map(|m| m.for_topics(&self.prepared.topics))
            .unwrap_or_default();
        json!({"workspace_excerpts":std::mem::take(&mut self.prepared.excerpts),"workspace_memory":memory})
    }

    pub async fn lookup(&mut self, arguments: &str) -> Value {
        if !self.available() || arguments.len() > 1024 {
            return json!({"error":"Lookup unavailable"});
        }
        let Ok(mut request) = serde_json::from_str::<Lookup>(arguments) else {
            return json!({"error":"Invalid lookup arguments"});
        };
        request.keywords = request
            .keywords
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if request.keywords.chars().count() > 160 || self.lookups.contains(&request) {
            return json!({"error":"Repeated or oversized lookup"});
        }
        let mode = request.mode;
        if mode == ExploreMode::Search && (request.source != 0 || request.keywords.is_empty()) {
            return json!({"error":"Use source 0 with search and provide keywords"});
        }
        if self.prepared.read_only && mode != ExploreMode::Read {
            return json!({"error":"Only the selected note can be read"});
        }
        let near = if request.near.is_empty() {
            None
        } else if let Ok(day) = chrono::NaiveDate::parse_from_str(&request.near, "%Y-%m-%d") {
            Some(day)
        } else {
            return json!({"error":"Invalid search date"});
        };
        let source = request.source.checked_sub(1);
        let prepared = &mut self.prepared;
        if mode != ExploreMode::Search && source.is_none_or(|i| i >= prepared.sources.len()) {
            return json!({"error":"Unknown source number"});
        }
        let reader = self.reader.clone();
        let periods = prepared.periods.clone();
        let Some(sent) = prepared
            .sources
            .iter()
            .map(Source::locator)
            .collect::<Option<Vec<_>>>()
        else {
            return json!({"error":"Invalid source list"});
        };
        let keywords = request.keywords.clone();
        self.lookups.push(request);
        let Ok(found) = tauri::async_runtime::spawn_blocking(move || {
            reader.explore_notes(Exploration {
                mode,
                source,
                keywords: &keywords,
                periods: &periods,
                near,
                sent: &sent,
            })
        })
        .await
        else {
            return json!({"error":"Local lookup unavailable"});
        };
        if found.needs_target {
            return json!({"error":"Source changed, unavailable or outside the question period. Do not infer its contents."});
        }
        let mut rows = Vec::new();
        let mut left = EXTRA_CHARS;
        let mut partial = found.truncated;
        let count = found.notes.len();
        for (position, mut note) in found.notes.into_iter().enumerate() {
            let existing = prepared
                .sources
                .iter()
                .find(|s| s.locator().as_ref() == Some(&note.locator));
            let number = if mode == ExploreMode::Read {
                // Even a relocated source must retain its original citation number.
                source.unwrap() + 1
            } else if existing.is_some() {
                continue;
            } else {
                prepared.sources.len() + 1
            };
            let path = note.locator.page_id.to_string();
            let overhead = serde_json::to_string(&path).unwrap().chars().count() + 112;
            // Reserve a share for the far end of a sampled timeline.
            let room = (left / (count - position)).saturating_sub(overhead);
            if room < 64 {
                partial = true;
                continue;
            }
            note.trimmed |= super::ai_context::fit_excerpt(&mut note.text, room);
            let row = json!({"number":number,"page":path,"reason":note.reason,"text":note.text,"excerpted":note.trimmed});
            let size = row.to_string().chars().count();
            if size > left {
                partial = true;
                continue;
            }
            left -= size;
            if mode != ExploreMode::Read {
                prepared.sources.push(Source::from_note(number, &note))
            }
            partial |= note.trimmed;
            rows.push(row);
        }
        prepared.truncated |= partial;
        prepared.preview_summary = super::ai_context::preview(&prepared.sources, false);
        json!({"excerpts":rows,"partial":partial})
    }

    pub fn last_mode(&self) -> &str {
        match self.lookups.last().map(|l| l.mode) {
            Some(ExploreMode::Links) => "links",
            Some(ExploreMode::Timeline) => "timeline",
            Some(ExploreMode::Read) => "read",
            _ => "search",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ai_context, unique_temp_dir, write_workspace_file};
    use uniseq_backend::WorkspaceSession;

    #[test]
    fn schemas_are_strict() {
        fn check(value: &Value) {
            assert!(value.get("$ref").is_none() && value.get("format").is_none());
            if value["type"] == "object" {
                assert_eq!(value["additionalProperties"], false);
                let fields = value["properties"].as_object().unwrap();
                assert_eq!(value["required"], json!(fields.keys().collect::<Vec<_>>()));
                for field in fields.values() {
                    check(field);
                }
            } else if value["type"] == "array" {
                check(&value["items"]);
            }
        }
        for tool in [
            search_tool(),
            memory_tool(),
            definition(true),
            definition(false),
        ] {
            assert_eq!(tool["strict"], true);
            check(&tool["parameters"]);
        }
        assert_eq!(
            search_tool()["parameters"]["properties"]["relation"]["enum"],
            json!(["independent", "before", "after", "related"])
        );
        assert_eq!(
            definition(true)["parameters"]["properties"]["mode"]["enum"],
            json!(["read"])
        );
    }

    #[tokio::test]
    async fn timeline_preserves_both_ends_and_citation_numbers_even_for_heavily_escaped_text() {
        let root = unique_temp_dir("agent-timeline");
        write_workspace_file(&root, "pages/Atlas.md", "- anchor");
        for day in 1..=20 {
            write_workspace_file(
                &root,
                &format!("work/2026_02_{day:02}.md"),
                &format!("- day{day} [[Atlas]] {} 끝{day}", "\\\"한".repeat(760)),
            );
        }
        let session = WorkspaceSession::open(&root).unwrap();
        let reader = session.search_reader();
        let mut initial = reader.retrieve_notes(uniseq_backend::NoteQuery::keywords("anchor"));
        initial.notes.truncate(1);
        let mut turn = Turn::new(reader);
        turn.prepared = ai_context::prepare(initial, 4000);
        let args = r#"{"near":"","mode":"timeline","source":1,"keywords":""}"#;
        let out = turn.lookup(args).await;
        let rows = out["excerpts"].as_array().unwrap();
        assert_eq!(rows.len(), 8);
        assert_eq!(out["partial"], true);
        assert!(rows[0]["text"].as_str().unwrap().contains("day1 "));
        assert!(rows[7]["text"].as_str().unwrap().ends_with("끝20"));
        assert_eq!(rows[7]["number"], 9);
        assert!(out.to_string().chars().count() <= EXTRA_CHARS + 64);
        assert_eq!(turn.prepared.sources.len(), 9);
        assert!(turn.lookup(args).await.get("error").is_some());
        let more = turn
            .lookup(r#"{"near":"","mode":"read","source":9,"keywords":"끝20"}"#)
            .await;
        assert_eq!(more["excerpts"][0]["number"], 9);
        assert_eq!(turn.prepared.sources.len(), 9);
        assert!(!turn.available());
        drop(turn);
        drop(session);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn named_page_grants_read_access_to_only_supplied_locators() {
        let root = unique_temp_dir("agent-current");
        write_workspace_file(
            &root,
            "pages/Atlas.md",
            &format!("- anchor {} conclusion", "한글".repeat(6500)),
        );
        write_workspace_file(&root, "pages/Other.md", "- unrelated");
        let session = WorkspaceSession::open(&root).unwrap();
        let reader = session.search_reader();
        let initial = reader.retrieve_notes(uniseq_backend::NoteQuery {
            mode: uniseq_backend::SearchMode::Page,
            page: Some(uniseq_backend::PageId::new(["Atlas"]).unwrap()),
            ..Default::default()
        });
        let mut turn = Turn::new(reader);
        turn.prepared = ai_context::prepare(initial, 4000);
        assert!(turn.available());
        assert!(turn.prepared.read_only);
        assert_eq!(
            definition(true)["parameters"]["properties"]["mode"]["enum"],
            json!(["read"])
        );
        for args in [
            r#"{"near":"","mode":"read","source":1,"keywords":"","path":"pages/Other.md"}"#,
            r#"{"near":"","mode":"read","source":2,"keywords":""}"#,
            r#"{"near":"","mode":"search","source":0,"keywords":"unrelated"}"#,
            r#"{"near":"","mode":"links","source":1,"keywords":""}"#,
        ] {
            assert!(turn.lookup(args).await.get("error").is_some());
        }
        let more = turn
            .lookup(r#"{"near":"","mode":"read","source":1,"keywords":"conclusion"}"#)
            .await;
        assert!(
            more["excerpts"][0]["text"]
                .as_str()
                .unwrap()
                .contains("conclusion")
        );
        assert_eq!(turn.prepared.sources.len(), 1);
        drop(turn);
        drop(session);
        std::fs::remove_dir_all(root).unwrap();
    }
}
