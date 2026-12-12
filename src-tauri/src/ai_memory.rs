//! A regular chat saves each attributed quote together with its source turn.
//! The owner alone edits the pinned note in memory.md.
use super::{
    ActiveAiChatSession, AiChatSessionSummaryDto, AppState, CommandResult, ErrorDto,
    PersistedAiChatSession, ai_chat_sessions_dir_path, read_ai_chat_memory, read_ai_chat_session,
    valid_ai_chat_session_id, workspace_path_to_string, write_ai_chat_memory,
    write_ai_chat_session,
};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;
use tauri::State;
use uniseq_backend::{PageId, parse_blocks, rank_statements};

#[derive(
    Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Context,
    Language,
    Length,
    Tone,
    Format,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Memory {
    index: usize,
    source_hash: String,
    recorded_at: String,
    text: String,
    edited: bool,
    kind: Kind,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    quote: String,
    kind: Kind,
}

#[derive(Clone, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Status {
    Active,
    Repeated,
    Conflict,
}

#[derive(Clone, Serialize)]
pub(super) struct Row {
    session_id: String,
    title: String,
    memory: Memory,
    source: String,
    scope: Option<Vec<String>>,
    status: Status,
}

#[derive(Serialize)]
pub(super) struct WorkspaceMemory {
    manual: String,
    entries: Vec<Row>,
}

fn hash(text: &str) -> String {
    digest(&SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn source<'a>(session: &'a PersistedAiChatSession, item: &Memory) -> Option<&'a str> {
    let message = session.messages.get(item.index)?;
    let text = message.content.as_str();
    (message.role == "user"
        && hash(text) == item.source_hash
        && valid_text(&item.text)
        && (item.edited || exact_quote(text, &item.text)))
    .then_some(text)
}

// One in-memory projection shared by history and recall. Keep the history
// preview and attributed statements, never the full transcript or vectors.
struct Entry {
    modified: Option<SystemTime>,
    size: u64,
    summary: AiChatSessionSummaryDto,
    memories: Vec<Row>,
}

impl Entry {
    fn new(session: &PersistedAiChatSession, metadata: &fs::Metadata) -> Self {
        let memories = session
            .memories
            .iter()
            .filter_map(|item| {
                let text = source(session, item)?;
                let scope = parse_scope(if item.edited { &item.text } else { text }).map(|ids| {
                    ids.into_iter()
                        .filter_map(|id| id.page_hierarchy_display())
                        .collect()
                });
                let mut memory = item.clone();
                if !item.edited && item.text != text.trim() {
                    memory.kind = Kind::Context;
                }
                Some(Row {
                    session_id: session.session_id.clone(),
                    title: session.title.clone(),
                    memory,
                    source: text.to_owned(),
                    scope,
                    status: Status::Active,
                })
            })
            .collect();
        Self {
            modified: metadata.modified().ok(),
            size: metadata.len(),
            summary: session.into(),
            memories,
        }
    }
}

#[derive(Default)]
struct Catalog {
    root: PathBuf,
    files: BTreeMap<String, Entry>,
}

impl Catalog {
    // Always enumerate metadata for external edits and deletions. App and sync
    // writers also invalidate by ID, including same-size/coarse timestamp writes.
    fn refresh(&mut self, root: &Path) -> CommandResult<usize> {
        if root != self.root {
            self.files.clear();
            self.root = root.to_owned();
        }
        let dir = ai_chat_sessions_dir_path(root);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.files.clear();
                return Ok(0);
            }
            Err(error) => return Err(ErrorDto::io(&dir, &error)),
        };
        let mut present = BTreeSet::new();
        let mut reloaded = 0;
        for entry in entries {
            let entry = entry.map_err(|error| ErrorDto::io(&dir, &error))?;
            let name = entry.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .filter(|id| valid_ai_chat_session_id(id))
            else {
                continue;
            };
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let unchanged = self.files.get(id).is_some_and(|cached| {
                cached.size == metadata.len()
                    && cached.modified.is_some()
                    && cached.modified == metadata.modified().ok()
            });
            if !unchanged {
                // An invalid or missing replacement must evict the previous entry.
                let Ok(session) = read_ai_chat_session(root, id) else {
                    continue;
                };
                self.files
                    .insert(id.to_owned(), Entry::new(&session, &metadata));
                reloaded += 1;
            }
            present.insert(id.to_owned());
        }
        self.files.retain(|id, _| present.contains(id));
        Ok(reloaded)
    }
}

