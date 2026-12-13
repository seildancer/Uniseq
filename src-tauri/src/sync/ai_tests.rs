use super::*;
use crate::{
    AiChatContextSpecDto, AiChatMessageDto, AiChatSessionStatus, PersistedAiChatSession,
    check_ai_session_before_append, commit_ai_memory, delete_ai_chat_session_file,
    list_ai_chat_session_summaries, read_ai_chat_memory, read_ai_chat_session, unique_temp_dir,
    write_ai_chat_memory, write_ai_chat_session,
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
        legacy_sources: Vec::new(),
        context_spec: AiChatContextSpecDto::Page {
            page_id: "pages:Design".into(),
        },
        last_memory_checkpoint_message_index: 0,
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

#[test]
fn new_device_restores_scoped_chat_with_sources_memory_and_workspace_files() {
    let a = unique_temp_dir("ai-original");
    let b = unique_temp_dir("ai-download");
    let remote = TestRemote::default();
    let config = SyncConfig::new_with_auth(
        SyncProviderKind::Uniseq,
        "https://sync.example.com".into(),
        "test".into(),
        "test".into(),
        SyncAuthConfig::default(),
    );
    for root in [&a, &b] {
        uniseq_backend::prepare_workspace_root(root).unwrap();
        write_sync_config(root, &config).unwrap();
    }
    crate::write_workspace_file(&a, "pages/Design.md", "- Project");
    crate::write_workspace_file(&a, "work/2026_05_18.md", "- 결정 [[Design]]");
    crate::write_workspace_file(&a, "uniseq/scratchpad.md", "scratch");
    crate::write_workspace_file(
        &a,
        "uniseq/page-order.json",
        r#"{"sibling_order_by_parent":{}}"#,
    );
    crate::write_workspace_file(
        &a,
        crate::STREAM_ORDER_PATH,
        r#"["work", "journals", "diary"]"#,
    );
    crate::write_workspace_file(&a, "uniseq/ai/user-notes.md", "my notes");
    crate::write_workspace_file(&a, "uniseq/ai/sessions/exports/index.json", "[]");
    crate::write_workspace_file(&a, "attachments/example.txt", "attachment");
    crate::write_workspace_file(&a, "uniseq/ai/.cache/vectors.sqlite", "not shared");
    crate::write_workspace_file(&a, "uniseq/ai/partial.tmp", "not shared");
    write_sync_auth_secrets(
        &a,
        &SyncAuthSecrets {
            bearer_token: Some("local secret".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let mut saved = chat();
    let legacy = serde_json::to_value(&saved).unwrap();
    assert!(legacy.get("sources").is_none());
    assert_eq!(
        serde_json::from_value::<PersistedAiChatSession>(legacy).unwrap(),
        saved
    );
    let prepared = crate::build_ai_chat_session(
        &uniseq_backend::WorkspaceSession::open(&a).unwrap(),
        &saved.context_spec,
        4000,
    )
    .unwrap();
    assert_eq!(prepared.sources.len(), 2);
    saved.messages.push(AiChatMessageDto {
        citations: crate::ai_sources::cited("Decided [2]", &prepared.sources),
        role: "assistant".into(),
        content: "Decided [2]".into(),
    });
    assert_eq!(saved.messages[1].citations.len(), 1);
    assert_eq!(saved.messages[1].citations[&2], prepared.sources[1]);
    write_ai_chat_session(&a, &saved).unwrap();
    let json = fs::read_to_string(a.join("uniseq/ai/sessions/chat.json")).unwrap();
    assert!(!json.contains("system_prompt") && !json.contains("- Project"));
    write_ai_chat_memory(&a, "Workspace context").unwrap();
    sync_once_with_progress(&a, &remote, |_| {}).unwrap();
    let files = remote.list().unwrap();
    for meta in &files {
        assert!(!meta.path.contains(".cache") && !meta.path.ends_with(".tmp"));
        assert!(!meta.path.starts_with("uniseq/sync-"));
    }
    begin_initial_pull(&b).unwrap();
    let pulled = initial_pull_with_progress(&b, &remote, |_| {}).unwrap();
    assert_eq!(pulled.pulled, files.len());
    assert_eq!(read_ai_chat_session(&b, "chat").unwrap(), saved);
    assert_eq!(read_ai_chat_memory(&b).unwrap(), "Workspace context");
    assert_eq!(
        crate::read_stream_order(&b).unwrap(),
        ["work", "journals", "diary"]
    );
    for path in [
        "uniseq/scratchpad.md",
        "uniseq/page-order.json",
        "uniseq/ai/user-notes.md",
        "uniseq/ai/sessions/exports/index.json",
        "attachments/example.txt",
        "work/2026_05_18.md",
    ] {
        assert_eq!(
            fs::read(a.join(path)).unwrap(),
            fs::read(b.join(path)).unwrap()
        );
    }
    assert!(read_sync_auth_secrets(&b).unwrap().bearer_token.is_none());
    assert_eq!(
        sync_once_with_progress(&b, &remote, |_| {}).unwrap().pushed,
        0
    );
    fs::remove_dir_all(a).unwrap();
    fs::remove_dir_all(b).unwrap();
}

fn message(content: &str) -> AiChatMessageDto {
    AiChatMessageDto {
        citations: BTreeMap::new(),
        content: content.to_owned(),
        role: "user".into(),
    }
}

#[test]
fn legacy_chat_migrates_citations_and_rebuilds_scope_after_reordering() {
    let root = unique_temp_dir("live-scope");
    let path = "uniseq/ai/sessions/chat.json";
    let mut original = chat();
    let prepare = |scope| {
        crate::build_ai_chat_session(
            &uniseq_backend::WorkspaceSession::open(&root).unwrap(),
            scope,
            4000,
        )
        .unwrap()
    };
    crate::write_workspace_file(&root, "pages/Design.md", "- First\n- Second");
    let old = prepare(&original.context_spec);
    original.messages.push(AiChatMessageDto {
        role: "assistant".into(),
        content: "Answer [1] [1] [0] [999] [[2]]".into(),
        citations: BTreeMap::new(),
    });
    let mut json = serde_json::to_value(&original).unwrap();
    json["system_prompt"] = old.system_prompt.into();
    json["sources"] = serde_json::to_value(&old.sources).unwrap();
    crate::write_workspace_file(&root, path, &json.to_string());
    let mut loaded = read_ai_chat_session(&root, "chat").unwrap();
    assert_eq!(loaded.messages[1].citations.len(), 1);
    assert_eq!(loaded.messages[1].citations[&1], old.sources[0]);
    crate::write_workspace_file(&root, "pages/Design.md", "- New\n- First");
    let next = prepare(&loaded.context_spec);
    assert!(next.system_prompt.contains("[1] - New"));
    assert!(!next.system_prompt.contains("- Second"));
    check_ai_session_before_append(&root, &mut loaded, false).unwrap();
    loaded.messages.push(AiChatMessageDto {
        role: "assistant".into(),
        content: "Updated [1]".into(),
        citations: crate::ai_sources::cited("Updated [1]", &next.sources),
    });
    write_ai_chat_session(&root, &loaded).unwrap();
    let stored = fs::read_to_string(root.join(path)).unwrap();
    for forbidden in [
        "system_prompt",
        "\"sources\"",
        "- New",
        "- First",
        "- Second",
    ] {
        assert!(!stored.contains(forbidden));
    }
    let saved = read_ai_chat_session(&root, "chat").unwrap();
    assert_eq!(saved.messages[1].citations[&1], next.sources[1]);
    assert_eq!(saved.messages[2].citations[&1], next.sources[0]);
    fs::remove_dir_all(root).unwrap();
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
    assert!(check_ai_session_before_append(&root, &mut snapshot, true).is_err());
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
fn unscoped_archives_sync_verbatim_but_never_replace_active_chats_silently() {
    let a = unique_temp_dir("chat-archive-a");
    let b = unique_temp_dir("chat-archive-b");
    let remote = TestRemote::default();
    let sync = |root: &Path| sync_once_with_progress(root, &remote, |_| {}).unwrap();
    for root in [&a, &b] {
        uniseq_backend::prepare_workspace_root(root).unwrap();
        write_sync_config(
            root,
            &SyncConfig::new_with_auth(
                SyncProviderKind::Uniseq,
                "https://sync.example.com".into(),
                "test".into(),
                "test".into(),
                SyncAuthConfig::default(),
            ),
        )
        .unwrap();
    }
    let path = "uniseq/ai/sessions/chat.json";
    let archive = r#"{
        "session_id":"chat","title":"Earlier chat","created_at":"1","updated_at":"2",
        "preview_summary":"","truncated":false,"status":"active","user_turn_count":1,
        "messages":[{"role":"user","content":"Hi","references":"earlier notes"}],
        "memories":[{"text":"preserve me"}]
    }"#;
    crate::write_workspace_file(&a, path, archive);
    let private = archive.replace(
        "\"session_id\":\"chat\"",
        "\"session_id\":\"ai-private-session-1\"",
    );
    let private_path = "uniseq/ai/sessions/ai-private-session-1.json";
    crate::write_workspace_file(&a, private_path, &private);
    assert!(sync(&a).conflicts.is_empty());
    assert!(!remote.files.lock().unwrap().contains_key(private_path));
    begin_initial_pull(&b).unwrap();
    assert!(
        initial_pull_with_progress(&b, &remote, |_| {})
            .unwrap()
            .conflicts
            .is_empty()
    );
    assert_eq!(fs::read_to_string(b.join(path)).unwrap(), archive);
    assert!(list_ai_chat_session_summaries(&b).unwrap().is_empty());
    assert!(read_ai_chat_session(&b, "chat").is_err());
    let edited = archive.replace("Hi", "Hi again");
    crate::write_workspace_file(&a, path, &edited);
    sync(&a);
    sync(&b);
    assert_eq!(fs::read_to_string(b.join(path)).unwrap(), edited);

    write_ai_chat_session(&a, &chat()).unwrap();
    sync(&a);
    sync(&b);
    assert_eq!(read_ai_chat_session(&b, "chat").unwrap(), chat());
    crate::write_workspace_file(&a, path, archive);
    let clash = sync(&a);
    assert_eq!(clash.conflicts.len(), 1);
    assert_eq!(
        remote.pull(path).unwrap().content,
        fs::read(b.join(path)).unwrap()
    );
    // An explicit choice to keep both must preserve unknown fields in the copy.
    resolve_conflict(
        &Mutex::new(()),
        &a,
        &remote,
        path,
        SyncConflictResolution::KeepBothChats,
        clash.conflicts.first(),
    )
    .unwrap();
    assert_eq!(read_ai_chat_session(&a, "chat").unwrap(), chat());
    sync(&a);
    let copy = remote
        .list()
        .unwrap()
        .into_iter()
        .find(|f| ai_session_id(&f.path).is_some() && f.path != path)
        .unwrap();
    let data: serde_json::Value =
        serde_json::from_slice(&remote.pull(&copy.path).unwrap().content).unwrap();
    assert_eq!(data["memories"][0]["text"], "preserve me");
    assert_eq!(data["messages"][0]["references"], "earlier notes");
    let version = remote.pull(path).unwrap().meta.remote_version;
    remote
        .push(PushFileRequest {
            path: path.to_owned(),
            content: archive.as_bytes().to_vec(),
            base_remote_version: Some(version),
        })
        .unwrap();
    assert_eq!(sync(&b).conflicts.len(), 1);
    assert_eq!(read_ai_chat_session(&b, "chat").unwrap(), chat());
    fs::remove_dir_all(a).unwrap();
    fs::remove_dir_all(b).unwrap();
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
    let first = chat();
    write_ai_chat_session(&a, &first).unwrap();
    write_ai_chat_memory(&a, "Memory").unwrap();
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
    assert_eq!(read_ai_chat_memory(&b).unwrap(), "Memory");
    let mut left = read_ai_chat_session(&a, "chat").unwrap();
    let mut right = read_ai_chat_session(&b, "chat").unwrap();
    left.messages.push(message("offline A"));
    right.messages.push(message("offline B"));
    write_ai_chat_session(&a, &left).unwrap();
    write_ai_chat_session(&b, &right).unwrap();
    sync(&a);
    let pending = sync(&b);
    assert_eq!(pending.conflicts.len(), 1);
    let detail = conflict_detail(&b, &remote, path).unwrap();
    assert!(detail.local_content.contains("offline B"));
    assert!(detail.remote_content.contains("offline A"));
    assert!(!detail.local_content.contains("context_spec"));
    assert!(!detail.local_invalid && !detail.remote_invalid);
    let mut stale = detail.expected.clone();
    stale.remote_version = None;
    assert!(
        resolve_conflict(
            &Mutex::new(()),
            &b,
            &remote,
            path,
            SyncConflictResolution::KeepBothChats,
            Some(&stale)
        )
        .is_err()
    );
    resolve_conflict(
        &Mutex::new(()),
        &b,
        &remote,
        path,
        SyncConflictResolution::KeepBothChats,
        Some(&detail.expected),
    )
    .unwrap();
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
        assert_eq!(read_ai_chat_memory(root).unwrap(), "Memory");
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
        resolve_conflict(
            &Mutex::new(()),
            &b,
            &remote,
            path,
            SyncConflictResolution::UseLocal,
            conflict.conflicts.first()
        )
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
    resolve_conflict(
        &Mutex::new(()),
        &a,
        &remote,
        path,
        SyncConflictResolution::UseRemote,
        conflict.conflicts.first(),
    )
    .unwrap();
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
    // A damaged chat on a new device never becomes a local file. Once the
    // owner removes it elsewhere, the pending conflict should disappear too.
    remote
        .push(PushFileRequest {
            path: path.to_owned(),
            content: b"{partial".to_vec(),
            base_remote_version: None,
        })
        .unwrap();
    begin_initial_pull(&root).unwrap();
    let first = initial_pull_with_progress(&root, &remote, |_| {}).unwrap();
    assert_eq!(first.conflicts.len(), 1);
    assert!(!root.join(path).exists());
    remote.files.lock().unwrap().remove(path);
    assert!(sync().conflicts.is_empty());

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
    let conflict = sync();
    assert_eq!(conflict.conflicts.len(), 1);
    let expected = conflict.conflicts.first();
    assert_eq!(read_ai_chat_session(&root, "chat").unwrap(), chat());
    assert!(
        conflict_detail(&root, &remote, path)
            .unwrap()
            .remote_invalid
    );
    assert!(
        resolve_conflict(
            &Mutex::new(()),
            &root,
            &remote,
            path,
            SyncConflictResolution::UseRemote,
            expected
        )
        .is_err()
    );
    resolve_conflict(
        &Mutex::new(()),
        &root,
        &remote,
        path,
        SyncConflictResolution::UseLocal,
        expected,
    )
    .unwrap();
    assert!(sync().conflicts.is_empty());
    assert!(!invalid_chat(path, &remote.pull(path).unwrap().content));
    fs::write(root.join(path), b"{broken").unwrap();
    let conflict = sync();
    let expected = conflict.conflicts.first();
    assert!(conflict_detail(&root, &remote, path).unwrap().local_invalid);
    assert!(
        resolve_conflict(
            &Mutex::new(()),
            &root,
            &remote,
            path,
            SyncConflictResolution::UseLocal,
            expected
        )
        .is_err()
    );
    resolve_conflict(
        &Mutex::new(()),
        &root,
        &remote,
        path,
        SyncConflictResolution::UseRemote,
        expected,
    )
    .unwrap();
    assert_eq!(read_ai_chat_session(&root, "chat").unwrap(), chat());
    assert!(should_skip_path(Path::new("Uniseq/AI/.Cache/e5.sqlite")));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn background_memory_only_commits_against_its_original_history_and_memory() {
    let root = unique_temp_dir("ai-checkpoint");
    let mut original = chat();
    write_ai_chat_session(&root, &original).unwrap();
    write_ai_chat_memory(&root, "synced").unwrap();
    assert!(!commit_ai_memory(&root, &original, "old", "stale").unwrap());
    assert_eq!(read_ai_chat_memory(&root).unwrap(), "synced");
    assert_eq!(read_ai_chat_session(&root, "chat").unwrap(), original);

    let mut updated = original.clone();
    updated.messages[0] = message("Different history");
    write_ai_chat_session(&root, &updated).unwrap();
    assert!(!commit_ai_memory(&root, &original, "synced", "stale").unwrap());
    assert_eq!(read_ai_chat_memory(&root).unwrap(), "synced");

    write_ai_chat_session(&root, &original).unwrap();
    assert!(commit_ai_memory(&root, &original, "synced", "first").unwrap());
    assert!(!commit_ai_memory(&root, &original, "first", "duplicate").unwrap());
    check_ai_session_before_append(&root, &mut original, false).unwrap();
    assert_eq!(original.last_memory_checkpoint_message_index, 1);
    original.messages.push(message("second"));
    let mut newer = original.clone();
    newer.messages.push(message("third"));
    write_ai_chat_session(&root, &newer).unwrap();
    assert!(commit_ai_memory(&root, &original, "first", "second").unwrap());
    newer.last_memory_checkpoint_message_index = 2;
    assert_eq!(read_ai_chat_session(&root, "chat").unwrap(), newer);
    assert_eq!(read_ai_chat_memory(&root).unwrap(), "second");
    delete_ai_chat_session_file(&root, "chat").unwrap();
    assert!(commit_ai_memory(&root, &newer, "second", "stale").is_err());
    assert_eq!(read_ai_chat_memory(&root).unwrap(), "second");
    fs::remove_dir_all(root).unwrap();
}
