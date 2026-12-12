use super::*;
use crate::{unique_temp_dir, write_workspace_file};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use uniseq_backend::WorkspaceSession;

fn unit(i: usize) -> Vec<f32> {
    let mut vector = vec![0.; DIM];
    vector[i] = 1.;
    vector
}

fn blocks(text: &str) -> HashMap<FileFingerprint, String> {
    HashMap::from([(FileFingerprint::from_text(text), text.to_owned())])
}

fn fixture() -> (PathBuf, WorkspaceSession) {
    let root = unique_temp_dir("ai-embedding-test");
    uniseq_backend::prepare_workspace_root(&root).unwrap();
    write_workspace_file(&root, "work/2026_12_10.md", "- TEST_DOCUMENT_CANARY");
    write_workspace_file(&root, "Diary/2026_12_10.md", "- PRIVATE_CANARY");
    let session = WorkspaceSession::open(&root).unwrap();
    (root, session)
}

fn mock_server(
    reply: impl FnOnce(Value) -> Value + Send + 'static,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut input = BufReader::new(&socket);
        let headers: Vec<_> = input
            .by_ref()
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty())
            .map(|line| line.to_lowercase())
            .collect();
        assert!(headers[0].starts_with("post /v1/embeddings "));
        assert!(
            headers
                .iter()
                .any(|line| line == "authorization: bearer mock-key")
        );
        let length: usize = headers
            .iter()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![0; length];
        input.read_exact(&mut body).unwrap();
        let content = reply(serde_json::from_slice(&body).unwrap()).to_string();
        let _ = write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            content.len(),
            content
        );
    });
    (url, server)
}

fn response() -> Value {
    json!({"model":MODEL,"data":[
        {"index":1,"embedding":unit(1)},{"index":0,"embedding":unit(0)}
    ]})
}

#[test]
fn consent_is_bound_to_key_and_workspace_and_can_be_revoked_without_key() {
    let root = unique_temp_dir("ai-embedding-consent");
    let copy = unique_temp_dir("ai-embedding-copy");
    assert!(set_enabled(&root, true, "  ").is_err());
    set_enabled(&root, true, "mock-key").unwrap();
    assert!(enabled(&root, " mock-key "));
    assert!(!enabled(&root, ""));
    assert!(!enabled(&root, "other-key"));
    let marker = cache_dir(&root).join(CONSENT);
    let bytes = fs::read(&marker).unwrap();
    assert_eq!(bytes.len(), 48);
    let contents = String::from_utf8_lossy(&bytes);
    assert!(!contents.contains("mock-key"));
    assert!(!contents.contains(&workspace_path_to_string(&root)));
    let other = cache_dir(&copy).join(CONSENT);
    sync::write_file_atomically(&other, &bytes).unwrap();
    assert!(!enabled(&copy, "mock-key"));
    let mut tampered = bytes.clone();
    tampered[0] ^= 1;
    fs::write(&marker, tampered).unwrap();
    assert!(!enabled(&root, "mock-key"));
    fs::write(&marker, &bytes[..16]).unwrap();
    assert!(!enabled(&root, "mock-key"));
    set_enabled(&root, true, "other-key").unwrap();
    assert!(enabled(&root, "other-key"));
    assert!(!enabled(&root, "mock-key"));
    drop(database(&root).unwrap());
    assert!(!set_enabled(&root, false, "").unwrap());
    assert!(!marker.exists());
    assert!(!cache_dir(&root).join(CACHE).exists());
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(copy).unwrap();
}