static CATALOG: LazyLock<Mutex<Catalog>> = LazyLock::new(Mutex::default);

pub(super) fn invalidate(root: &Path, id: &str) {
    let mut catalog = CATALOG.lock().unwrap();
    if catalog.root == root {
        catalog.files.remove(id);
    }
}

pub(super) fn clear_cache() {
    *CATALOG.lock().unwrap() = Catalog::default();
}

pub(super) fn summaries(root: &Path) -> CommandResult<Vec<AiChatSessionSummaryDto>> {
    let mut catalog = CATALOG.lock().unwrap();
    catalog.refresh(root)?;
    let mut sessions: Vec<_> = catalog
        .files
        .values()
        .map(|entry| entry.summary.clone())
        .collect();
    sessions.sort_by(|a, b| {
        b.updated_at
            .parse::<u64>()
            .unwrap_or(0)
            .cmp(&a.updated_at.parse::<u64>().unwrap_or(0))
            .then_with(|| b.session_id.cmp(&a.session_id))
    });
    Ok(sessions)
}

fn collect(root: &Path) -> CommandResult<WorkspaceMemory> {
    let mut entries = {
        let mut catalog = CATALOG.lock().unwrap();
        catalog.refresh(root)?;
        catalog
            .files
            .values()
            .flat_map(|entry| entry.memories.iter().cloned())
            .collect::<Vec<_>>()
    };
    entries.sort_by_cached_key(|r| {
        std::cmp::Reverse((
            r.memory.recorded_at.parse::<u64>().unwrap_or(0),
            r.memory.index,
            r.session_id.clone(),
        ))
    });
    // No device's timestamp can silently supersede another device's preference.
    // Distinct global values are withheld until the owner resolves them.
    let mut styles = BTreeMap::<Kind, usize>::new();
    let mut seen = BTreeSet::new();
    for i in 0..entries.len() {
        let row = &mut entries[i];
        let Some(scope) = &row.scope else { continue };
        if !seen.insert((scope.clone(), row.memory.text.clone(), row.memory.kind)) {
            row.status = Status::Repeated;
        } else if scope.is_empty()
            && row.memory.kind != Kind::Context
            && let Some(other) = styles.insert(row.memory.kind, i)
        {
            row.status = Status::Conflict;
            entries[other].status = Status::Conflict;
        }
    }
    Ok(WorkspaceMemory {
        manual: read_ai_chat_memory(root)?,
        entries,
    })
}

fn parse_scope(text: &str) -> Option<BTreeSet<PageId>> {
    let mut ids = BTreeSet::new();
    if !text.contains("[[") && !text.contains('#') {
        return Some(ids);
    }
    let input = format!("- {text}");
    let mut remaining = input.matches("[[").count();
    for block in parse_blocks(&input).ok()? {
        for r in block
            .outgoing_refs_recursive()
            .filter(|r| r.target_page_id.is_page_backed())
        {
            if r.ref_span.slice(&input).ok()?.starts_with("[[") {
                remaining = remaining.checked_sub(1)?;
            }
            ids.insert(r.target_page_id.clone());
        }
    }
    (remaining == 0).then_some(ids)
}

pub(super) fn links(text: &str) -> BTreeSet<PageId> {
    parse_scope(text).unwrap_or_default()
}

const MEMORY_CHARS: usize = 12_000;
const PER_GROUP: usize = 4;

/// Resolve common preferences once. Project statements stay local until
/// the question itself or a verified excerpt establishes every linked Page.
#[derive(Default)]
pub(super) struct Recall {
    pub initial: String,
    scoped: Vec<Row>,
    explicit: Vec<String>,
    page_slots: usize,
}

