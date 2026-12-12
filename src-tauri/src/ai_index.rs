//! Opt-in OpenAI embeddings. Only a signed opt-in marker, hashes and document
//! vectors persist in the local workspace cache. The current question is the
//! first input and its vector never becomes a cache entry.
use super::{
    AppState, CommandResult, ErrorDto, ai, ai_chat_dir_path, ai_settings, sync,
    workspace_path_to_string,
};
use ring::digest::{SHA256, digest};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, params};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, State};
use tokio::sync::watch;
use uniseq_backend::{FileFingerprint, NoteVectors, SemanticQuery, WorkspaceSearch};

const MODEL: &str = "text-embedding-3-small";
const DIM: usize = 512;
const WINDOW: usize = 768;
const OVERLAP: usize = 96;
// One request per question. Bound both response size (vector count) and
// input size. Even one token per byte fits 300k total and 8192 per input.
const BATCH: usize = 256;
const BATCH_BYTES: usize = 192 * 1024;
const QUESTION_CHARS: usize = 1536;
const CACHE: &str = "text-embedding-3-small-512-v1.sqlite";
const CONSENT: &str = "openai-embeddings-enabled-v1";
// Coordinate revocation with local transactions. Never hold across HTTP.
static CACHE_LOCK: Mutex<()> = Mutex::new(());
type Key = [u8; 32];
type Nonce = [u8; 16];

fn cache_dir(root: &Path) -> PathBuf {
    ai_chat_dir_path(root).join(".cache")
}

fn credential(api_key: &str) -> Option<hmac::Key> {
    let key = api_key.trim().as_bytes();
    (!key.is_empty()).then(|| hmac::Key::new(hmac::HMAC_SHA256, key))
}

// A copied workspace must not authorize uploads under a different key or
// root. A fresh nonce also invalidates late replies after disable/enable.
fn consent_message(root: &Path, nonce: &Nonce) -> Vec<u8> {
    [
        CONSENT.as_bytes(),
        nonce,
        workspace_path_to_string(root).as_bytes(),
    ]
    .concat()
}

fn consent(root: &Path, key: &hmac::Key) -> Option<Nonce> {
    let mut file = fs::File::open(cache_dir(root).join(CONSENT)).ok()?;
    let mut nonce = Nonce::default();
    let mut tag = [0; 32];
    if file.metadata().ok()?.len() != (nonce.len() + tag.len()) as u64 {
        return None;
    }
    file.read_exact(&mut nonce).ok()?;
    file.read_exact(&mut tag).ok()?;
    hmac::verify(key, &consent_message(root, &nonce), &tag).ok()?;
    Some(nonce)
}

pub(super) fn enabled(root: &Path, api_key: &str) -> bool {
    credential(api_key).is_some_and(|key| consent(root, &key).is_some())
}

fn remove(path: &Path) -> CommandResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ErrorDto::io(path, &e)),
    }
}

fn set_enabled(root: &Path, value: bool, api_key: &str) -> CommandResult<bool> {
    let _guard = CACHE_LOCK.lock().unwrap();
    let dir = cache_dir(root);
    let marker = dir.join(CONSENT);
    if value {
        let key = credential(api_key)
            .ok_or_else(|| ErrorDto::ai_chat_config("OpenAI API key is required"))?;
        if consent(root, &key).is_none() {
            let mut nonce = Nonce::default();
            SystemRandom::new()
                .fill(&mut nonce)
                .map_err(|_| ErrorDto::ai_chat_config("Cannot enable embeddings"))?;
            let tag = hmac::sign(&key, &consent_message(root, &nonce));
            sync::write_file_atomically(&marker, &[nonce.as_slice(), tag.as_ref()].concat())?;
        }
    } else {
        remove(&marker)?;
        for name in [CACHE, "e5-ko-v2-int8-1.0.0-384-v1.sqlite"] {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                remove(&dir.join(format!("{name}{suffix}")))?;
            }
        }
    }
    Ok(value)
}

fn workspace(state: &AppState, root: &str) -> CommandResult<PathBuf> {
    let path = state.controller.lock().unwrap().session()?.workspace_root();
    if workspace_path_to_string(&path) != root.replace('\\', "/") {
        return Err(ErrorDto::no_workspace_open());
    }
    Ok(path)
}

