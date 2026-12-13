//! Chat file compatibility and conflict handling for workspace sync.
use super::*;

pub(super) fn ai_session_id(path: &str) -> Option<&str> {
    let id = path
        .strip_prefix("uniseq/ai/sessions/")?
        .strip_suffix(".json")?;
    (!id.contains('/')).then_some(id)
}

pub(super) struct ChatTranscript {
    title: String,
    messages: Vec<crate::AiChatMessageDto>,
    pub(super) archived: bool,
}

pub(super) fn parse_ai_session(id: &str, bytes: &[u8]) -> Option<ChatTranscript> {
    if !crate::valid_ai_chat_session_id(id) {
        return None;
    }
    if let Ok(chat) = serde_json::from_slice::<crate::PersistedAiChatSession>(bytes) {
        return (chat.session_id == id).then_some(ChatTranscript {
            title: chat.title,
            messages: chat.messages,
            archived: false,
        });
    }
    // Chats saved by the experiment have no scope. Sync the original bytes
    // without inventing a prompt or making these sessions executable.
    let mut record: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if record["session_id"] != id
        || [
            "context_spec",
            "system_prompt",
            "last_memory_checkpoint_message_index",
            "sources",
        ]
        .iter()
        .any(|key| record.get(key).is_some())
        || !["created_at", "updated_at", "preview_summary"]
            .iter()
            .all(|key| record[key].is_string())
        || !record["truncated"].is_boolean()
        || !record["user_turn_count"].is_u64()
        || !matches!(record["status"].as_str(), Some("active" | "closed"))
    {
        return None;
    }
    Some(ChatTranscript {
        title: record["title"].as_str()?.to_owned(),
        messages: serde_json::from_value(record["messages"].take()).ok()?,
        archived: true,
    })
}

pub(super) fn reject_incoming_chat(root: &Path, path: &str, bytes: &[u8]) -> bool {
    let Some(id) = ai_session_id(path) else {
        return false;
    };
    let Some(chat) = parse_ai_session(id, bytes) else {
        return true;
    };
    chat.archived && crate::read_ai_chat_session(root, id).is_ok()
}

pub(super) fn invalid_chat(path: &str, bytes: &[u8]) -> bool {
    ai_session_id(path).is_some_and(|id| parse_ai_session(id, bytes).is_none())
}

pub(super) fn record_invalid_chat(
    state: &mut SyncState,
    path: &str,
    local_hash: Option<String>,
    version: String,
) {
    insert_conflict(state, path, local_hash, Some(version));
    state.conflicts.get_mut(path).unwrap().message =
        "Remote conversation is damaged or incompatible".into();
}

pub(super) fn local_ai_cache(relative: &Path) -> bool {
    let mut components = relative.components();
    ["uniseq", "ai", ".cache"].iter().all(|expected| {
        components
            .next()
            .and_then(component_name)
            .is_some_and(|s| s.eq_ignore_ascii_case(expected))
    })
}

pub(super) fn preview(id: &str, bytes: &[u8]) -> (String, bool) {
    // Present the conversation, not the entire snapshot of the user's notes.
    let Some(chat) = parse_ai_session(id, bytes) else {
        return ("Unreadable or incompatible conversation".into(), true);
    };
    let mut text = if chat.archived {
        format!("{} (archived)", chat.title)
    } else {
        chat.title
    };
    for message in chat.messages {
        text.push_str(&format!("\n\n{}\n{}", message.role, message.content));
    }
    (text, false)
}

pub(super) fn save_copy(root: &Path, bytes: &[u8], id: &str) -> SyncResult<()> {
    // Write the copy first. A failure must leave the local branch recoverable.
    let chat = parse_ai_session(id, bytes)
        .ok_or_else(|| SyncError::new("The local conversation is invalid"))?;
    // Preserve fields this version doesn't interpret, including
    // archived citations and per-message metadata.
    let mut copy: serde_json::Value = serde_json::from_slice(bytes)?;
    let new_id = crate::next_ai_chat_session_id();
    let destination =
        crate::ai_chat_session_path(root, &new_id).map_err(|e| SyncError::new(e.message))?;
    if destination.try_exists()? {
        return Err(SyncError::new("Chat copy already exists. Please retry."));
    }
    copy["session_id"] = new_id.into();
    copy["title"] = format!("{} (local copy)", chat.title).into();
    write_file_atomically(&destination, &serde_json::to_vec(&copy)?)
}
