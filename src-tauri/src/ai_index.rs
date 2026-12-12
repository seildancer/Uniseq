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

struct Chunk {
    block: FileFingerprint,
    start: usize,
    text: String,
}

impl Chunk {
    fn key(&self) -> Vec<u8> {
        digest(&SHA256, self.text.as_bytes()).as_ref().to_vec()
    }
}

fn chunks(block: FileFingerprint, text: &str) -> Vec<Chunk> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest
            .char_indices()
            .nth(WINDOW)
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        result.push(Chunk {
            block,
            start,
            text: rest[..end].to_owned(),
        });
        if end == rest.len() {
            break;
        }
        let step = WINDOW - OVERLAP;
        rest = &rest[rest.char_indices().nth(step).unwrap().0..];
        start += step;
    }
    result
}

#[derive(Default)]
pub(super) struct Index {
    root: PathBuf,
    temporary: bool,
    cache: Option<Connection>,
    vectors: NoteVectors,
    pending: VecDeque<Chunk>,
    duplicates: HashMap<Vec<u8>, Vec<(FileFingerprint, usize)>>,
    ticket: u64,
    total: usize,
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

fn load_cache(
    db: &mut Connection,
    needed: &HashMap<Vec<u8>, Vec<Chunk>>,
) -> rusqlite::Result<HashMap<Vec<u8>, Arc<[f32]>>> {
    let tx = db.transaction()?;
    let mut cached = HashMap::new();
    let mut stale = Vec::new();
    {
        let mut statement = tx.prepare("SELECT k,v FROM embeddings")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let key: Vec<u8> = row.get(0)?;
            let bytes: Vec<u8> = row.get(1)?;
            if needed.contains_key(&key) && bytes.len() == DIM * 4 {
                let values: Vec<_> = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(f32::from_le_bytes)
                    .collect();
                if valid(&values) {
                    cached.insert(key, Arc::from(values));
                    continue;
                }
            }
            stale.push(key);
        }
    }
    for key in stale {
        tx.execute("DELETE FROM embeddings WHERE k=?1", [key])?;
    }
    tx.commit()?;
    Ok(cached)
}

impl Index {
    pub(super) fn for_root(&self, root: &Path) -> Option<&NoteVectors> {
        (root == self.root).then_some(&self.vectors)
    }

    fn begin(
        &mut self,
        root: &Path,
        blocks: HashMap<FileFingerprint, String>,
        temporary: bool,
    ) -> Batch {
        if self.root == root
            && self.temporary == temporary
            && self.pending.is_empty()
            && !blocks.is_empty()
            && self.vectors.len() == blocks.len()
            && blocks.keys().all(|block| self.vectors.contains_key(block))
        {
            return self.batch();
        }
        self.root = root.to_owned();
        self.temporary = temporary;
        self.vectors.clear();
        self.pending.clear();
        let mut needed: HashMap<Vec<u8>, Vec<Chunk>> = HashMap::new();
        for (fingerprint, text) in blocks {
            for chunk in chunks(fingerprint, &text) {
                needed.entry(chunk.key()).or_default().push(chunk);
            }
        }
        self.cache =
            if temporary || needed.is_empty() && !ai_chat_dir_path(root).join(".cache").exists() {
                None
            } else {
                database(root)
            };
        let cached = self
            .cache
            .as_mut()
            .and_then(|db| load_cache(db, &needed).ok())
            .unwrap_or_default();
        self.total = needed.len();
        self.duplicates.clear();
        for (key, mut chunks) in needed {
            if let Some(vector) = cached.get(&key) {
                for c in chunks {
                    self.vectors
                        .entry(c.block)
                        .or_default()
                        .push((c.start, vector.clone()));
                }
            } else {
                let primary = chunks.pop().unwrap();
                if !chunks.is_empty() {
                    self.duplicates.insert(
                        key,
                        chunks.into_iter().map(|c| (c.block, c.start)).collect(),
                    );
                }
                self.pending.push_back(primary);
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
            total: self.total,
        }
    }

    fn accept(&mut self, root: &Path, done: Completed) -> CommandResult<Batch> {
        if root != self.root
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
            let chunk = self.pending.pop_front().unwrap();
            let key = chunk.key();
            let vector: Arc<[f32]> = v.into();
            if let Some(duplicates) = self.duplicates.remove(&key) {
                for (id, start) in duplicates {
                    self.vectors
                        .entry(id)
                        .or_default()
                        .push((start, vector.clone()));
                }
            }
            self.vectors
                .entry(chunk.block)
                .or_default()
                .push((chunk.start, vector.clone()));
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
            Some(done) => index.accept(&path, done),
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
        assert!(index.accept(&other, done()).is_err());
        assert!(
            index
                .accept(
                    &root,
                    Completed {
                        ticket: batch.ticket.clone(),
                        vectors: vec![vec![1.]; batch.total]
                    }
                )
                .is_err()
        );
        assert_eq!(index.accept(&root, done()).unwrap().remaining, 0);
        assert!(index.accept(&root, done()).is_err());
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