#[tauri::command(async)]
pub(super) fn get_ai_embedding_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    root: String,
) -> CommandResult<bool> {
    let path = workspace(&state, &root)?;
    let key = ai_settings::get_ai_chat_api_key(app)?.unwrap_or_default();
    Ok(enabled(&path, &key))
}

#[tauri::command(async)]
pub(super) fn set_ai_embedding_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    root: String,
    enabled: bool,
) -> CommandResult<bool> {
    let path = workspace(&state, &root)?;
    let key = if enabled {
        ai_settings::get_ai_chat_api_key(app)?.unwrap_or_default()
    } else {
        String::new()
    };
    set_enabled(&path, enabled, &key)
}

pub(super) struct Embeddings {
    vectors: NoteVectors,
    question: Vec<f32>,
    pub remaining: usize,
}

impl Embeddings {
    pub fn semantic(&self) -> SemanticQuery<'_> {
        SemanticQuery {
            vectors: &self.vectors,
            question: &self.question,
        }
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

fn valid(vector: &[f32]) -> bool {
    vector.len() == DIM && (vector.iter().map(|x| x * x).sum::<f32>() - 1.).abs() < 0.01
}

fn open_cache(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_millis(150))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF;
         CREATE TABLE IF NOT EXISTS embeddings (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;",
    )?;
    Ok(db)
}

fn database(root: &Path) -> rusqlite::Result<Connection> {
    let path = cache_dir(root).join(CACHE);
    match open_cache(&path) {
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ) =>
        {
            // Only discard the rebuildable, version-specific file.
            if fs::remove_file(&path).is_err() {
                return Err(e);
            }
            open_cache(&path)
        }
        result => result,
    }
}

struct Window {
    text: String,
    slots: Vec<(FileFingerprint, usize)>,
}

impl Window {
    fn attach(self, vectors: &mut NoteVectors, values: Vec<f32>) {
        let vector: Arc<[f32]> = values.into();
        for (id, start) in self.slots {
            vectors.entry(id).or_default().push((start, vector.clone()));
        }
    }
}

struct Batch {
    vectors: NoteVectors,
    missing: Vec<(Key, Window)>,
    total: usize,
    remaining: usize,
}

