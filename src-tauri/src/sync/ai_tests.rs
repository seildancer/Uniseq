use super::*;
use crate::{
    AiChatMessageDto, AiChatSessionStatus, PersistedAiChatSession, ai_context,
    check_ai_session_before_append, delete_ai_chat_session_file, list_ai_chat_session_summaries,
    read_ai_chat_memory, read_ai_chat_session, unique_temp_dir, write_ai_chat_memory,
    write_ai_chat_session,
};

#[derive(Default)]
struct TestRemote {
    files: Mutex<BTreeMap<String, RemoteFileBlob>>,
    version: AtomicU64,
}

impl SyncProvider for TestRemote {
    fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .values()
            .map(|f| f.meta.clone())
            .collect())
    }

    fn pull(&self, path: &str) -> SyncResult<RemoteFileBlob> {
        Ok(self.files.lock().unwrap()[path].clone())
    }

    fn push(&self, request: PushFileRequest) -> SyncResult<PushResult> {
        let mut files = self.files.lock().unwrap();
        if let Some(old) = files.get(&request.path)
            && request.base_remote_version.as_ref() != Some(&old.meta.remote_version)
        {
            return Ok(PushResult::Conflict {
                current: old.meta.clone(),
            });
        }
        let remote_version = self.version.fetch_add(1, Ordering::Relaxed).to_string();
        let meta = RemoteFileMeta {
            path: request.path.clone(),
            remote_version: remote_version.clone(),
            size: request.content.len() as u64,
            updated_at: None,
        };
        files.insert(
            request.path,
            RemoteFileBlob {
                meta,
                content: request.content,
            },
        );
        Ok(PushResult::Accepted {
            remote_version,
            updated_at: None,
        })
    }

    fn delete(&self, request: DeleteFileRequest) -> SyncResult<PushResult> {
        let mut files = self.files.lock().unwrap();
        assert_eq!(
            Some(&files[&request.path].meta.remote_version),
            request.base_remote_version.as_ref()
        );
        files.remove(&request.path);
        Ok(PushResult::Accepted {
            remote_version: "deleted".into(),
            updated_at: None,
        })
    }
}

fn chat() -> PersistedAiChatSession {
    PersistedAiChatSession {
        memories: Vec::new(),
        session_id: "chat".into(),
        title: "Design".into(),
        created_at: "1".into(),
        updated_at: "2".into(),
        preview_summary: String::new(),
        truncated: false,
        messages: vec![message("Initial question")],
        user_turn_count: 1,
        status: AiChatSessionStatus::Active,
    }
}

fn message(content: &str) -> AiChatMessageDto {
    AiChatMessageDto {
        content: content.to_owned(),
        role: "user".into(),
        references: None,
        sources: vec![],
    }
}

fn capture_first_message(session: &mut PersistedAiChatSession, kind: &str) {
    let selection = serde_json::from_value(serde_json::json!({
        "quote": session.messages[0].content,
        "kind": kind,
    }))
    .unwrap();
    crate::ai_memory::capture(session, 0, selection);
    assert_eq!(session.memories.len(), 1);
}

