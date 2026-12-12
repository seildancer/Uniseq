//! Local, rebuildable cache. Only content keys and normalized vectors reach
//! SQLite. Source paths, text, questions and the queue never leave memory.
use super::{AppState, CommandResult, ErrorDto, ai_chat_dir_path, workspace_path_to_string};
use ring::digest::{SHA256, digest};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;
use uniseq_backend::{FileFingerprint, NoteVectors};

const DIM: usize = 384;
const BATCH: usize = 8;
// Changing the tokenizer, model weights, prefixes, pooling or chunk boundaries
// invalidates the whole cache. Old database files are never read by new models.
const CACHE: &str = "e5-ko-v2-int8-1.0.0-384-v1.sqlite";
const WINDOW: usize = 384;
const OVERLAP: usize = 64;

type Key = [u8; 32];

struct Pending {
    key: Key,
    text: String,
}

/// One vector for a content-addressed window. An outline may mention the
/// same window several times; each occurrence retains its own excerpt offset.
#[derive(Default)]
struct Window {
    slots: Vec<(FileFingerprint, usize)>,
    vector: Option<Arc<[f32]>>,
}

impl Window {
    fn fill(&mut self, vectors: &mut NoteVectors, vector: Arc<[f32]>) {
        for &(id, start) in &self.slots {
            vectors.entry(id).or_default().push((start, vector.clone()));
        }
        self.vector = Some(vector);
    }
}

fn chunks(mut rest: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .nth(WINDOW)
            .map_or(rest.len(), |(i, _)| i);
        let result = (start, &rest[..end]);
        if end == rest.len() {
            rest = "";
        } else {
            let step = WINDOW - OVERLAP;
            rest = &rest[rest.char_indices().nth(step).unwrap().0..];
            start += step;
        }
        Some(result)
    })
}

#[derive(Default)]
pub(super) struct Index {
    root: PathBuf,
    temporary: bool,
    cache: Option<Connection>,
    vectors: NoteVectors,
    pending: VecDeque<Pending>,
    windows: HashMap<Key, Window>,
    ticket: u64,
}

#[derive(Serialize)]
pub(super) struct Batch {
    ticket: String,
    texts: Vec<String>,
    total: usize,
    remaining: usize,
}

#[derive(Deserialize)]
pub(super) struct Completed {
    ticket: String,
    vectors: Vec<Vec<f32>>,
}

pub(super) fn valid(v: &[f32]) -> bool {
    v.len() == DIM && (v.iter().map(|x| x * x).sum::<f32>() - 1.).abs() < 0.01
}

fn open_cache(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    // A locked optional cache must not stall foreground retrieval.
    db.busy_timeout(std::time::Duration::from_millis(150))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF;
        CREATE TABLE IF NOT EXISTS embeddings (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;",
    )?;
    Ok(db)
}

fn database(root: &Path) -> Option<Connection> {
    let dir = ai_chat_dir_path(root).join(".cache");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(CACHE);
    match open_cache(&path) {
        Ok(db) => Some(db),
        Err(error)
            if matches!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ) =>
        {
            std::fs::rename(
                &path,
                dir.join(format!("{CACHE}.{}.tmp", super::unix_timestamp_string())),
            )
            .ok()?;
            open_cache(&path).ok()
        }
        _ => None, // Read-only workspace or another writer. Still search in memory.
    }
}

fn prune(tx: &rusqlite::Transaction<'_>, keys: Vec<Key>) -> rusqlite::Result<()> {
    let mut delete = tx.prepare("DELETE FROM embeddings WHERE k=?1")?;
    for key in keys {
        delete.execute([key])?;
    }
    Ok(())
}

// Reconcile disk only on cold start. Read BLOBs by reference so a damaged
// or stale cache row is never copied into the in-memory index.
fn load_cache(
    db: &mut Connection,
    windows: &mut HashMap<Key, Window>,
    vectors: &mut NoteVectors,
) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    let mut stale = Vec::new();
    let mut malformed_keys = false;
    {
        let mut statement = tx.prepare("SELECT k,v FROM embeddings")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let Ok(key) = row.get::<_, Key>(0) else {
                malformed_keys = true;
                continue;
            };
            if let Some(window) = windows.get_mut(&key)
                && let Ok(bytes) = row.get_ref(1)?.as_blob()
                && bytes.len() == DIM * 4
            {
                let values: Vec<_> = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(f32::from_le_bytes)
                    .collect();
                if valid(&values) {
                    window.fill(vectors, values.into());
                    continue;
                }
            }
            stale.push(key);
        }
    }
    if malformed_keys {
        tx.execute(
            "DELETE FROM embeddings WHERE typeof(k) != 'blob' OR length(k) != 32",
            [],
        )?;
    }
    prune(&tx, stale)?;
    tx.commit()
}