fn prepare(root: &Path, blocks: HashMap<FileFingerprint, String>) -> rusqlite::Result<Batch> {
    let mut windows = BTreeMap::new();
    for (id, text) in blocks {
        for (start, part) in chunks(&text) {
            if part.trim().is_empty() {
                continue;
            }
            let key: Key = digest(&SHA256, part.as_bytes())
                .as_ref()
                .try_into()
                .unwrap();
            windows
                .entry(key)
                .or_insert_with(|| Window {
                    text: part.to_owned(),
                    slots: Vec::new(),
                })
                .slots
                .push((id, start));
        }
    }
    let total = windows.len();
    let mut vectors = NoteVectors::new();
    let mut db = database(root)?;
    let tx = db.transaction()?;
    let mut stale = Vec::new();
    let mut malformed_keys = false;
    {
        let mut stmt = tx.prepare("SELECT k, v FROM embeddings")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let Ok(key) = row.get::<_, Key>(0) else {
                malformed_keys = true;
                continue;
            };
            if windows.contains_key(&key)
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
                    windows.remove(&key).unwrap().attach(&mut vectors, values);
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
    {
        let mut delete = tx.prepare("DELETE FROM embeddings WHERE k=?1")?;
        for key in stale {
            delete.execute([key])?;
        }
    }
    tx.commit()?;
    let remaining = windows.len();
    // Cover the beginning of every outline before splitting attention across
    // long files. Stable ties make forward progress across repeated requests.
    let mut missing: Vec<_> = windows.into_iter().collect();
    missing.sort_by_key(|(_, window)| window.slots.iter().map(|s| s.1).min());
    missing.truncate(BATCH);
    let mut bytes = 0;
    missing.retain(|(_, window)| {
        bytes += window.text.len();
        bytes <= BATCH_BYTES
    });
    Ok(Batch {
        vectors,
        missing,
        total,
        remaining,
    })
}

fn save(root: &Path, mut batch: Batch, values: Vec<Vec<f32>>) -> rusqlite::Result<Embeddings> {
    let mut rows = values.into_iter();
    let question = rows.next().unwrap();
    let remaining = batch.remaining - batch.missing.len();
    if !batch.missing.is_empty() {
        let mut db = database(root)?;
        let tx = db.transaction()?;
        {
            let mut insert = tx.prepare("INSERT OR REPLACE INTO embeddings VALUES (?1, ?2)")?;
            for ((key, window), vector) in batch.missing.into_iter().zip(rows) {
                let bytes: Vec<u8> = vector.iter().flat_map(|x| x.to_le_bytes()).collect();
                insert.execute(params![key, bytes])?;
                window.attach(&mut batch.vectors, vector);
            }
        }
        tx.commit()?;
    }
    Ok(Embeddings {
        vectors: batch.vectors,
        question,
        remaining,
    })
}

#[derive(Deserialize)]
struct Response {
    model: String,
    data: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    index: usize,
    embedding: Vec<f32>,
}

impl Response {
    fn ordered(mut self, len: usize) -> Option<Vec<Vec<f32>>> {
        if self.model != MODEL || self.data.len() != len {
            return None;
        }
        self.data.sort_unstable_by_key(|item| item.index);
        if self
            .data
            .iter()
            .enumerate()
            .any(|(i, item)| item.index != i || !valid(&item.embedding))
        {
            return None;
        }
        Some(self.data.into_iter().map(|item| item.embedding).collect())
    }
}

async fn encode(base: &str, api_key: &str, input: &[&str]) -> Option<Vec<Vec<f32>>> {
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
        .ok()?
        .post(format!("{base}/embeddings"))
        .bearer_auth(api_key.trim())
        .json(&serde_json::json!({
            "model": MODEL, "dimensions": DIM, "encoding_format": "float", "input": input
        }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<Response>().await.ok()?.ordered(input.len())
}

/// Regular chats only. Any unavailable dependency falls back to live FTS and
/// links. Do not retry billable requests or expose server error bodies.
pub(super) async fn embed(
    reader: WorkspaceSearch,
    root: PathBuf,
    api_key: &str,
    question: &str,
    cancelled: watch::Receiver<bool>,
    progress: impl Fn(usize, usize),
) -> Option<Embeddings> {
    request(
        ai::OPENAI_API_BASE,
        reader,
        root,
        api_key,
        question,
        cancelled,
        progress,
    )
    .await
}

async fn request(
    base: &str,
    reader: WorkspaceSearch,
    root: PathBuf,
    api_key: &str,
    question: &str,
    mut cancelled: watch::Receiver<bool>,
    progress: impl Fn(usize, usize),
) -> Option<Embeddings> {
    if *cancelled.borrow() || question.trim().is_empty() {
        return None;
    }
    let key = credential(api_key)?;
    let generation = consent(&root, &key)?;
    let path = root.clone();
    let prepare_key = key.clone();
    let batch = tauri::async_runtime::spawn_blocking(move || {
        let blocks = reader.embedding_blocks();
        let _guard = CACHE_LOCK.lock().unwrap();
        if consent(&path, &prepare_key)? != generation {
            return None;
        }
        prepare(&path, blocks).ok()
    })
    .await
    .ok()??;
    let total = batch.total;
    if total == 0 {
        return Some(Embeddings {
            vectors: batch.vectors,
            question: Vec::new(),
            remaining: 0,
        });
    }
    progress(total - batch.remaining, total);
    let query: String = question.trim().chars().take(QUESTION_CHARS).collect();
    let input: Vec<_> = std::iter::once(query.as_str())
        .chain(batch.missing.iter().map(|(_, chunk)| chunk.text.as_str()))
        .collect();
    if *cancelled.borrow() || consent(&root, &key)? != generation {
        return None;
    }
    let values = tokio::select! {
        biased;
        _ = cancelled.changed() => return None,
        result = encode(base, api_key, &input) => result?,
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _guard = CACHE_LOCK.lock().unwrap();
        if *cancelled.borrow() || consent(&root, &key)? != generation {
            return None;
        }
        save(&root, batch, values).ok()
    })
    .await
    .ok()??;
    progress(total - result.remaining, total);
    Some(result)
}

#[cfg(test)]
mod tests;