#[test]
fn ai_history_and_memory_round_trip_then_conflict_and_delete() {
    let a = unique_temp_dir("ai-device-a");
    let b = unique_temp_dir("ai-device-b");
    let remote = TestRemote::default();
    let sync = |root: &Path| sync_once_with_progress(root, &remote, |_| {}).unwrap();
    for root in [&a, &b] {
        uniseq_backend::prepare_workspace_root(root).unwrap();
        let config = SyncConfig::new_with_auth(
            SyncProviderKind::Uniseq,
            "https://sync.example.com".into(),
            "test".into(),
            "test".into(),
            SyncAuthConfig::default(),
        );
        write_sync_config(root, &config).unwrap();
        write_sync_auth_secrets(
            root,
            &SyncAuthSecrets {
                bearer_token: Some("LOCAL_SECRET".into()),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let mut first = chat();
    crate::write_workspace_file(&a, "work/2026_05_18.md", "- 결정 [[Design]]");
    crate::write_workspace_file(&a, "work/2026_06_11.md", "- implemented [[Design]]");
    let workspace = uniseq_backend::WorkspaceSession::open(&a).unwrap();
    let result = workspace
        .search_reader()
        .retrieve_notes(uniseq_backend::NoteQuery::keywords("결정"));
    let mut sources = ai_context::prepare(result, 2000).sources;
    ai_context::mark_citations("Decided [1]", &mut sources);
    first.messages.push(AiChatMessageDto {
        role: "assistant".into(),
        content: "Decided [1]".into(),
        sources,
        references: None,
    });
    write_ai_chat_session(&a, &first).unwrap();
    write_ai_chat_memory(&a, "First memory").unwrap();
    fs::write(a.join("uniseq/ai/partial.tmp"), "LOCAL_SECRET").unwrap();
    assert_eq!(sync(&a).pushed, 5);
    assert_eq!(sync(&b).pulled, 5);
    assert!(
        remote
            .files
            .lock()
            .unwrap()
            .values()
            .all(|file| !String::from_utf8_lossy(&file.content).contains("LOCAL_SECRET"))
    );
    let mut next = read_ai_chat_session(&b, "chat").unwrap();
    assert_eq!(next, first);
    assert_eq!(
        list_ai_chat_session_summaries(&a).unwrap()[0].updated_at,
        "2"
    );
    assert_eq!(read_ai_chat_memory(&b).unwrap(), "First memory");
    let anchor = ai_context::previous_anchor(&next.messages, "그 결정 이후엔?", 0);
    let reader = uniseq_backend::WorkspaceSession::open(&b)
        .unwrap()
        .search_reader();
    let follow = reader.retrieve_notes(uniseq_backend::NoteQuery {
        anchor: anchor.as_ref(),
        follow_up: Some(uniseq_backend::FollowUp::After),
        ..Default::default()
    });
    assert_eq!(follow.notes.len(), 1);
    assert!(follow.notes[0].text.contains("implemented"));
    next.messages.push(message("그 결정 이후엔?"));
    next.user_turn_count += 1;
    next.updated_at = "0".into(); // The other device's clock is behind.
    write_ai_chat_session(&b, &next).unwrap();
    write_ai_chat_memory(&b, "Second memory").unwrap();
    assert_eq!(sync(&b).pushed, 2);
    assert_eq!(sync(&a).pulled, 2);
    assert_eq!(read_ai_chat_session(&a, "chat").unwrap(), next);
    assert_eq!(
        list_ai_chat_session_summaries(&a).unwrap()[0].updated_at,
        "0"
    );
    assert_eq!(read_ai_chat_memory(&a).unwrap(), "Second memory");

    let mut local = next.clone();
    local.messages.push(message("offline A"));
    next.messages.push(message("offline B"));
    write_ai_chat_session(&a, &local).unwrap();
    write_ai_chat_session(&b, &next).unwrap();
    assert_eq!(sync(&a).pushed, 1);
    let conflict = sync(&b);
    assert_eq!(conflict.conflicts.len(), 1);
    let path = "uniseq/ai/sessions/chat.json";
    assert_eq!(conflict.conflicts[0].path, path);
    assert_eq!(read_ai_chat_session(&b, "chat").unwrap(), next);
    resolve_conflict(&b, &remote, path, SyncConflictResolution::UseRemote).unwrap();
    assert_eq!(read_ai_chat_session(&b, "chat").unwrap(), local);
    delete_ai_chat_session_file(&a, "chat").unwrap();
    assert_eq!(sync(&a).deleted_remote, 1);
    assert_eq!(sync(&b).deleted_local, 1);
    assert!(list_ai_chat_session_summaries(&b).unwrap().is_empty());
    assert_eq!(read_ai_chat_memory(&b).unwrap(), "Second memory");
    assert_eq!(sync(&b).pushed, 0);
    drop(workspace);
    fs::remove_dir_all(a).unwrap();
    fs::remove_dir_all(b).unwrap();
}

#[test]
fn offline_preferences_stay_in_conflict_regardless_of_device_clocks() {
    let a = unique_temp_dir("ai-memory-a");
    let b = unique_temp_dir("ai-memory-b");
    let remote = TestRemote::default();
    let sync = |root: &Path| sync_once_with_progress(root, &remote, |_| {}).unwrap();
    for root in [&a, &b] {
        uniseq_backend::prepare_workspace_root(root).unwrap();
        let config = SyncConfig::new_with_auth(
            SyncProviderKind::Uniseq,
            "https://sync.example.com".into(),
            "test".into(),
            "test".into(),
            SyncAuthConfig::default(),
        );
        write_sync_config(root, &config).unwrap();
    }
    let save = |root: &Path, id: &str, date: &str, statement: &str| {
        let mut snapshot = chat();
        snapshot.session_id = id.into();
        snapshot.updated_at = date.into();
        snapshot.messages[0] = message(statement);
        capture_first_message(&mut snapshot, "language");
        write_ai_chat_session(root, &snapshot).unwrap();
    };
    let recall = |root: &Path| crate::ai_memory::recall(root, "", Default::default()).unwrap();
    save(&a, "original", "200", "Reply in German.");
    sync(&a);
    sync(&b);
    assert!(recall(&b).contains("German"));
    save(&a, "offline-a", "300", "Reply in French.");
    save(&b, "offline-b", "100", "Reply in Korean.");
    assert!(recall(&b).is_empty());
    sync(&a);
    sync(&b);
    sync(&a);
    assert!(recall(&a).is_empty() && recall(&b).is_empty());
    // Conflicting global preferences are excluded until the owner removes
    // competing statements. Neither device's clock silently decides which wins.
    delete_ai_chat_session_file(&b, "original").unwrap();
    delete_ai_chat_session_file(&b, "offline-a").unwrap();
    sync(&b);
    sync(&a);
    assert_eq!(recall(&a), recall(&b));
    assert!(recall(&a).contains("Korean"));
    assert_eq!(recall(&a).matches("Reply in").count(), 1);
    fs::remove_dir_all(a).unwrap();
    fs::remove_dir_all(b).unwrap();
}

#[test]
fn streamed_response_never_clobbers_new_messages_or_deletion() {
    let root = unique_temp_dir("ai-background");
    let mut snapshot = chat();
    let mut next = snapshot.clone();
    next.messages.push(message("new turn"));
    write_ai_chat_session(&root, &next).unwrap();
    assert!(check_ai_session_before_append(&root, &mut snapshot, false).is_err());
    write_ai_chat_memory(&root, "memory").unwrap();
    let latest = read_ai_chat_session(&root, "chat").unwrap();
    assert_eq!(latest.messages, next.messages);
    assert!(latest.memories.is_empty());
    assert_eq!(read_ai_chat_memory(&root).unwrap(), "memory");
    delete_ai_chat_session_file(&root, "chat").unwrap();
    assert!(check_ai_session_before_append(&root, &mut snapshot, false).is_err());
    assert_eq!(read_ai_chat_memory(&root).unwrap(), "memory");
    snapshot.session_id = "ai-private-session-1".into();
    assert!(write_ai_chat_session(&root, &snapshot).is_err());
    assert!(list_ai_chat_session_summaries(&root).unwrap().is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn divergent_chats_can_be_kept_and_both_delete_edit_orders_require_resolution() {
    let a = unique_temp_dir("ai-local-a");
    let b = unique_temp_dir("ai-local-b");
    let remote = TestRemote::default();
    let sync = |root: &Path| sync_once_with_progress(root, &remote, |_| {}).unwrap();
    let path = "uniseq/ai/sessions/chat.json";
    for root in [&a, &b] {
        uniseq_backend::prepare_workspace_root(root).unwrap();
        let config = SyncConfig::new_with_auth(
            SyncProviderKind::Uniseq,
            "https://sync.example.com".into(),
            "test".into(),
            "test".into(),
            SyncAuthConfig::default(),
        );
        write_sync_config(root, &config).unwrap();
    }
    crate::write_workspace_file(&a, "uniseq/ai/.cache/embeddings.sqlite", "PRIVATE_INDEX");
    let mut first = chat();
    first.messages[0] = message("I prefer bullet points");
    capture_first_message(&mut first, "format");
    write_ai_chat_session(&a, &first).unwrap();
    sync(&a);
    assert!(
        !remote
            .files
            .lock()
            .unwrap()
            .keys()
            .any(|p| p.contains(".cache"))
    );
    sync(&b);
    assert!(
        crate::ai_memory::recall(&b, "", Default::default())
            .unwrap()
            .contains("bullet points")
    );
    let mut left = read_ai_chat_session(&a, "chat").unwrap();
    let mut right = read_ai_chat_session(&b, "chat").unwrap();
    left.messages.push(message("offline A"));
    right.messages.push(message("offline B"));
    write_ai_chat_session(&a, &left).unwrap();
    write_ai_chat_session(&b, &right).unwrap();
    sync(&a);
    assert_eq!(sync(&b).conflicts.len(), 1);
    resolve_conflict(&b, &remote, path, SyncConflictResolution::KeepBothChats).unwrap();
    sync(&b);
    sync(&a);
    for root in [&a, &b] {
        assert_eq!(read_ai_chat_session(root, "chat").unwrap(), left);
        let sessions = list_ai_chat_session_summaries(root).unwrap();
        assert_eq!(sessions.len(), 2);
        let copy = sessions.iter().find(|s| s.session_id != "chat").unwrap();
        assert_eq!(
            read_ai_chat_session(root, &copy.session_id)
                .unwrap()
                .messages,
            right.messages
        );
        assert_eq!(
            crate::ai_memory::recall(root, "", Default::default())
                .unwrap()
                .matches("bullet points")
                .count(),
            1
        );
    }
    // B deletes while A edits. Local deletion must not be silently ignored.
    delete_ai_chat_session_file(&b, "chat").unwrap();
    left.messages.push(message("another turn"));
    write_ai_chat_session(&a, &left).unwrap();
    sync(&a);
    let conflict = sync(&b);
    assert_eq!(conflict.conflicts.len(), 1);
    assert!(conflict.conflicts[0].local_hash.is_none());
    assert_eq!(
        resolve_conflict(&b, &remote, path, SyncConflictResolution::UseLocal)
            .unwrap()
            .deleted_remote,
        1
    );
    // An additional offline edit on A must not silently resurrect the chat.
    left.messages.push(message("unsynced"));
    write_ai_chat_session(&a, &left).unwrap();
    let conflict = sync(&a);
    assert_eq!(conflict.conflicts.len(), 1);
    assert!(conflict.conflicts[0].remote_version.is_none());
    resolve_conflict(&a, &remote, path, SyncConflictResolution::UseRemote).unwrap();
    assert!(!a.join(path).exists());
    assert_eq!(sync(&a).pushed, 0);
    fs::remove_dir_all(a).unwrap();
    fs::remove_dir_all(b).unwrap();
}

#[test]
fn invalid_incoming_history_cannot_overwrite_a_readable_session() {
    let root = unique_temp_dir("ai-broken-sync");
    uniseq_backend::prepare_workspace_root(&root).unwrap();
    write_sync_config(
        &root,
        &SyncConfig::new_with_auth(
            SyncProviderKind::Uniseq,
            "https://sync.example.com".into(),
            "test".into(),
            "test".into(),
            SyncAuthConfig::default(),
        ),
    )
    .unwrap();
    let remote = TestRemote::default();
    let sync = || sync_once_with_progress(&root, &remote, |_| {}).unwrap();
    let path = "uniseq/ai/sessions/chat.json";
    write_ai_chat_session(&root, &chat()).unwrap();
    sync();
    let version = remote.pull(path).unwrap().meta.remote_version;
    remote
        .push(PushFileRequest {
            path: path.to_owned(),
            content: b"{partial".to_vec(),
            base_remote_version: Some(version),
        })
        .unwrap();
    assert_eq!(sync().conflicts.len(), 1);
    assert_eq!(read_ai_chat_session(&root, "chat").unwrap(), chat());
    assert!(resolve_conflict(&root, &remote, path, SyncConflictResolution::UseRemote).is_err());
    resolve_conflict(&root, &remote, path, SyncConflictResolution::UseLocal).unwrap();
    assert!(sync().conflicts.is_empty());
    assert!(valid_ai_session(
        "chat",
        &remote.pull(path).unwrap().content
    ));
    assert!(should_skip_path(Path::new("Uniseq/AI/.Cache/e5.sqlite")));
    std::fs::remove_dir_all(root).unwrap();
}