impl Recall {
    pub fn load(root: &Path, question: &str) -> CommandResult<Self> {
        let memory = collect(root)?;
        let mut result = Self {
            initial: memory.manual.trim().chars().take(6000).collect(),
            explicit: links(question)
                .iter()
                .filter_map(PageId::page_hierarchy_display)
                .collect(),
            ..Default::default()
        };
        let mut explicit = Vec::new();
        let mut plain = Vec::new();
        let mut styles = Vec::new();
        for row in memory
            .entries
            .into_iter()
            .filter(|r| r.status == Status::Active)
        {
            match row.scope.as_deref() {
                None => continue,
                Some([]) if row.memory.kind == Kind::Context => plain.push(row),
                Some([]) => styles.push(row),
                Some(_) if covers(&row, &result.explicit) => explicit.push(row),
                Some(_) => result.scoped.push(row),
            }
        }
        let texts: Vec<_> = plain.iter().map(|row| row.memory.text.as_str()).collect();
        let ranked = rank_statements(question, &texts).unwrap_or_default();
        result.page_slots = PER_GROUP.saturating_sub(explicit.len());
        append(
            &mut result.initial,
            MEMORY_CHARS,
            styles
                .iter()
                .take(PER_GROUP)
                .chain(explicit.iter().take(PER_GROUP))
                .chain(ranked.into_iter().take(PER_GROUP).map(|i| &plain[i])),
        );
        Ok(result)
    }

    pub fn for_topics(&self, topics: &BTreeSet<PageId>) -> String {
        let mut out = String::new();
        if !topics.is_empty() && !self.scoped.is_empty() {
            let mut paths = self.explicit.clone();
            paths.extend(topics.iter().filter_map(PageId::page_hierarchy_display));
            append(
                &mut out,
                MEMORY_CHARS.saturating_sub(self.initial.chars().count()),
                self.scoped
                    .iter()
                    .filter(|r| covers(r, &paths))
                    .take(self.page_slots),
            );
        }
        out
    }
}

fn covers(row: &Row, paths: &[String]) -> bool {
    row.scope.as_ref().is_some_and(|required| {
        required.iter().all(|id| {
            paths.iter().any(|t| {
                t == id
                    || t.strip_prefix(id)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            })
        })
    })
}

fn append<'a>(out: &mut String, limit: usize, rows: impl Iterator<Item = &'a Row>) {
    let mut remaining = limit.saturating_sub(out.chars().count());
    for row in rows {
        let recorded = row
            .memory
            .recorded_at
            .parse::<i64>()
            .ok()
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
            .map(|date| date.date_naive().to_string())
            .unwrap_or_else(|| "unknown".into());
        let label = row
            .scope
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|s| format!(" [{}]", s.join(", ")))
            .unwrap_or_default();
        let line = format!(
            "\n- Recorded {recorded}{label} ({}): {}",
            if row.memory.edited {
                "owner edit"
            } else {
                "user statement"
            },
            row.memory.text
        );
        let size = line.chars().count();
        if size > remaining {
            continue;
        }
        remaining -= size;
        out.push_str(&line);
    }
}

#[cfg(test)]
pub(super) fn recall(
    root: &Path,
    question: &str,
    topics: BTreeSet<PageId>,
) -> CommandResult<String> {
    let memory = Recall::load(root, question)?;
    Ok(format!("{}{}", memory.initial, memory.for_topics(&topics)))
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 600
}

fn exact_quote(content: &str, quote: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    content.chars().count() <= 4096
        && content.lines().any(|line| line.trim() == quote)
        && ![
            "sk-",
            "password",
            "passphrase",
            "api key",
            "api_key",
            "bearer ",
            "비밀번호",
            "인증번호",
            "암호키",
        ]
        .iter()
        .any(|s| lower.contains(s))
}

// The host supplies the index of the new question. A model cannot point at
// history, recover a forgotten quote or assign a statement to the assistant.
pub(super) fn capture(session: &mut PersistedAiChatSession, index: usize, selection: Selection) {
    let Some(message) = session.messages.get(index) else {
        return;
    };
    let text = selection.quote.trim();
    if !valid_ai_chat_session_id(&session.session_id)
        || message.role != "user"
        || session.messages[index + 1..]
            .iter()
            .any(|m| m.role == "user")
        || session.memories.iter().any(|m| m.index == index)
        || !valid_text(text)
        || !exact_quote(&message.content, text)
    {
        return;
    }
    let kind = if message.content.trim() == text
        && parse_scope(text).is_some_and(|links| links.is_empty())
    {
        selection.kind
    } else {
        Kind::Context
    };
    session.memories.push(Memory {
        index,
        source_hash: hash(&message.content),
        recorded_at: session.updated_at.clone(),
        text: text.into(),
        edited: false,
        kind,
    });
}