#[tokio::test]
async fn opt_in_indexes_accessible_windows_once_and_never_caches_questions() {
    let (root, session) = fixture();
    let (_sender, cancel) = watch::channel(false);
    assert!(!enabled(&root, "mock-key"));
    assert!(
        request(
            "http://127.0.0.1:1",
            session.search_reader(),
            root.clone(),
            "mock-key",
            "test",
            cancel.clone(),
            |_, _| panic!()
        )
        .await
        .is_none()
    );
    assert!(!cache_dir(&root).exists());
    set_enabled(&root, true, "mock-key").unwrap();
    assert!(
        request(
            "http://127.0.0.1:1",
            session.search_reader(),
            root.clone(),
            "other-key",
            "test",
            cancel.clone(),
            |_, _| panic!()
        )
        .await
        .is_none()
    );
    assert!(!cache_dir(&root).join(CACHE).exists());
    let (base, worker) = mock_server(|body| {
        assert_eq!(
            body,
            json!({
                "model":"text-embedding-3-small", "dimensions":DIM, "encoding_format":"float",
                "input":["QUERY_CANARY","- TEST_DOCUMENT_CANARY"]
            })
        );
        response()
    });
    let progress = Mutex::new(vec![]);
    let result = request(
        &base,
        session.search_reader(),
        root.clone(),
        "mock-key",
        "QUERY_CANARY",
        cancel.clone(),
        |done, total| progress.lock().unwrap().push((done, total)),
    )
    .await
    .unwrap();
    worker.join().unwrap();
    assert_eq!(*progress.lock().unwrap(), [(0, 1), (1, 1)]);
    assert_eq!(result.remaining, 0);
    assert_eq!(result.semantic().question, unit(0));
    assert_eq!(result.vectors.len(), 1);
    assert_eq!(result.vectors.values().next().unwrap()[0].1[1], 1.);
    let (base, worker) = mock_server(|body| {
        assert_eq!(body["input"], json!(["SECOND_QUERY"]));
        json!({"model":MODEL,"data":[{"index":0,"embedding":unit(2)}]})
    });
    let second = request(
        &base,
        session.search_reader(),
        root.clone(),
        "mock-key",
        "SECOND_QUERY",
        cancel,
        |_, _| {},
    )
    .await
    .unwrap();
    worker.join().unwrap();
    assert_eq!(second.question, unit(2));
    assert_eq!(second.vectors, result.vectors);
    let bytes = fs::read(cache_dir(&root).join(CACHE)).unwrap();
    let contents = String::from_utf8_lossy(&bytes);
    for forbidden in [
        "QUERY_CANARY",
        "TEST_DOCUMENT_CANARY",
        "mock-key",
        "SECOND_QUERY",
    ] {
        assert!(!contents.contains(forbidden));
    }
    assert_eq!(
        database(&root)
            .unwrap()
            .query_row("SELECT count(*) FROM embeddings", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        1
    );
    assert!(!set_enabled(&root, false, "").unwrap());
    assert!(!cache_dir(&root).join(CACHE).exists());
    drop(session);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn cancellation_and_revocation_discard_in_flight_results() {
    let (root, session) = fixture();
    set_enabled(&root, true, "mock-key").unwrap();
    let path = root.clone();
    let (_sender, cancel) = watch::channel(false);
    let (base, worker) = mock_server(move |_| {
        set_enabled(&path, false, "").unwrap();
        set_enabled(&path, true, "mock-key").unwrap();
        response()
    });
    assert!(
        request(
            &base,
            session.search_reader(),
            root.clone(),
            "mock-key",
            "ask",
            cancel,
            |_, _| {}
        )
        .await
        .is_none()
    );
    worker.join().unwrap();
    assert!(!cache_dir(&root).join(CACHE).exists());

    let (sender, cancel) = watch::channel(false);
    let (base, worker) = mock_server(move |_| {
        sender.send(true).unwrap();
        response()
    });
    assert!(
        request(
            &base,
            session.search_reader(),
            root.clone(),
            "mock-key",
            "ask",
            cancel,
            |_, _| {}
        )
        .await
        .is_none()
    );
    worker.join().unwrap();
    assert_eq!(
        prepare(&root, session.search_reader().embedding_blocks())
            .unwrap()
            .remaining,
        1
    );
    drop(session);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn invalid_models_dimensions_indexes_and_nonunit_vectors_are_rejected() {
    for bad in [
        json!({"model":"different","data":[{"index":0,"embedding":unit(1)}]}),
        json!({"model":MODEL,"data":[{"index":0,"embedding":[1.]}]}),
        json!({"model":MODEL,"data":[{"index":0,"embedding":vec![0.; DIM]}]}),
        json!({"model":MODEL,"data":[{"index":1,"embedding":unit(0)}]}),
        json!({"model":MODEL,"data":[]}),
    ] {
        assert!(
            serde_json::from_value::<Response>(bad)
                .unwrap()
                .ordered(1)
                .is_none()
        );
    }
    let mut duplicate = response();
    duplicate["data"][0]["index"] = json!(0);
    assert!(
        serde_json::from_value::<Response>(duplicate)
            .unwrap()
            .ordered(2)
            .is_none()
    );
}

#[test]
fn long_shared_windows_reuse_offsets_across_edits_and_corruption_is_recoverable() {
    let root = unique_temp_dir("ai-embedding-rebuild");
    set_enabled(&root, true, "mock-key").unwrap();
    let text = format!("{}🦀needle", "가".repeat(3950));
    let first = prepare(&root, blocks(&text)).unwrap();
    assert_eq!(first.total, 2);
    let initial = save(&root, first, vec![unit(0), unit(1), unit(2)]).unwrap();
    let key = FileFingerprint::from_text(&text);
    assert!(initial.vectors[&key].len() > 4);
    let edited = prepare(&root, blocks(&format!("{text}!"))).unwrap();
    assert_eq!(edited.remaining, 1);
    assert!(!edited.vectors.contains_key(&key));
    assert!(edited.missing[0].1.text.ends_with("needle!"));
    let db = database(&root).unwrap();
    db.execute("UPDATE embeddings SET v=zeroblob(?1)", [DIM * 4])
        .unwrap();
    db.execute("INSERT INTO embeddings VALUES ('invalid', 0)", [])
        .unwrap();
    drop(db);
    assert_eq!(prepare(&root, blocks(&text)).unwrap().remaining, 2);
    assert_eq!(
        database(&root)
            .unwrap()
            .query_row("SELECT count(*) FROM embeddings", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
    fs::write(cache_dir(&root).join(CACHE), b"damaged data").unwrap();
    assert_eq!(prepare(&root, blocks(&text)).unwrap().remaining, 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn repeated_batches_cover_all_windows_then_prune_deleted_documents() {
    let root = unique_temp_dir("ai-embedding-batches");
    set_enabled(&root, true, "mock-key").unwrap();
    let docs: HashMap<_, _> = (0..BATCH + 1)
        .flat_map(|i| blocks(&format!("note {i}")))
        .collect();
    let first = prepare(&root, docs.clone()).unwrap();
    assert_eq!(first.missing.len(), BATCH);
    assert_eq!(
        save(&root, first, vec![unit(0); BATCH + 1])
            .unwrap()
            .remaining,
        1
    );
    let next = prepare(&root, docs.clone()).unwrap();
    assert_eq!(next.missing.len(), 1);
    let full = save(&root, next, vec![unit(0), unit(1)]).unwrap();
    assert_eq!(full.vectors.len(), docs.len());
    assert_eq!(full.remaining, 0);
    prepare(&root, HashMap::new()).unwrap();
    assert_eq!(
        database(&root)
            .unwrap()
            .query_row("SELECT count(*) FROM embeddings", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn full_multibyte_windows_fit_the_request_byte_budget() {
    let root = unique_temp_dir("ai-embedding-byte-limit");
    set_enabled(&root, true, "mock-key").unwrap();
    let docs = (0..BATCH)
        .flat_map(|i| blocks(&format!("{i:03}{}", "🦀".repeat(WINDOW - 3))))
        .collect();
    let batch = prepare(&root, docs).unwrap();
    let bytes: usize = batch.missing.iter().map(|(_, w)| w.text.len()).sum();
    assert!((BATCH_BYTES - 4 * WINDOW..=BATCH_BYTES).contains(&bytes));
    assert_eq!(batch.remaining, BATCH);
    fs::remove_dir_all(root).unwrap();
}

// One opt-in API request over synthetic data. Never read the user's saved
// credentials, workspace, or default API key, even under --include-ignored.
#[tokio::test]
#[ignore = "Manual model calibration only. Requires UNISEQ_EVAL_OPENAI_KEY."]
async fn openai_semantic_search() {
    use uniseq_backend::NoteQuery;
    let Ok(key) = std::env::var("UNISEQ_EVAL_OPENAI_KEY") else {
        eprintln!("Skipped live evaluation: no UNISEQ_EVAL_OPENAI_KEY.");
        return;
    };
    #[derive(Deserialize)]
    struct Fixture {
        notes: Vec<(String, String)>,
        queries: Vec<(String, Option<String>)>,
        holdout: Vec<(String, Option<String>)>,
    }
    let data: Fixture =
        serde_json::from_str(include_str!("../../../tests/fixtures/ai-semantic.json")).unwrap();
    let root = unique_temp_dir("ai-embedding-eval");
    uniseq_backend::prepare_workspace_root(&root).unwrap();
    for (path, text) in &data.notes {
        write_workspace_file(&root, path, &format!("- {text}"));
    }
    let workspace = WorkspaceSession::open(&root).unwrap();
    let reader = workspace.search_reader();
    let blocks = reader.embedding_blocks();
    assert_eq!(blocks.len(), data.notes.len() - 1);
    let input: Vec<_> = blocks
        .values()
        .map(String::as_str)
        .chain(
            data.queries
                .iter()
                .chain(&data.holdout)
                .map(|(q, _)| q.as_str()),
        )
        .collect();
    assert!(input.iter().all(|s| !s.contains("PRIVATE_CANARY")));
    let mut rows = encode(crate::ai::OPENAI_API_BASE, &key, &input)
        .await
        .expect("OpenAI did not return valid embeddings")
        .into_iter();
    let vectors = blocks
        .keys()
        .map(|id| (*id, vec![(0, Arc::from(rows.next().unwrap()))]))
        .collect();
    for (label, questions) in [("calibration", &data.queries), ("holdout", &data.holdout)] {
        let mut found = 0;
        let mut unrelated = 0;
        for (question, target) in questions {
            let vector = rows.next().unwrap();
            // Isolate the vector contribution from lexical matching and tool selection.
            let hits = reader
                .retrieve_notes(NoteQuery {
                    semantic: Some(SemanticQuery {
                        vectors: &vectors,
                        question: &vector,
                    }),
                    ..Default::default()
                })
                .notes;
            assert!(hits.iter().all(|n| !n.text.contains("PRIVATE_CANARY")));
            let matched = target
                .as_ref()
                .is_some_and(|needle| hits.iter().any(|n| n.text.contains(needle)));
            found += usize::from(matched);
            unrelated += usize::from(target.is_none() && !hits.is_empty());
            println!("{question} matched={matched} hits={}", hits.len());
        }
        let expected = questions.iter().filter(|(_, t)| t.is_some()).count();
        println!("{label}: recall@4={found}/{expected}, unrelated queries with hits={unrelated}");
        assert_eq!(unrelated, 0);
        assert!(found + 1 >= expected, "low cross-language recall");
    }
    drop(workspace);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "Synthetic disk timings only, no model or network"]
fn local_cache_edit_cost() {
    use std::time::Instant;
    let root = unique_temp_dir("embedding-timing");
    set_enabled(&root, true, "mock-key").unwrap();
    let mut docs: HashMap<_, _> = (0..12000)
        .flat_map(|i| blocks(&format!("Research log {i} navigation and backlinks")))
        .collect();
    let db = database(&root).unwrap();
    let bytes: Vec<u8> = unit(0).iter().flat_map(|x| x.to_le_bytes()).collect();
    db.execute_batch("BEGIN").unwrap();
    for text in docs.values() {
        db.execute(
            "INSERT INTO embeddings VALUES (?1,?2)",
            params![digest(&SHA256, text.as_bytes()).as_ref(), bytes],
        )
        .unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    let start = Instant::now();
    assert_eq!(prepare(&root, docs.clone()).unwrap().remaining, 0);
    let cold = start.elapsed();
    docs.remove(&FileFingerprint::from_text(
        "Research log 0 navigation and backlinks",
    ));
    docs.extend(blocks("new entry"));
    let start = Instant::now();
    assert_eq!(prepare(&root, docs).unwrap().remaining, 1);
    let edit = start.elapsed();
    println!(
        "12k vectors: SQLite reopen + load {cold:?}, warm replace one {edit:?} (includes hash and disk scan, excludes API)"
    );
    fs::remove_dir_all(root).unwrap();
}