impl Index {
    pub(super) fn for_root(&self, root: &Path) -> Option<&NoteVectors> {
        (root == self.root).then_some(&self.vectors)
    }

    pub(super) fn for_mode(&self, root: &Path, temporary: bool) -> Option<&NoteVectors> {
        self.for_root(root).filter(|_| self.temporary == temporary)
    }

    fn begin(
        &mut self,
        root: &Path,
        blocks: HashMap<FileFingerprint, String>,
        temporary: bool,
    ) -> Batch {
        let warm = self.root == root && self.temporary == temporary && self.pending.is_empty();
        if warm {
            if self.vectors.len() == blocks.len()
                && blocks.keys().all(|id| self.vectors.contains_key(id))
            {
                return self.batch();
            }
            // Keep unowned windows until changed outlines have been split:
            // a single edit can invalidate a block but leave most windows intact.
            self.vectors.retain(|id, _| blocks.contains_key(id));
            for window in self.windows.values_mut() {
                window.slots.retain(|(id, _)| blocks.contains_key(id));
            }
        } else {
            self.root = root.to_owned();
            self.temporary = temporary;
            self.cache = None;
            self.windows.clear();
            self.vectors.clear();
            self.pending.clear();
        }

        for (id, text) in blocks {
            if self.vectors.contains_key(&id) {
                continue;
            }
            for (start, part) in chunks(&text) {
                let key: Key = digest(&SHA256, part.as_bytes())
                    .as_ref()
                    .try_into()
                    .unwrap();
                let window = self.windows.entry(key).or_insert_with(|| {
                    self.pending.push_back(Pending {
                        key,
                        text: part.to_owned(),
                    });
                    Window::default()
                });
                window.slots.push((id, start));
                if let Some(vector) = &window.vector {
                    self.vectors
                        .entry(id)
                        .or_default()
                        .push((start, vector.clone()));
                }
            }
        }

        let mut stale = Vec::new();
        self.windows.retain(|&key, window| {
            if window.slots.is_empty() {
                stale.push(key);
                false
            } else {
                true
            }
        });
        if !temporary
            && (!self.windows.is_empty() || ai_chat_dir_path(root).join(".cache").exists())
            && let Some(mut db) = database(root)
        {
            let synced = if warm {
                db.transaction().and_then(|tx| {
                    prune(&tx, stale)?;
                    tx.commit()
                })
            } else {
                let result = load_cache(&mut db, &mut self.windows, &mut self.vectors);
                self.pending
                    .retain(|item| self.windows[&item.key].vector.is_none());
                result
            };
            if synced.is_ok() {
                self.cache = Some(db);
            }
        }
        self.batch()
    }

    fn batch(&mut self) -> Batch {
        self.ticket = self.ticket.wrapping_add(1);
        if self.pending.is_empty() {
            self.cache = None;
        }
        Batch {
            ticket: self.ticket.to_string(),
            texts: self
                .pending
                .iter()
                .take(BATCH)
                .map(|c| c.text.clone())
                .collect(),
            remaining: self.pending.len(),
            total: self.windows.len(),
        }
    }

    fn accept(&mut self, root: &Path, temporary: bool, done: Completed) -> CommandResult<Batch> {
        if root != self.root
            || self.temporary != temporary
            || self.pending.is_empty()
            || done.ticket != self.ticket.to_string()
            || done.vectors.len() != self.pending.len().min(BATCH)
            || !done.vectors.iter().all(|v| valid(v))
        {
            return Err(ErrorDto::invalid_ai_chat_message(
                "Invalid or expired local search batch",
            ));
        }
        let mut rows = Vec::new();
        for v in done.vectors {
            let key = self.pending.pop_front().unwrap().key;
            let vector: Arc<[f32]> = v.into();
            self.windows
                .get_mut(&key)
                .unwrap()
                .fill(&mut self.vectors, vector.clone());
            rows.push((key, vector));
        }
        if let Some(db) = &mut self.cache {
            let persist = || -> rusqlite::Result<()> {
                let tx = db.transaction()?;
                for (key, vector) in rows {
                    let bytes: Vec<u8> = vector.iter().flat_map(|x| x.to_le_bytes()).collect();
                    tx.execute(
                        "INSERT OR REPLACE INTO embeddings VALUES (?1, ?2)",
                        params![key, bytes],
                    )?;
                }
                tx.commit()
            };
            if persist().is_err() {
                self.cache = None;
            }
        }
        Ok(self.batch())
    }
}