#[derive(Deserialize)]
pub(super) struct Edit {
    session_id: Option<String>,
    index: Option<usize>,
    source_hash: Option<String>,
    previous: String,
    text: String,
}

fn modify(root: &Path, edit: Edit) -> CommandResult<()> {
    let conflict = || {
        ErrorDto::ai_chat_request("This memory changed on another device. Reload before saving.")
    };
    let text = edit.text.trim();
    if let Some(id) = &edit.session_id {
        let mut session = read_ai_chat_session(root, id)?;
        let pos = session
            .memories
            .iter()
            .position(|memory| {
                Some(memory.index) == edit.index
                    && Some(&memory.source_hash) == edit.source_hash.as_ref()
                    && memory.text == edit.previous
                    && source(&session, memory).is_some()
            })
            .ok_or_else(conflict)?;
        if text.is_empty() {
            session.memories.remove(pos);
        } else {
            if !valid_text(text) {
                return Err(ErrorDto::invalid_ai_chat_message("Memory is too long"));
            }
            session.memories[pos].text = text.to_owned();
            session.memories[pos].edited = true;
            if !links(text).is_empty() {
                session.memories[pos].kind = Kind::Context;
            }
        }
        write_ai_chat_session(root, &session)
    } else {
        if read_ai_chat_memory(root)? != edit.previous {
            return Err(conflict());
        }
        write_ai_chat_memory(root, text)
    }
}