#[tauri::command(async)]
pub(super) fn release_ai_embeddings(state: State<'_, AppState>, root: String, ticket: String) {
    let mut index = state.ai_index.lock().unwrap();
    if workspace_path_to_string(&index.root) == root && ticket == index.ticket.to_string() {
        *index = Index {
            ticket: index.ticket.wrapping_add(1),
            ..Index::default()
        };
    }
}

#[tauri::command]
pub(super) async fn ai_embedding_batch(
    state: State<'_, AppState>,
    root: String,
    temporary: bool,
    completed: Option<Completed>,
) -> CommandResult<Batch> {
    let (path, reader, temporary) = {
        let controller = state.controller.lock().unwrap();
        let workspace = controller.session()?;
        let path = workspace.workspace_root();
        if workspace_path_to_string(&path) != root {
            return Err(ErrorDto::no_workspace_open());
        }
        let private = matches!(
            controller.active_ai_chat_session,
            Some(super::ActiveAiChatSession::Private { .. })
        );
        (path, workspace.search_reader(), temporary || private)
    };
    let shared = state.ai_index.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut index = shared.lock().unwrap();
        match completed {
            None => Ok(index.begin(&path, reader.embedding_blocks(), temporary)),
            Some(done) => index.accept(&path, temporary, done),
        }
    })
    .await
    .map_err(|_| ErrorDto::ai_chat_request("Local search index unavailable"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ai_context, unique_temp_dir, write_workspace_file};
    use uniseq_backend::WorkspaceSession;

    fn blocks(text: &str) -> HashMap<FileFingerprint, String> {
        HashMap::from([(FileFingerprint::from_text(text), text.to_owned())])
    }

    fn unit() -> Vec<f32> {
        let mut vector = vec![0.; DIM];
        vector[0] = 1.;
        vector
    }

    #[test]
    fn index_is_incremental_local_and_recoverable() {
        let root = unique_temp_dir("local-index");
        let other = unique_temp_dir("local-index-private");
        let mut index = Index::default();
        let long = format!("{}🦀needle", "가".repeat(3950));
        let batch = index.begin(&root, blocks(&long), false);
        assert_eq!(batch.total, 2, "repeated chunks must share an embedding");
        assert!(batch.texts.iter().any(|s| s.ends_with("needle")));
        let done = || Completed {
            ticket: batch.ticket.clone(),
            vectors: vec![unit(); batch.total],
        };
        assert!(index.accept(&other, false, done()).is_err());
        assert!(
            index
                .accept(
                    &root,
                    false,
                    Completed {
                        ticket: batch.ticket.clone(),
                        vectors: vec![vec![1.]; batch.total]
                    }
                )
                .is_err()
        );
        assert_eq!(index.accept(&root, false, done()).unwrap().remaining, 0);
        assert!(index.accept(&root, false, done()).is_err());
        assert!(index.for_root(&other).is_none());
        let mut reopened = Index::default();
        assert_eq!(reopened.begin(&root, blocks(&long), false).remaining, 0);
        assert!(reopened.vectors.values().next().unwrap().len() > 10);
        let changed = reopened.begin(&root, blocks(&format!("{long}!")), false);
        assert_eq!(changed.remaining, 1);
        assert!(
            !reopened
                .vectors
                .contains_key(&FileFingerprint::from_text(&long))
        );
        reopened.begin(&root, HashMap::new(), false);
        let cache = ai_chat_dir_path(&root).join(".cache").join(CACHE);
        let db = Connection::open(&cache).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM embeddings", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            0
        );
        drop(db);
        std::fs::write(&cache, b"damaged data").unwrap();
        assert_eq!(reopened.begin(&root, blocks("test"), false).remaining, 1);
        assert!(reopened.cache.is_some());
        let private = reopened.begin(&other, blocks("no writes"), true);
        reopened
            .accept(
                &other,
                true,
                Completed {
                    ticket: private.ticket,
                    vectors: vec![unit()],
                },
            )
            .unwrap();
        assert!(!ai_chat_dir_path(&other).exists());
        std::fs::remove_dir_all(root).unwrap();
        assert!(!other.exists());
    }

    fn finish(index: &mut Index, root: &Path, mut batch: Batch) {
        while batch.remaining > 0 {
            batch = index
                .accept(
                    root,
                    index.temporary,
                    Completed {
                        ticket: batch.ticket,
                        vectors: vec![unit(); batch.texts.len()],
                    },
                )
                .unwrap();
        }
    }

    #[test]
    fn warm_edit_keeps_vectors_and_prunes_only_the_last_owner() {
        let root = unique_temp_dir("index-shared");
        let mut index = Index::default();
        let common = "공".repeat(WINDOW);
        let one = format!("{common} owner one");
        let two = format!("{common} owner two");
        let changed = format!("{common} owner changed");
        let mut initial = blocks(&one);
        initial.extend(blocks(&two));
        let batch = index.begin(&root, initial, false);
        assert_eq!(batch.total, 3);
        finish(&mut index, &root, batch);
        let fp = FileFingerprint::from_text;
        let at = |index: &Index, text: &str, offset| {
            index.vectors[&fp(text)]
                .iter()
                .find(|(start, _)| *start == offset)
                .unwrap()
                .1
                .clone()
        };
        let shared = at(&index, &one, 0);
        let stable = at(&index, &two, WINDOW - OVERLAP);
        assert!(Arc::ptr_eq(&shared, &at(&index, &two, 0)));
        let mut edited = blocks(&two);
        edited.extend(blocks(&changed));
        let batch = index.begin(&root, edited, false);
        assert_eq!(batch.remaining, 1);
        assert!(batch.texts[0].ends_with("owner changed"));
        finish(&mut index, &root, batch);
        assert!(Arc::ptr_eq(&shared, &at(&index, &changed, 0)));
        assert!(Arc::ptr_eq(&stable, &at(&index, &two, WINDOW - OVERLAP)));
        assert!(!index.vectors.contains_key(&fp(&one)));
        assert_eq!(index.begin(&root, blocks(&changed), false).remaining, 0);
        let db = database(&root).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM embeddings", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            2
        );
        let mut cold = Index::default();
        assert_eq!(cold.begin(&root, blocks(&changed), false).remaining, 0);
        let stale = index.begin(&root, blocks(&one), false);
        assert_eq!(stale.remaining, 1);
        drop(db);
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn temporary_switch_rejects_late_batches_without_persisting_or_reusing_private_vectors() {
        let root = unique_temp_dir("index-mode");
        let mut index = Index::default();
        let batch = index.begin(&root, blocks("common"), false);
        let late = || Completed {
            ticket: batch.ticket.clone(),
            vectors: vec![unit()],
        };
        assert!(index.accept(&root, true, late()).is_err());
        assert!(index.for_mode(&root, true).is_none());
        let private = index.begin(&root, blocks("common"), true);
        assert!(index.accept(&root, false, late()).is_err());
        finish(&mut index, &root, private);
        assert!(index.for_mode(&root, false).is_none());
        let private_again = index.begin(&root, blocks("common"), true);
        assert_eq!(private_again.remaining, 0);
        let public = index.begin(&root, blocks("common"), false);
        assert_eq!(public.remaining, 1);
        finish(&mut index, &root, public);
        let private = index.begin(&root, blocks("common"), true);
        assert_eq!(private.remaining, 1);
        assert!(index.cache.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_blob_is_repaired_without_reencoding_other_rows() {
        let root = unique_temp_dir("index-row");
        let mut index = Index::default();
        let input = || blocks("keep").into_iter().chain(blocks("repair")).collect();
        let batch = index.begin(&root, input(), false);
        finish(&mut index, &root, batch);
        let db = database(&root).unwrap();
        db.execute(
            "UPDATE embeddings SET v=zeroblob(?1) WHERE k=?2",
            params![DIM * 4, digest(&SHA256, b"repair").as_ref()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO embeddings (k,v) VALUES (zeroblob(256),'invalid')",
            [],
        )
        .unwrap();
        drop(db);
        let mut disk = Index::default();
        let batch = disk.begin(&root, input(), false);
        assert_eq!(batch.texts, vec!["repair"]);
        finish(&mut disk, &root, batch);
        assert_eq!(
            database(&root)
                .unwrap()
                .query_row("SELECT count(*) FROM embeddings", [], |row| row
                    .get::<_, usize>(0))
                .unwrap(),
            2
        );
        assert_eq!(Index::default().begin(&root, input(), false).remaining, 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "Timing probe for a single edit to a populated 12k-window disk cache"]
    fn local_cache_edit_cost() {
        use std::time::Instant;
        let root = unique_temp_dir("index-benchmark");
        let mut index = Index::default();
        let mut notes: HashMap<_, _> = (0..12000)
            .map(|i| {
                let text = format!("Research log {i} navigation and backlinks");
                (FileFingerprint::from_text(&text), text)
            })
            .collect();
        let batch = index.begin(&root, notes.clone(), false);
        finish(&mut index, &root, batch);
        drop(index);
        let mut index = Index::default();
        let input = notes.clone();
        let start = Instant::now();
        assert_eq!(index.begin(&root, input, false).remaining, 0);
        let cold = start.elapsed();
        let old = *notes.keys().next().unwrap();
        notes.remove(&old);
        notes.extend(blocks("new entry"));
        let start = Instant::now();
        let batch = index.begin(&root, notes, false);
        let edit = start.elapsed();
        assert_eq!(batch.texts, vec!["new entry"]);
        println!(
            "12k vectors: SQLite reopen + load {cold:?}, warm replace one {edit:?} (excludes input construction and inference)"
        );
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[derive(Deserialize)]
    struct Fixture {
        notes: Vec<(String, String)>,
        queries: Vec<(String, Option<String>)>,
        holdout: Vec<(String, Option<String>)>,
    }

    #[test]
    #[ignore = "Requires Node and npm ci --prefix web. Runs the actual bundled WASM encoder."]
    fn bundled_semantic_search() {
        use std::process::{Command, Stdio};
        let data: Fixture =
            serde_json::from_str(include_str!("../../tests/fixtures/ai-semantic.json")).unwrap();
        let root = unique_temp_dir("ai-e5-eval");
        uniseq_backend::prepare_workspace_root(&root).unwrap();
        for (path, text) in &data.notes {
            write_workspace_file(&root, path, &format!("- {text}"));
        }
        let workspace = WorkspaceSession::open(&root).unwrap();
        let reader = workspace.search_reader();
        let mut index = Index::default();
        let mut batch = index.begin(&root, reader.embedding_blocks(), false);
        assert_eq!(batch.total, data.notes.len() - 1);
        let mut inputs: Vec<_> = index
            .pending
            .iter()
            .map(|c| (c.text.as_str(), false))
            .collect();
        assert!(
            inputs
                .iter()
                .all(|(text, _)| !text.contains("PRIVATE_CANARY"))
        );
        inputs.extend(
            data.queries
                .iter()
                .chain(&data.holdout)
                .map(|(q, _)| (q.as_str(), true)),
        );
        let mut encoder = Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../scripts/encode-ai-eval.mjs"
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(encoder.stdin.take().unwrap(), &inputs).unwrap();
        let output = encoder.wait_with_output().unwrap();
        assert!(output.status.success());
        let mut vectors: VecDeque<Vec<f32>> = serde_json::from_slice(&output.stdout).unwrap();
        while !batch.texts.is_empty() {
            let n = batch.texts.len();
            batch = index
                .accept(
                    &root,
                    false,
                    Completed {
                        ticket: batch.ticket,
                        vectors: vectors.drain(..n).collect(),
                    },
                )
                .unwrap();
        }
        for (name, questions) in [("calibration", &data.queries), ("holdout", &data.holdout)] {
            let mut baseline = 0;
            let mut found = 0;
            let mut unrelated = 0;
            for (question, needle) in questions {
                let query = vectors.pop_front().unwrap();
                let view = serde_json::from_value(serde_json::json!({"embedding":query})).unwrap();
                let plain = ai_context::search(&reader, question, Default::default(), None);
                let result = ai_context::search_with_vectors(
                    &reader,
                    question,
                    view,
                    None,
                    index.for_root(&root),
                );
                assert!(
                    result
                        .notes
                        .iter()
                        .all(|n| !n.text.contains("PRIVATE_CANARY"))
                );
                println!(
                    "{question} hits={:?}",
                    result.notes.iter().map(|n| &n.text).collect::<Vec<_>>()
                );
                if let Some(needle) = needle {
                    baseline += usize::from(plain.notes.iter().any(|n| n.text.contains(needle)));
                    found += usize::from(result.notes.iter().any(|n| n.text.contains(needle)));
                } else {
                    unrelated += result.notes.len();
                }
            }
            println!("{name} lexical={baseline}, hybrid={found}, irrelevant={unrelated}");
            assert_eq!(unrelated, 0);
            assert!(found > baseline);
            if name == "calibration" {
                assert_eq!(
                    found,
                    questions
                        .iter()
                        .filter(|(_, expected)| expected.is_some())
                        .count()
                );
            } else {
                assert!(found >= 4);
            }
        }
        drop(workspace);
        std::fs::remove_dir_all(root).unwrap();
    }
}