#[tauri::command(async)]
pub(super) fn workspace_memory(
    state: State<'_, AppState>,
    root: String,
    edit: Option<Edit>,
) -> CommandResult<WorkspaceMemory> {
    let _guard = state.ai_history_lock.lock().unwrap();
    let controller = state.controller.lock().unwrap();
    let path = controller.session()?.workspace_root();
    if workspace_path_to_string(&path) != root
        || matches!(
            controller.active_ai_chat_session,
            Some(ActiveAiChatSession::Private { .. })
        )
    {
        return Err(ErrorDto::no_workspace_open());
    }
    if let Some(edit) = edit {
        modify(&path, edit)?;
        controller.notify_ai_write();
    }
    drop(controller);
    collect(&path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AiChatMessageDto, AiChatSessionStatus, check_ai_session_before_append,
        delete_ai_chat_session_file, unique_temp_dir,
    };

    fn session() -> PersistedAiChatSession {
        PersistedAiChatSession {
            session_id: "memory-test".into(),
            title: "Writing preferences".into(),
            created_at: "1750000001".into(),
            updated_at: "1750000001".into(),
            preview_summary: String::new(),
            truncated: false,
            messages: Vec::new(),
            user_turn_count: 0,
            status: AiChatSessionStatus::Active,
            memories: Vec::new(),
        }
    }

    fn message(role: &str, content: &str) -> AiChatMessageDto {
        AiChatMessageDto {
            role: role.into(),
            content: content.into(),
            sources: Vec::new(),
            references: None,
        }
    }

    fn remember(session: &mut PersistedAiChatSession, text: &str, kind: Kind) {
        let index = session.messages.len();
        session.messages.push(message("user", text));
        session.user_turn_count += 1;
        capture(
            session,
            index,
            Selection {
                quote: text.into(),
                kind,
            },
        );
    }

    fn preferences() -> PersistedAiChatSession {
        let mut snapshot = session();
        remember(&mut snapshot, "I prefer a short summary.", Kind::Length);
        snapshot
            .messages
            .push(message("assistant", "A summary of a private source."));
        remember(
            &mut snapshot,
            "항상 한국어로 설명해 주세요.",
            Kind::Language,
        );
        snapshot
    }

    fn edit(row: &Row, text: &str) -> Edit {
        Edit {
            session_id: Some(row.session_id.clone()),
            index: Some(row.memory.index),
            source_hash: Some(row.memory.source_hash.clone()),
            previous: row.memory.text.clone(),
            text: text.into(),
        }
    }

    #[test]
    fn capture_only_accepts_one_exact_quote_of_the_new_user_message() {
        let mut chat = session();
        chat.messages.push(message("user", "Prior statement."));
        chat.messages
            .push(message("user", "I do not prefer a short summary."));
        chat.messages.push(message("assistant", "Generated text."));
        let pick = |quote: &str| Selection {
            quote: quote.into(),
            kind: Kind::Length,
        };
        capture(&mut chat, 0, pick("Prior statement."));
        capture(&mut chat, 1, pick("prefer a short summary."));
        capture(&mut chat, 1, pick("Invented statement."));
        capture(&mut chat, 2, pick("Generated text."));
        capture(&mut chat, usize::MAX, pick("No message."));
        assert!(chat.memories.is_empty());

        let selected = serde_json::from_str::<Selection>(
            r#"{"quote":"I do not prefer a short summary.","kind":"length"}"#,
        )
        .unwrap();
        capture(&mut chat, 1, selected.clone());
        capture(&mut chat, 1, selected);
        assert_eq!(chat.memories.len(), 1);
        let memory = &chat.memories[0];
        assert_eq!(memory.index, 1);
        assert_eq!(memory.text, chat.messages[1].content);
        assert_eq!(memory.recorded_at, chat.updated_at);
        assert_eq!(memory.kind, Kind::Length);
        assert_eq!(source(&chat, memory), Some(memory.text.as_str()));
        assert!(
            serde_json::from_str::<Selection>(
                r#"{"index":0,"quote":"Prior statement.","kind":"length"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn capture_excludes_private_chats_credentials_and_oversized_statements() {
        let mut chat = session();
        remember(&mut chat, "API key: example", Kind::Context);
        remember(&mut chat, &"가".repeat(601), Kind::Context);
        chat.messages
            .push(message("user", "Password: secret\nI prefer outlines."));
        capture(
            &mut chat,
            2,
            Selection {
                quote: "I prefer outlines.".into(),
                kind: Kind::Format,
            },
        );
        chat.session_id = "ai-private-session-1".into();
        remember(&mut chat, "Prefer bullet points.", Kind::Format);
        assert!(chat.memories.is_empty());
    }

    #[test]
    fn quotes_follow_the_same_write_and_deletion_as_the_source_turn() {
        let root = unique_temp_dir("ai-memory");
        let snapshot = preferences();
        assert!(recall(&root, "", Default::default()).unwrap().is_empty());
        write_ai_chat_session(&root, &snapshot).unwrap();
        assert_eq!(
            read_ai_chat_session(&root, &snapshot.session_id).unwrap(),
            snapshot
        );
        let text = recall(&root, "", Default::default()).unwrap();
        assert!(text.contains("한국어") && text.contains("short summary"));
        assert!(!text.contains("private source"));
        delete_ai_chat_session_file(&root, &snapshot.session_id).unwrap();
        assert!(recall(&root, "", Default::default()).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn edits_and_forgetting_are_guarded_and_never_replay_a_deleted_memory() {
        let root = unique_temp_dir("edit-memory");
        let mut snapshot = preferences();
        write_ai_chat_session(&root, &snapshot).unwrap();
        let data = collect(&root).unwrap();
        let statement = &data.entries[0];
        modify(&root, edit(statement, "Updated preference")).unwrap();
        assert!(modify(&root, edit(statement, "stale overwrite")).is_err());
        let data = collect(&root).unwrap();
        assert!(data.entries[0].memory.edited);
        assert!(data.entries[0].source.contains("한국어"));
        modify(&root, edit(&data.entries[0], "")).unwrap();
        // A turn started before the owner deleted this quote. Appending its
        // result must not restore the forgotten memory from its stale snapshot.
        check_ai_session_before_append(&root, &mut snapshot, false).unwrap();
        assert_eq!(snapshot.memories.len(), 1);
        remember(&mut snapshot, "Keep the release on Friday.", Kind::Context);
        write_ai_chat_session(&root, &snapshot).unwrap();
        assert!(
            !recall(&root, "", Default::default())
                .unwrap()
                .contains("한국어")
        );
        let manual = |text: &str| Edit {
            session_id: None,
            index: None,
            source_hash: None,
            previous: String::new(),
            text: text.into(),
        };
        modify(&root, manual("Keep this note")).unwrap();
        assert!(modify(&root, manual("stale edit")).is_err());
        let mut current = read_ai_chat_session(&root, &snapshot.session_id).unwrap();
        current.messages[0].content = "Changed source".into();
        write_ai_chat_session(&root, &current).unwrap();
        assert_eq!(
            recall(&root, "", Default::default()).unwrap(),
            "Keep this note"
        );
        delete_ai_chat_session_file(&root, &snapshot.session_id).unwrap();
        assert_eq!(read_ai_chat_memory(&root).unwrap(), "Keep this note");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recall_respects_source_links_even_if_model_omits_them() {
        let root = unique_temp_dir("scope");
        let mut snapshot = session();
        snapshot.messages.push(message(
            "user",
            "For [[Atlas/Search]]:\nPrefer local storage.",
        ));
        capture(
            &mut snapshot,
            0,
            Selection {
                quote: "Prefer local storage.".into(),
                kind: Kind::Length,
            },
        );
        assert_eq!(snapshot.memories[0].kind, Kind::Context);
        remember(
            &mut snapshot,
            "Rotate encryption certificates monthly.",
            Kind::Context,
        );
        write_ai_chat_session(&root, &snapshot).unwrap();
        let ask = |q| recall(&root, q, Default::default()).unwrap();
        assert!(ask("storage [[Atlas/Billing]]").is_empty());
        assert!(ask("storage [[Atlas]]").is_empty());
        assert!(ask("[[Atlas/Search/Mobile]]").contains("local storage"));
        assert!(
            recall(&root, "why?", links("- [[Atlas/Search]]"))
                .unwrap()
                .contains("local storage")
        );
        assert!(!ask("encryption").contains("storage"));
        let mut stored = read_ai_chat_session(&root, &snapshot.session_id).unwrap();
        assert!(ask("encryption").contains("monthly"));
        assert!(ask("weather").is_empty());
        stored.memories[1].text = "encryption forged".into();
        write_ai_chat_session(&root, &stored).unwrap();
        assert!(ask("encryption").is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_and_verified_topics_share_one_page_budget() {
        let root = unique_temp_dir("memory-page-budget");
        let mut saved = session();
        for i in 0..6 {
            let name = if i < 3 { "A" } else { "B" };
            remember(&mut saved, &format!("[[{name}]] choice {i}"), Kind::Context);
        }
        write_ai_chat_session(&root, &saved).unwrap();
        let recall = Recall::load(&root, "Explain [[A]]").unwrap();
        assert_eq!(recall.initial.matches("choice").count(), 3);
        assert!(!recall.initial.contains("[[B]]"));
        let extra = recall.for_topics(&links("[[A]] [[B]]"));
        assert_eq!(extra.matches("choice").count(), 1);
        assert!(extra.contains("[[B]]"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scopes_and_bounded_recall_survive_large_histories() {
        assert_eq!(links("[[A]] and [[A]]").len(), 1);
        assert!(parse_scope("[[A]] [[unfinished").is_none());
        let root = unique_temp_dir("memory-history");
        for i in 0..256 {
            let mut snap = session();
            snap.session_id = format!("history-{i}");
            let text = if i == 0 {
                "uniquequartz decision".to_string()
            } else {
                format!("commonplace decision {i}")
            };
            snap.updated_at = (1750000001 + i).to_string();
            remember(&mut snap, &text, Kind::Context);
            write_ai_chat_session(&root, &snap).unwrap();
        }
        let start = std::time::Instant::now();
        let recalled = recall(&root, "uniquequartz", Default::default()).unwrap();
        println!(
            "256 sessions incl. disk read and FTS: {:?}",
            start.elapsed()
        );
        assert!(recalled.contains("uniquequartz") && !recalled.contains("commonplace"));
        let start = std::time::Instant::now();
        let common = recall(&root, "commonplace", Default::default()).unwrap();
        println!("256 sessions, warm recall: {:?}", start.elapsed());
        assert_eq!(common.matches("commonplace").count(), 4);
        assert!(common.contains("decision 255"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refresh_reads_only_changed_sessions_and_evicts_invalid_or_missing_sources() {
        let root = unique_temp_dir("memory-catalog");
        let other = unique_temp_dir("other-catalog");
        fs::create_dir_all(&other).unwrap();
        let mut catalog = Catalog::default();
        let mut snapshot = preferences();
        snapshot.updated_at = "9".to_owned();
        write_ai_chat_session(&root, &snapshot).unwrap();
        snapshot.session_id = "latest".to_owned();
        snapshot.updated_at = "10".to_owned();
        write_ai_chat_session(&root, &snapshot).unwrap();
        assert_eq!(catalog.refresh(&root).unwrap(), 2);
        assert_eq!(catalog.refresh(&root).unwrap(), 0);
        assert_eq!(summaries(&root).unwrap()[0].session_id, "latest");
        snapshot.title.push_str(" updated");
        write_ai_chat_session(&root, &snapshot).unwrap();
        assert_eq!(catalog.refresh(&root).unwrap(), 1);
        assert_eq!(catalog.files["latest"].summary.title, snapshot.title);
        assert_eq!(catalog.refresh(&root).unwrap(), 0);

        let path = crate::ai_chat_session_path(&root, "latest").unwrap();
        fs::write(path, "{").unwrap();
        delete_ai_chat_session_file(&root, "memory-test").unwrap();
        assert_eq!(catalog.refresh(&root).unwrap(), 0);
        assert!(catalog.files.is_empty());
        assert!(collect(&root).unwrap().entries.is_empty());

        write_ai_chat_session(&root, &snapshot).unwrap();
        assert_eq!(collect(&root).unwrap().entries.len(), 2);
        assert!(collect(&other).unwrap().entries.is_empty());
        assert_eq!(collect(&root).unwrap().entries.len(), 2);
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn editing_a_competing_preference_resolves_it_without_erasing_the_chat() {
        let root = unique_temp_dir("style-conflict");
        let mut snapshot = session();
        remember(&mut snapshot, "Always use English.", Kind::Language);
        remember(
            &mut snapshot,
            "항상 한국어로 설명해 주세요.",
            Kind::Language,
        );
        write_ai_chat_session(&root, &snapshot).unwrap();
        let data = collect(&root).unwrap();
        assert_eq!(data.entries.len(), 2);
        assert!(
            data.entries
                .iter()
                .all(|row| row.status == Status::Conflict)
        );
        assert!(recall(&root, "", Default::default()).unwrap().is_empty());

        let competing = data.entries.iter().find(|r| r.memory.index == 0).unwrap();
        modify(&root, edit(competing, "[[Atlas]] Use English.")).unwrap();
        let general = recall(&root, "", Default::default()).unwrap();
        assert!(general.contains("한국어") && !general.contains("English"));
        assert!(
            recall(&root, "#Atlas", Default::default())
                .unwrap()
                .contains("English")
        );
        assert_eq!(
            read_ai_chat_session(&root, &snapshot.session_id)
                .unwrap()
                .messages,
            snapshot.messages
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_decisions_preserve_sources_and_do_not_infer_supersession() {
        let root = unique_temp_dir("decision");
        let mut snap = session();
        remember(
            &mut snap,
            "[[Atlas/Search]] index provider is Alpha.",
            Kind::Context,
        );
        remember(
            &mut snap,
            "[[Atlas/Search]] switch provider to Delta.",
            Kind::Context,
        );
        write_ai_chat_session(&root, &snap).unwrap();
        let ask = || recall(&root, "[[Atlas/Search]]", Default::default()).unwrap();
        let remembered = ask();
        assert!(remembered.contains("Alpha") && remembered.contains("Delta"));
        assert!(
            recall(&root, "[[Atlas/Billing]]", Default::default())
                .unwrap()
                .is_empty()
        );
        let data = collect(&root).unwrap();
        let old = data.entries.iter().find(|r| r.memory.index == 0).unwrap();
        modify(&root, edit(old, "")).unwrap();
        assert!(!ask().contains("Alpha") && ask().contains("Delta"));
        fs::remove_dir_all(root).unwrap();
    }
}
