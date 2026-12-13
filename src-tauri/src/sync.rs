use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::hash::Hasher;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager};
use uniseq_backend::PageId;

use serde::{Deserialize, Serialize};

const UNISEQ_DIR: &str = "uniseq";
pub const SYNC_CONFIG_FILE_NAME: &str = "sync-config.json";
pub const SYNC_AUTH_FILE_NAME: &str = "sync-auth.json";
const SYNC_STATE_FILE_NAME: &str = "sync-state.json";
const INITIAL_PULL_FILE_NAME: &str = "initial-pull.jsonl";
const PAGE_TRANSACTION_DIR_NAME: &str = ".uniseq-page-transaction";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncProviderKind {
    Uniseq,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncConfig {
    pub enabled: bool,
    pub provider: SyncProviderKind,
    pub sync_root_url: String,
    #[serde(default)]
    pub remote_workspace_id: String,
    #[serde(default)]
    pub remote_workspace_name: String,
    #[serde(default)]
    pub auth: SyncAuthConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncAuthConfig {
    #[serde(default)]
    pub kind: SyncAuthKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SyncAuthSecrets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supabase_publishable_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncAuthKind {
    #[default]
    None,
    Bearer,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncServiceDiscovery {
    pub version: u32,
    pub auth: SyncServiceAuth,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncServiceAuth {
    None,
    Bearer {
        #[serde(default)]
        login_url: Option<String>,
        #[serde(default)]
        token_url: Option<String>,
        #[serde(default)]
        instructions: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncState {
    #[serde(default)]
    pub files: BTreeMap<String, SyncFileState>,
    #[serde(default)]
    pub conflicts: BTreeMap<String, SyncConflictState>,
    pub last_synced_at: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncFileState {
    pub remote_version: Option<String>,
    pub local_hash: String,
    pub size: u64,
    pub last_synced_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncConflictState {
    pub path: String,
    pub local_hash: Option<String>,
    pub remote_version: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteFileMeta {
    pub path: String,
    pub remote_version: String,
    pub size: u64,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteWorkspace {
    pub id: String,
    pub name: String,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFileBlob {
    pub meta: RemoteFileMeta,
    pub content: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushFileRequest {
    pub path: String,
    pub content: Vec<u8>,
    pub base_remote_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteFileRequest {
    pub path: String,
    pub base_remote_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushResult {
    Accepted {
        remote_version: String,
        updated_at: Option<String>,
    },
    Conflict {
        current: RemoteFileMeta,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatusKind {
    Off,
    Ready,
    Syncing,
    Synced,
    Conflict,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SyncStatus {
    pub kind: SyncStatusKind,
    pub enabled: bool,
    pub background_loop_running: bool,
    pub provider: Option<SyncProviderKind>,
    pub sync_root_url: Option<String>,
    pub remote_workspace_id: Option<String>,
    pub remote_workspace_name: Option<String>,
    pub remote_workspace_url: Option<String>,
    pub auth: Option<SyncStatusAuth>,
    pub last_synced_at: Option<u64>,
    pub last_error: Option<String>,
    pub conflicts: Vec<SyncConflictState>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SyncStatusAuth {
    pub kind: SyncAuthKind,
    pub has_bearer_token: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SyncRunSummary {
    #[serde(skip)]
    pub(crate) deferred: bool,
    pub pushed: usize,
    pub pulled: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub conflicts: Vec<SyncConflictState>,
    pub status: SyncStatus,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncProgressOperation {
    InitialPull,
    Sync,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncProgressPhase {
    Waiting,
    Listing,
    ScanningLocal,
    Comparing,
    Pulling,
    Pushing,
    DeletingLocal,
    DeletingRemote,
    Finalizing,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SyncProgress {
    pub show_count: bool,
    pub operation: SyncProgressOperation,
    pub phase: SyncProgressPhase,
    pub current: usize,
    pub total: usize,
    pub path: Option<String>,
    pub detail: Option<String>,
}

pub(crate) fn emit_sync_progress(app: &AppHandle) -> impl FnMut(SyncProgress) + '_ {
    let mut last_sent: Option<Instant> = None;
    let mut count_shown = false;
    move |progress| {
        // Per-file callbacks can arrive in bursts, including when there is nothing to transfer.
        let starts_count = progress.show_count && !count_shown;
        let sampled = last_sent.is_none_or(|last| last.elapsed() >= Duration::from_millis(120));
        if !sampled && !starts_count && progress.phase != SyncProgressPhase::Finalizing {
            return;
        }
        last_sent = Some(Instant::now());
        count_shown |= progress.show_count;
        let _ = app.emit(super::SYNC_PROGRESS_EVENT, &progress);
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SyncConflictDetail {
    pub expected: SyncConflictState,
    pub local_invalid: bool,
    pub remote_invalid: bool,
    pub local_deleted: bool,
    pub path: String,
    pub local_content: String,
    pub remote_content: String,
    pub remote_version: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictResolution {
    KeepBothChats,
    UseLocal,
    UseRemote,
}

#[derive(Debug, Clone)]
pub struct SyncError {
    message: String,
    pub auth_expired: bool,
    pub remote_missing: bool,
    file_missing: bool,
    pull_retry: Option<PullRetry>,
}

#[derive(Debug, Clone, Copy)]
struct PullRetry {
    rate_limited: bool,
    after: Option<Duration>,
}

type SyncResult<T> = Result<T, SyncError>;

pub trait SyncProvider: Sync {
    fn list(&self) -> SyncResult<Vec<RemoteFileMeta>>;
    fn pull(&self, path: &str) -> SyncResult<RemoteFileBlob>;
    fn push(&self, request: PushFileRequest) -> SyncResult<PushResult>;
    fn delete(&self, request: DeleteFileRequest) -> SyncResult<PushResult>;
}

pub struct HttpSyncProvider {
    sync_root_url: String,
    remote_workspace_id: Option<String>,
    bearer_token: Option<String>,
    client: reqwest::blocking::Client,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum PushResponse {
    Accepted {
        remote_version: String,
        updated_at: Option<String>,
    },
    Conflict {
        current: RemoteFileMeta,
    },
}

#[derive(Debug, Deserialize)]
struct PullMetaResponse {
    path: String,
    remote_version: String,
    size: Option<u64>,
    updated_at: Option<String>,
    content: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
struct CreateWorkspaceBody<'a> {
    name: &'a str,
}

#[derive(Debug, Serialize)]
struct BaseVersionBody<'a> {
    base_remote_version: Option<&'a str>,
}

impl SyncConfig {
    pub fn new_with_auth(
        provider: SyncProviderKind,
        sync_root_url: String,
        remote_workspace_id: String,
        remote_workspace_name: String,
        auth: SyncAuthConfig,
    ) -> Self {
        Self {
            enabled: true,
            provider,
            sync_root_url: sync_root_url.trim().trim_end_matches('/').to_owned(),
            remote_workspace_id,
            remote_workspace_name,
            auth,
        }
    }
}

impl Default for SyncAuthConfig {
    fn default() -> Self {
        Self {
            kind: SyncAuthKind::None,
        }
    }
}

impl Default for SyncServiceDiscovery {
    fn default() -> Self {
        Self {
            version: 1,
            auth: SyncServiceAuth::None,
        }
    }
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            files: BTreeMap::new(),
            conflicts: BTreeMap::new(),
            last_synced_at: None,
            last_error: None,
        }
    }
}

impl SyncError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            auth_expired: false,
            remote_missing: false,
            file_missing: false,
            pull_retry: None,
        }
    }

    pub fn new_auth_expired(message: impl Into<String>) -> Self {
        Self {
            auth_expired: true,
            ..Self::new(message)
        }
    }

    pub fn new_remote_missing(message: impl Into<String>) -> Self {
        Self {
            remote_missing: true,
            ..Self::new(message)
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl From<std::io::Error> for SyncError {
    fn from(value: std::io::Error) -> Self {
        Self::new(value.to_string())
    }
}

impl From<serde_json::Error> for SyncError {
    fn from(value: serde_json::Error) -> Self {
        Self::new(value.to_string())
    }
}

impl From<reqwest::Error> for SyncError {
    fn from(value: reqwest::Error) -> Self {
        let mut error = Self::new(value.to_string());
        if value.is_timeout() {
            error.pull_retry = Some(PullRetry {
                rate_limited: false,
                after: None,
            });
        }
        error
    }
}

impl HttpSyncProvider {
    pub fn new_account(sync_root_url: impl Into<String>) -> SyncResult<Self> {
        Self::new(
            sync_root_url,
            None,
            None,
            std::time::Duration::from_secs(30),
        )
    }

    pub fn new_account_with_auth(
        sync_root_url: impl Into<String>,
        bearer_token: Option<String>,
    ) -> SyncResult<Self> {
        Self::new(
            sync_root_url,
            None,
            bearer_token,
            std::time::Duration::from_secs(30),
        )
    }

    pub fn new_workspace_with_auth(
        sync_root_url: impl Into<String>,
        remote_workspace_id: impl Into<String>,
        bearer_token: Option<String>,
    ) -> SyncResult<Self> {
        Self::new_workspace_with_auth_timeout(
            sync_root_url,
            remote_workspace_id,
            bearer_token,
            std::time::Duration::from_secs(30),
        )
    }

    pub fn new_workspace_with_auth_timeout(
        sync_root_url: impl Into<String>,
        remote_workspace_id: impl Into<String>,
        bearer_token: Option<String>,
        timeout: Duration,
    ) -> SyncResult<Self> {
        let remote_workspace_id = remote_workspace_id.into();
        if remote_workspace_id.trim().is_empty() {
            return Err(SyncError::new("remote workspace is required"));
        }
        Self::new(
            sync_root_url,
            Some(remote_workspace_id),
            bearer_token,
            timeout,
        )
    }

    fn new(
        sync_root_url: impl Into<String>,
        remote_workspace_id: Option<String>,
        bearer_token: Option<String>,
        timeout: Duration,
    ) -> SyncResult<Self> {
        let sync_root_url = sync_root_url.into().trim().trim_end_matches('/').to_owned();
        if sync_root_url.is_empty() {
            return Err(SyncError::new("sync root URL cannot be empty"));
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()?;
        Ok(Self {
            sync_root_url,
            remote_workspace_id: remote_workspace_id
                .map(|id| id.trim().trim_matches('/').to_owned())
                .filter(|id| !id.is_empty()),
            bearer_token: normalize_bearer_token(bearer_token),
            client,
        })
    }

    pub fn discover(sync_root_url: impl Into<String>) -> SyncResult<SyncServiceDiscovery> {
        let provider = Self::new_account(sync_root_url)?;
        let response = provider.client.get(provider.discovery_url()).send()?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(SyncServiceDiscovery::default());
        }
        if !response.status().is_success() {
            return Err(SyncError::new(format!(
                "sync service discovery failed with status {}",
                response.status()
            )));
        }
        let body = response.text()?;
        let trimmed = body.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(SyncServiceDiscovery::default());
        }
        Ok(serde_json::from_str(trimmed)?)
    }

    pub fn list_workspaces(&self) -> SyncResult<Vec<RemoteWorkspace>> {
        let response = self
            .with_auth(self.client.get(self.workspaces_url()))
            .send()?;
        if !response.status().is_success() {
            return Err(SyncError::new(format!(
                "remote workspace list failed with status {}",
                response.status()
            )));
        }
        Ok(response.json()?)
    }

    pub fn create_workspace(&self, name: &str) -> SyncResult<RemoteWorkspace> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(SyncError::new("workspace name cannot be empty"));
        }
        let response = self
            .with_auth(self.client.post(self.workspaces_url()))
            .json(&CreateWorkspaceBody { name: trimmed })
            .send()?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SyncError::new_auth_expired("sync token expired"));
        }
        if response.status() == reqwest::StatusCode::CONFLICT {
            return Err(SyncError::new("remote workspace already exists"));
        }
        if !response.status().is_success() {
            return Err(SyncError::new(format!(
                "remote workspace create failed with status {}",
                response.status()
            )));
        }
        Ok(response.json()?)
    }

    pub fn delete_workspace(&self, workspace_id: &str) -> SyncResult<()> {
        let trimmed = workspace_id.trim();
        if trimmed.is_empty() {
            return Err(SyncError::new("remote workspace is required"));
        }
        let response = self
            .with_auth(
                self.client
                    .delete(Self::workspace_url_for(&self.sync_root_url, trimmed)),
            )
            .send()?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SyncError::new_auth_expired("sync token expired"));
        }
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(SyncError::new("remote workspace not found"));
        }
        if !response.status().is_success() {
            return Err(SyncError::new(format!(
                "remote workspace delete failed with status {}",
                response.status()
            )));
        }
        Ok(())
    }

    pub fn delete_account(&self) -> SyncResult<()> {
        let response = self
            .with_auth(self.client.delete(self.account_url()))
            .send()?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SyncError::new_auth_expired("sync token expired"));
        }
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(SyncError::new("remote account not found"));
        }
        if !response.status().is_success() {
            return Err(SyncError::new(format!(
                "remote account delete failed with status {}",
                response.status()
            )));
        }
        Ok(())
    }

    pub fn workspace_url_for(sync_root_url: &str, remote_workspace_id: &str) -> String {
        format!(
            "{}/workspaces/{}",
            sync_root_url.trim().trim_end_matches('/'),
            encode_path(remote_workspace_id.trim().trim_matches('/'))
        )
    }

    fn workspaces_url(&self) -> String {
        format!("{}/workspaces", self.sync_root_url)
    }

    fn account_url(&self) -> String {
        self.sync_root_url.clone()
    }

    fn discovery_url(&self) -> String {
        format!("{}/.well-known/uniseq-sync", self.sync_root_url)
    }

    fn workspace_url(&self) -> SyncResult<String> {
        let workspace_id = self
            .remote_workspace_id
            .as_deref()
            .ok_or_else(|| SyncError::new("remote workspace is required"))?;
        Ok(Self::workspace_url_for(&self.sync_root_url, workspace_id))
    }

    fn files_url(&self) -> SyncResult<String> {
        Ok(format!("{}/files", self.workspace_url()?))
    }

    fn file_url(&self, path: &str) -> SyncResult<String> {
        Ok(format!(
            "{}/files/{}",
            self.workspace_url()?,
            encode_path(path)
        ))
    }

    fn with_auth(
        &self,
        builder: reqwest::blocking::RequestBuilder,
    ) -> reqwest::blocking::RequestBuilder {
        match self.bearer_token.as_deref() {
            Some(token) => builder.bearer_auth(token),
            None => builder,
        }
    }
}

impl SyncProvider for HttpSyncProvider {
    fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
        let response = self.with_auth(self.client.get(self.files_url()?)).send()?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SyncError::new_auth_expired("sync token expired"));
        }
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(SyncError::new_remote_missing("remote workspace not found"));
        }
        if !response.status().is_success() {
            return Err(SyncError::new(format!(
                "remote list failed with status {}",
                response.status()
            )));
        }
        Ok(response.json()?)
    }

    fn pull(&self, path: &str) -> SyncResult<RemoteFileBlob> {
        let response = self
            .with_auth(self.client.get(self.file_url(path)?))
            .send()?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SyncError::new_auth_expired("sync token expired"));
        }
        if !response.status().is_success() {
            let status = response.status();
            let request_id = [
                "x-request-id",
                "sb-request-id",
                "x-amzn-requestid",
                "cf-ray",
            ]
            .into_iter()
            .find_map(|name| header_string(response.headers(), name));
            let mut message = format!("remote pull failed for '{path}' with status {status}");
            if let Some(id) = request_id {
                message.push_str(&format!(" (request ID {id})"));
            }
            let mut error = SyncError::new(message);
            if matches!(
                status,
                reqwest::StatusCode::TOO_MANY_REQUESTS
                    | reqwest::StatusCode::INTERNAL_SERVER_ERROR
                    | reqwest::StatusCode::SERVICE_UNAVAILABLE
            ) {
                error.pull_retry = Some(PullRetry {
                    rate_limited: status == reqwest::StatusCode::TOO_MANY_REQUESTS,
                    after: retry_after_delay(response.headers(), SystemTime::now()),
                });
            }
            return Err(error);
        }

        let headers = response.headers().clone();
        let content_type = headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");

        if content_type.contains("application/json") {
            let payload: PullMetaResponse = response.json()?;
            let content = payload.content.unwrap_or_default();
            let size = payload.size.unwrap_or(content.len() as u64);
            return Ok(RemoteFileBlob {
                meta: RemoteFileMeta {
                    path: payload.path,
                    remote_version: payload.remote_version,
                    size,
                    updated_at: payload.updated_at,
                },
                content,
            });
        }

        let remote_version = header_string(&headers, "x-uniseq-remote-version")
            .or_else(|| header_string(&headers, "etag"))
            .ok_or_else(|| SyncError::new("remote pull response missing remote version"))?;
        let updated_at = header_string(&headers, "x-uniseq-updated-at");
        let content = response.bytes()?.to_vec();
        Ok(RemoteFileBlob {
            meta: RemoteFileMeta {
                path: path.to_owned(),
                remote_version,
                size: content.len() as u64,
                updated_at,
            },
            content,
        })
    }

    fn push(&self, request: PushFileRequest) -> SyncResult<PushResult> {
        let mut builder = self.with_auth(self.client.put(self.file_url(&request.path)?));
        if let Some(base) = request.base_remote_version.as_deref() {
            builder = builder.header("x-uniseq-base-remote-version", base);
        }
        let response = builder.body(request.content).send()?;
        file_write_response(response, "push", &request.path)
    }

    fn delete(&self, request: DeleteFileRequest) -> SyncResult<PushResult> {
        let mut builder = self.with_auth(self.client.delete(self.file_url(&request.path)?));
        if let Some(base) = request.base_remote_version.as_deref() {
            builder = builder.header("x-uniseq-base-remote-version", base);
        }
        let response = builder
            .json(&BaseVersionBody {
                base_remote_version: request.base_remote_version.as_deref(),
            })
            .send()?;
        file_write_response(response, "delete", &request.path)
    }
}

fn retry_after_delay(headers: &reqwest::header::HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        date.signed_duration_since(chrono::DateTime::<chrono::Utc>::from(now))
            .to_std()
            .unwrap_or_default(),
    )
}

#[derive(Serialize)]
struct RefreshBody<'a> {
    refresh_token: &'a str,
}

#[derive(Deserialize)]
struct SupabaseTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
}

pub fn refresh_supabase_auth(
    sync_root_url: &str,
    secrets: &SyncAuthSecrets,
) -> SyncResult<SyncAuthSecrets> {
    let refresh_token = secrets
        .refresh_token
        .as_deref()
        .ok_or_else(|| SyncError::new("session expired — please sign in again"))?;
    let publishable_key = secrets
        .supabase_publishable_key
        .as_deref()
        .ok_or_else(|| SyncError::new("session expired — please sign in again"))?;
    let supabase_url = supabase_url_from_sync_root(sync_root_url)
        .ok_or_else(|| SyncError::new("cannot determine Supabase URL from sync root"))?;

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let response = client
        .post(format!(
            "{}/auth/v1/token?grant_type=refresh_token",
            supabase_url
        ))
        .header("apikey", publishable_key)
        .header("Content-Type", "application/json")
        .json(&RefreshBody { refresh_token })
        .send()?;
    if !response.status().is_success() {
        return Err(SyncError::new(format!(
            "token refresh failed with status {} — please sign in again",
            response.status()
        )));
    }
    let data: SupabaseTokenResponse = response.json()?;
    let new_access = data
        .access_token
        .ok_or_else(|| SyncError::new("token refresh response missing access_token"))?;
    Ok(SyncAuthSecrets {
        bearer_token: Some(new_access),
        refresh_token: data.refresh_token.or_else(|| secrets.refresh_token.clone()),
        supabase_publishable_key: secrets.supabase_publishable_key.clone(),
    })
}

fn supabase_url_from_sync_root(sync_root_url: &str) -> Option<String> {
    let trimmed = sync_root_url.trim();
    let after_scheme = trimmed.find("://").map(|i| i + 3)?;
    let host_end = trimmed[after_scheme..]
        .find('/')
        .map(|i| after_scheme + i)
        .unwrap_or(trimmed.len());
    Some(trimmed[..host_end].to_owned())
}

pub fn read_sync_config(root: &Path) -> SyncResult<Option<SyncConfig>> {
    let path = sync_config_path(root);
    match fs::read_to_string(&path) {
        Ok(contents) => Ok(Some(parse_sync_metadata(&path, &contents)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn write_sync_config(root: &Path, config: &SyncConfig) -> SyncResult<()> {
    write_json(&sync_config_path(root), config)
}

pub fn read_sync_auth_secrets(root: &Path) -> SyncResult<SyncAuthSecrets> {
    let path = sync_auth_path(root);
    match fs::read_to_string(&path) {
        Ok(contents) => parse_sync_metadata(&path, &contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(SyncAuthSecrets::default())
        }
        Err(error) => Err(error.into()),
    }
}

pub fn write_sync_auth_secrets(root: &Path, secrets: &SyncAuthSecrets) -> SyncResult<()> {
    write_json(&sync_auth_path(root), secrets)
}

pub fn read_sync_state(root: &Path) -> SyncResult<SyncState> {
    let path = sync_state_path(root);
    match fs::read_to_string(&path) {
        Ok(contents) => parse_sync_metadata(&path, &contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SyncState::default()),
        Err(error) => Err(error.into()),
    }
}

pub fn write_sync_state(root: &Path, state: &SyncState) -> SyncResult<()> {
    write_json(&sync_state_path(root), state)
}

pub fn sync_status(root: &Path) -> SyncResult<SyncStatus> {
    let config = read_sync_config(root)?;
    let state = read_sync_state(root)?;
    let secrets = read_sync_auth_secrets(root)?;
    Ok(status_from_config_and_state(
        config.as_ref(),
        &state,
        &secrets,
        false,
    ))
}

pub fn clear_sync_metadata(root: &Path) -> SyncResult<()> {
    remove_sync_file_if_exists(&sync_config_path(root))?;
    remove_sync_file_if_exists(&sync_auth_path(root))?;
    remove_sync_file_if_exists(&sync_state_path(root))?;
    clear_initial_pull(root)?;
    Ok(())
}

fn initial_pull_path(root: &Path) -> PathBuf {
    root.join(UNISEQ_DIR).join(INITIAL_PULL_FILE_NAME)
}

pub fn initial_pull_pending(root: &Path) -> bool {
    initial_pull_path(root).is_file()
}

pub fn clear_initial_pull(root: &Path) -> SyncResult<()> {
    remove_sync_file_if_exists(&initial_pull_path(root))
}

pub(crate) fn reset_initial_pull(root: &Path) -> SyncResult<()> {
    write_file_atomically(&initial_pull_path(root), b"")
}

pub(crate) fn begin_initial_pull(root: &Path) -> SyncResult<()> {
    initial_pull_log(root)?;
    Ok(())
}

fn initial_pull_log(root: &Path) -> SyncResult<fs::File> {
    let path = initial_pull_path(root);
    fs::create_dir_all(root.join(UNISEQ_DIR))?;
    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

fn open_initial_pull_log(root: &Path) -> SyncResult<(fs::File, BTreeMap<String, SyncFileState>)> {
    let mut log = initial_pull_log(root)?;
    let mut bytes = Vec::new();
    log.read_to_end(&mut bytes)?;
    // An interrupted append can leave an incomplete final record.
    let complete_len = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |i| i + 1);
    if complete_len != bytes.len() {
        log.set_len(complete_len as u64)?;
        log.seek(SeekFrom::End(0))?;
    }
    let mut files = BTreeMap::new();
    for line in bytes[..complete_len].split_inclusive(|byte| *byte == b'\n') {
        let (path, file) = serde_json::from_slice::<(String, SyncFileState)>(line)?;
        files.insert(path, file);
    }
    Ok((log, files))
}

pub fn initial_pull_with_progress<F>(
    root: &Path,
    provider: &dyn SyncProvider,
    mut progress: F,
) -> SyncResult<SyncRunSummary>
where
    F: FnMut(SyncProgress),
{
    let (mut log, mut completed) = open_initial_pull_log(root)?;
    progress(SyncProgress {
        show_count: true,
        operation: SyncProgressOperation::InitialPull,
        phase: SyncProgressPhase::Listing,
        current: 0,
        total: 0,
        path: None,
        detail: Some("Listing remote files".to_owned()),
    });
    let remote_files = provider.list()?;
    let mut paths = Vec::new();
    let mut state = SyncState::default();
    let now = now_unix_secs();
    for meta in remote_files {
        let relative = path_from_remote(&meta.path)?;
        if local_ai_cache(&relative) {
            continue;
        }
        if should_skip_path(&relative) {
            return Err(SyncError::new(format!(
                "cannot download reserved path '{}'",
                meta.path
            )));
        }
        if let Some(file) = completed.remove(&meta.path)
            && file.remote_version.as_deref() == Some(meta.remote_version.as_str())
            && read_local_file(root, &relative)?
                .is_some_and(|bytes| hash_bytes(&bytes) == file.local_hash)
        {
            state.files.insert(meta.path, file);
        } else {
            paths.push(meta.path);
        }
    }
    let resumed = state.files.len();
    let total = resumed + paths.len();
    progress(SyncProgress {
        show_count: true,
        operation: SyncProgressOperation::InitialPull,
        phase: SyncProgressPhase::Pulling,
        current: resumed,
        total,
        path: None,
        detail: Some(format!("Downloaded {resumed} of {total} files")),
    });
    let active_requests = AtomicUsize::new(0);
    let peak_active_requests = AtomicUsize::new(0);
    let started_at = Instant::now();
    let workers = INITIAL_PULL_CONCURRENCY.min(paths.len());
    eprintln!("[uniseq initial pull] starting total={total} resumed={resumed} workers={workers}");
    let download_result = std::thread::scope(|threads| -> SyncResult<()> {
        let (work_tx, work_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let mut limit = INITIAL_PULL_CONCURRENCY;
        let active_requests = &active_requests;
        let peak_active_requests = &peak_active_requests;
        start_remote_workers(
            threads,
            workers,
            work_rx,
            result_tx,
            move |path, retries| {
                let active = active_requests.fetch_add(1, Ordering::Relaxed) + 1;
                peak_active_requests.fetch_max(active, Ordering::Relaxed);
                let result = provider.pull(path);
                active_requests.fetch_sub(1, Ordering::Relaxed);
                Ok((retries, result))
            },
        );

        let mut paths: VecDeque<_> = paths.into_iter().map(|path| (path, 0)).collect();
        let mut current = resumed;
        let mut in_flight = 0;
        let mut consecutive_errors = 0;
        let mut reduced_in_wave = false;
        let mut pause_until = None::<Instant>;
        let mut failure = None;
        loop {
            if failure.is_none()
                && in_flight == 0
                && let Some(until) = pause_until.take()
            {
                let delay = until.saturating_duration_since(Instant::now());
                eprintln!(
                    "[uniseq initial pull] resuming in {} ms with concurrency={limit}",
                    delay.as_millis()
                );
                std::thread::sleep(delay);
                consecutive_errors = 0;
                reduced_in_wave = false;
            }
            if failure.is_none() && pause_until.is_none() {
                while in_flight < limit {
                    let Some(job) = paths.pop_front() else { break };
                    work_tx.send(job).expect("sync workers receive requests");
                    in_flight += 1;
                }
            }
            if in_flight == 0 {
                return failure.map_or(Ok(()), Err);
            }
            let (path, outcome) = result_rx.recv().expect("sync worker reports every request");
            in_flight -= 1;
            let (retries, result) = outcome?;
            let blob = match result {
                Ok(blob) => {
                    consecutive_errors = 0;
                    blob
                }
                Err(error) => {
                    if let Some(retry) = error.pull_retry
                        && retries < MAX_INITIAL_PULL_RETRIES
                        && failure.is_none()
                    {
                        eprintln!(
                            "[uniseq initial pull] retrying file={path:?} attempt={} of {} reason={:?}",
                            retries + 2,
                            MAX_INITIAL_PULL_RETRIES + 1,
                            error.message()
                        );
                        paths.push_front((path, retries + 1));
                        consecutive_errors += 1;
                        let reduce = retry.rate_limited || consecutive_errors >= 2;
                        if reduce && !reduced_in_wave {
                            limit = (limit / 2).max(1);
                            reduced_in_wave = true;
                        }
                        if reduce || retry.after.is_some() {
                            // Let outstanding requests finish before starting at the lower limit.
                            // Multiple responses from that wave can extend the pause.
                            let delay =
                                retry.after.unwrap_or(Duration::from_millis(500 << retries));
                            if let Some(until) = Instant::now().checked_add(delay) {
                                pause_until = Some(pause_until.map_or(until, |old| old.max(until)));
                            } else {
                                failure = Some(error);
                            }
                        }
                    } else {
                        eprintln!(
                            "[uniseq initial pull] failed file={path:?} attempt={} reason={:?}",
                            retries + 1,
                            error.message()
                        );
                        failure.get_or_insert(error);
                    }
                    continue;
                }
            };
            if reject_incoming_chat(root, &path, &blob.content) {
                let local = read_local_file(root, &path_from_remote(&path)?)?;
                record_invalid_chat(
                    &mut state,
                    &path,
                    local.as_deref().map(hash_bytes),
                    blob.meta.remote_version,
                );
                current += 1;
                continue;
            }
            let local = LocalFileMeta::from_bytes(&blob.content);
            let file = synced_state(Some(blob.meta.remote_version), &local, now);
            write_file_atomically(&root.join(path_from_remote(&path)?), &blob.content)?;
            let mut record = serde_json::to_vec(&(&path, &file))?;
            record.push(b'\n');
            log.write_all(&record)?;
            log.sync_data()?;
            state.files.insert(path.clone(), file);
            current += 1;
            progress(SyncProgress {
                show_count: true,
                operation: SyncProgressOperation::InitialPull,
                phase: SyncProgressPhase::Pulling,
                current,
                total,
                path: Some(path.clone()),
                detail: Some(format!("Downloaded {current} of {total} files")),
            });
        }
    });
    let outcome = if download_result.is_ok() {
        "complete"
    } else {
        "failed"
    };
    eprintln!(
        "[uniseq initial pull] {outcome} saved={}/{total} peak_active_requests={} elapsed_ms={}",
        state.files.len(),
        peak_active_requests.load(Ordering::Relaxed),
        started_at.elapsed().as_millis()
    );
    download_result?;
    for entry in collect_local_file_entries(root)? {
        if !state.files.contains_key(&entry.remote_path)
            && !state.conflicts.contains_key(&entry.remote_path)
        {
            remove_workspace_file(root, &entry.remote_path)?;
        }
    }
    state.last_synced_at = Some(now);
    progress(SyncProgress {
        show_count: true,
        operation: SyncProgressOperation::InitialPull,
        phase: SyncProgressPhase::Finalizing,
        current: total,
        total,
        path: None,
        detail: Some("Finalizing remote workspace".to_owned()),
    });
    write_sync_state(root, &state)?;
    drop(log);
    clear_initial_pull(root)?;
    Ok(SyncRunSummary {
        deferred: false,
        pushed: 0,
        pulled: state.files.len(),
        deleted_local: 0,
        deleted_remote: 0,
        conflicts: state.conflicts.values().cloned().collect(),
        status: status_from_config_and_state(
            read_sync_config(root)?.as_ref(),
            &state,
            &read_sync_auth_secrets(root)?,
            false,
        ),
    })
}

#[cfg(test)]
fn sync_once_with_progress<F>(
    root: &Path,
    provider: &dyn SyncProvider,
    progress: F,
) -> SyncResult<SyncRunSummary>
where
    F: FnMut(SyncProgress),
{
    sync_workspace_files(root, provider, None, None, SyncScope::General, progress)
}

pub fn sync_open_workspace<F>(
    root: &Path,
    provider: &dyn SyncProvider,
    app: &AppHandle,
    cancelled: Option<&AtomicBool>,
    progress: F,
) -> SyncResult<SyncRunSummary>
where
    F: FnMut(SyncProgress),
{
    sync_workspace_files(
        root,
        provider,
        Some(app),
        cancelled,
        SyncScope::General,
        progress,
    )
}

#[derive(Clone, Copy)]
enum SyncScope<'a> {
    General,
    EditorSaves(&'a BTreeSet<PathBuf>),
}

const REMOTE_SYNC_CONCURRENCY: usize = 4;
const INITIAL_PULL_CONCURRENCY: usize = 16;
const MAX_INITIAL_PULL_RETRIES: u32 = 5;

fn start_remote_workers<'scope, Work: Send + 'scope, Output: Send + 'scope>(
    threads: &'scope std::thread::Scope<'scope, '_>,
    worker_count: usize,
    work_rx: mpsc::Receiver<(String, Work)>,
    result_tx: mpsc::Sender<(String, SyncResult<Output>)>,
    execute: impl Fn(&str, Work) -> SyncResult<Output> + Send + Sync + 'scope,
) {
    let work_rx = Arc::new(Mutex::new(work_rx));
    let execute = Arc::new(execute);
    for _ in 0..worker_count {
        let work_rx = Arc::clone(&work_rx);
        let result_tx = result_tx.clone();
        let execute = Arc::clone(&execute);
        threads.spawn(move || {
            loop {
                let work = work_rx.lock().unwrap().recv();
                let Ok((path, work)) = work else { break };
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&path, work)))
                        .unwrap_or_else(|_| {
                            Err(SyncError::new(format!("sync worker panicked for '{path}'")))
                        });
                if result_tx.send((path, outcome)).is_err() {
                    break;
                }
            }
        });
    }
}

enum RemoteFileWork {
    Push(PushFileRequest, LocalFileMeta),
    Pull(Option<LocalFileMeta>),
    CheckConflict,
    Delete(DeleteFileRequest),
}

enum FileSyncOutcome {
    Pushed(String, LocalFileMeta),
    ApplyRemote(Option<RemoteFileBlob>, Option<LocalFileMeta>),
    CompareConflict(RemoteFileBlob),
    DeletedRemote,
    Conflict(Option<String>, Option<String>),
}

impl RemoteFileWork {
    fn progress(&self) -> (SyncProgressPhase, &'static str) {
        match self {
            Self::Push(..) => (SyncProgressPhase::Pushing, "Uploading"),
            Self::Pull(_) => (SyncProgressPhase::Pulling, "Downloading"),
            Self::CheckConflict => (SyncProgressPhase::Pulling, "Checking conflict for"),
            Self::Delete(_) => (SyncProgressPhase::DeletingRemote, "Removing remote"),
        }
    }

    fn execute(
        self,
        provider: &dyn SyncProvider,
        path: &str,
        scoped: bool,
    ) -> SyncResult<FileSyncOutcome> {
        match self {
            Self::Push(request, local) => {
                let had_base = request.base_remote_version.is_some();
                match provider.push(request) {
                    Err(error) if scoped && had_base && error.file_missing => {
                        Ok(FileSyncOutcome::Conflict(Some(local.hash), None))
                    }
                    Err(error) => Err(error),
                    Ok(PushResult::Accepted { remote_version, .. }) => {
                        Ok(FileSyncOutcome::Pushed(remote_version, local))
                    }
                    Ok(PushResult::Conflict { .. }) => {
                        Ok(FileSyncOutcome::CompareConflict(provider.pull(path)?))
                    }
                }
            }
            Self::Pull(local) => Ok(FileSyncOutcome::ApplyRemote(
                Some(provider.pull(path)?),
                local,
            )),
            Self::CheckConflict => Ok(FileSyncOutcome::CompareConflict(provider.pull(path)?)),
            Self::Delete(request) => match provider.delete(request)? {
                PushResult::Accepted { .. } => Ok(FileSyncOutcome::DeletedRemote),
                PushResult::Conflict { current } => Ok(FileSyncOutcome::Conflict(
                    None,
                    Some(current.remote_version),
                )),
            },
        }
    }
}

struct FileSyncRun<'a> {
    root: &'a Path,
    app: Option<&'a AppHandle>,
    cancelled: Option<&'a AtomicBool>,
    state: &'a mut SyncState,
    now: u64,
    total: usize,
    completed: usize,
    pushed: usize,
    pulled: usize,
    deleted_local: usize,
    deleted_remote: usize,
    deferred: bool,
    show_count: bool,
}

impl FileSyncRun<'_> {
    fn report_started(
        &mut self,
        path: &str,
        (phase, verb): (SyncProgressPhase, &str),
        progress: &mut impl FnMut(SyncProgress),
    ) {
        self.show_count = true;
        progress(SyncProgress {
            show_count: true,
            operation: SyncProgressOperation::Sync,
            phase,
            current: self.completed,
            total: self.total,
            path: Some(path.to_owned()),
            detail: Some(format!("{verb} {path}")),
        });
    }

    fn apply(&mut self, path: &str, outcome: SyncResult<FileSyncOutcome>) -> SyncResult<bool> {
        match outcome? {
            FileSyncOutcome::Pushed(version, local) => {
                self.pushed += 1;
                self.state.conflicts.remove(path);
                self.state.files.insert(
                    path.to_owned(),
                    synced_state(Some(version), &local, self.now),
                );
            }
            FileSyncOutcome::ApplyRemote(blob, local) => {
                if let Some(incoming) = &blob
                    && reject_incoming_chat(self.root, path, &incoming.content)
                {
                    // Never replace a readable chat with a broken download.
                    record_invalid_chat(
                        self.state,
                        path,
                        local.map(|m| m.hash),
                        incoming.meta.remote_version.clone(),
                    );
                    return Ok(true);
                }
                if !apply_remote_file(
                    self.root,
                    path,
                    local.as_ref(),
                    blob.as_ref().map(|blob| blob.content.as_slice()),
                    self.app,
                    self.cancelled,
                )? {
                    self.deferred = true;
                    return Ok(false);
                }
                self.state.conflicts.remove(path);
                if let Some(blob) = blob {
                    self.pulled += 1;
                    let local = LocalFileMeta::from_bytes(&blob.content);
                    self.state.files.insert(
                        path.to_owned(),
                        synced_state(Some(blob.meta.remote_version), &local, self.now),
                    );
                } else {
                    self.deleted_local += 1;
                    self.state.files.remove(path);
                }
            }
            FileSyncOutcome::CompareConflict(remote) => {
                reconcile_file_conflict(self.root, self.state, path, self.now, self.app, remote)?;
            }
            FileSyncOutcome::DeletedRemote => {
                self.deleted_remote += 1;
                self.state.conflicts.remove(path);
                self.state.files.remove(path);
            }
            FileSyncOutcome::Conflict(local_hash, remote_version) => {
                insert_conflict(self.state, path, local_hash, remote_version);
            }
        }
        Ok(true)
    }

    fn finish_remote_work(
        &mut self,
        path: String,
        outcome: SyncResult<FileSyncOutcome>,
        progress: &mut impl FnMut(SyncProgress),
    ) -> SyncResult<()> {
        if self.apply(&path, outcome)? {
            self.report_processed(path, true, progress);
        }
        Ok(())
    }

    fn report_processed(
        &mut self,
        path: String,
        count: bool,
        progress: &mut impl FnMut(SyncProgress),
    ) {
        self.completed += usize::from(count);
        progress(SyncProgress {
            show_count: self.show_count,
            operation: SyncProgressOperation::Sync,
            phase: SyncProgressPhase::Comparing,
            current: self.completed,
            total: self.total,
            path: Some(path),
            detail: Some(format!(
                "Processed {} of {} files",
                self.completed, self.total
            )),
        });
    }
}

fn sync_workspace_files<F>(
    root: &Path,
    provider: &dyn SyncProvider,
    app: Option<&AppHandle>,
    cancelled: Option<&AtomicBool>,
    scope: SyncScope<'_>,
    mut progress: F,
) -> SyncResult<SyncRunSummary>
where
    F: FnMut(SyncProgress),
{
    let config = read_sync_config(root)?;
    if !config.as_ref().is_some_and(|config| config.enabled) {
        let state = read_sync_state(root)?;
        return Ok(SyncRunSummary {
            deferred: false,
            pushed: 0,
            pulled: 0,
            deleted_local: 0,
            deleted_remote: 0,
            conflicts: state.conflicts.values().cloned().collect(),
            status: status_from_config_and_state(
                config.as_ref(),
                &state,
                &read_sync_auth_secrets(root)?,
                false,
            ),
        });
    }

    let mut state = read_sync_state(root)?;
    let scoped = matches!(scope, SyncScope::EditorSaves(_));
    let (remote_by_path, all_paths) = if let SyncScope::EditorSaves(paths) = scope {
        let paths = paths
            .iter()
            .filter(|path| !should_skip_path(path))
            .map(|path| remote_path_from_relative(path))
            .collect::<SyncResult<BTreeSet<_>>>()?;
        (None, paths)
    } else {
        progress(SyncProgress {
            show_count: false,
            operation: SyncProgressOperation::Sync,
            phase: SyncProgressPhase::Listing,
            current: 0,
            total: 0,
            path: None,
            detail: Some("Listing remote files".to_owned()),
        });
        let remote_files = match provider.list() {
            Ok(files) => files,
            Err(error) => {
                state.last_error = Some(error.message().to_owned());
                write_sync_state(root, &state)?;
                return Err(error);
            }
        };
        let remote_by_path = remote_files
            .into_iter()
            .map(|file| (file.path, file.remote_version))
            .collect::<BTreeMap<_, _>>();
        progress(SyncProgress {
            show_count: false,
            operation: SyncProgressOperation::Sync,
            phase: SyncProgressPhase::ScanningLocal,
            current: 0,
            total: 0,
            path: None,
            detail: Some("Listing local files".to_owned()),
        });
        let all_paths = collect_local_file_entries(root)?
            .into_iter()
            .map(|entry| entry.remote_path)
            .chain(remote_by_path.keys().cloned())
            .chain(state.files.keys().cloned())
            // A rejected first download can have a conflict but no saved file.
            .chain(state.conflicts.keys().cloned())
            .filter(|path| !local_ai_cache(Path::new(path)))
            .collect();
        (Some(remote_by_path), all_paths)
    };
    let total = all_paths.len();
    progress(SyncProgress {
        show_count: false,
        operation: SyncProgressOperation::Sync,
        phase: SyncProgressPhase::Comparing,
        current: 0,
        total,
        path: None,
        detail: Some(format!("Checking {total} workspace files")),
    });

    let now = now_unix_secs();
    let saved_state = state.clone();
    let mut run = FileSyncRun {
        root,
        app,
        cancelled,
        state: &mut state,
        now,
        total,
        completed: 0,
        pushed: 0,
        pulled: 0,
        deleted_local: 0,
        deleted_remote: 0,
        deferred: false,
        show_count: false,
    };

    let file_result = std::thread::scope(|threads| {
        let (work_tx, work_rx) = mpsc::channel::<(String, RemoteFileWork)>();
        let mut work_rx = Some(work_rx);
        let (result_tx, result_rx) = mpsc::channel();
        // Count submitted work until its result is applied so both queues and
        // their file contents stay bounded by the concurrency limit.
        let mut in_flight = 0;

        let mut result = (|| -> SyncResult<()> {
            for path in all_paths {
                while in_flight != 0 {
                    let next = if in_flight == REMOTE_SYNC_CONCURRENCY {
                        Some(result_rx.recv().expect("sync worker reports every request"))
                    } else {
                        result_rx.try_recv().ok()
                    };
                    let Some((path, outcome)) = next else { break };
                    in_flight -= 1;
                    run.finish_remote_work(path, outcome, &mut progress)?;
                }

                if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                    break;
                }
                let relative = path_from_remote(&path)?;
                let local_bytes = if let Some(app) = app {
                    // Copy the saved file while app writes are serialized. Network I/O
                    // uses that copy and can overlap with the next editor save.
                    let state = app.state::<super::AppState>();
                    let controller = state.controller.lock().unwrap();
                    if !controller
                        .session()
                        .is_ok_and(|session| session.workspace_root() == root)
                    {
                        break;
                    }
                    if !scoped && editor_is_active(&state, root, &relative) {
                        run.deferred = true;
                        continue;
                    }
                    read_local_file(root, &relative)?
                } else {
                    read_local_file(root, &relative)?
                };
                if scoped && local_bytes.is_none() {
                    // A save notification only authorizes an upload. A removal has
                    // its own workspace change notification or is found by a full sync.
                    continue;
                }
                let local = local_bytes.as_deref().map(LocalFileMeta::from_bytes);
                let previous = run.state.files.get(&path).cloned();
                let base = previous
                    .as_ref()
                    .and_then(|file| file.remote_version.as_deref());
                // Local writes use the saved version as their compare-and-set precondition.
                let remote = match &remote_by_path {
                    Some(files) => files.get(&path).map(String::as_str),
                    None => base,
                };
                let remote_changed = remote != base;
                let local_changed = match (&local, &previous) {
                    (Some(local), Some(previous)) => local.hash != previous.local_hash,
                    (Some(_), None) => true,
                    (None, Some(_)) => true,
                    (None, None) => false,
                };

                let unchanged = !local_changed && !remote_changed;
                let already_deleted = local.is_none() && remote.is_none();
                // A damaged or incompatible local session must not be uploaded
                // over a usable remote copy, even if only this device changed.
                if local_changed
                    && let Some(bytes) = &local_bytes
                    && let Some(id) = ai_session_id(&path)
                {
                    let chat = parse_ai_session(id, bytes);
                    // An external app can edit an archive. Check the existing
                    // format before allowing it to replace a scoped session.
                    let archive_over_scope = chat.as_ref().is_some_and(|c| c.archived)
                        && remote.is_some()
                        && !remote_changed
                        && !parse_ai_session(id, &provider.pull(&path)?.content)
                            .is_some_and(|c| c.archived);
                    if chat.is_none() || archive_over_scope {
                        if let Some(version) = remote {
                            insert_conflict(
                                run.state,
                                &path,
                                Some(hash_bytes(bytes)),
                                Some(version.to_owned()),
                            );
                            run.state.conflicts.get_mut(&path).unwrap().message =
                                "Local conversation is damaged or incompatible".into();
                        }
                        run.report_processed(path, true, &mut progress);
                        continue;
                    }
                }

                let work = match (
                    local,
                    remote,
                    previous.as_ref(),
                    local_changed,
                    remote_changed,
                ) {
                    (Some(local), _, _, true, false) => Some(RemoteFileWork::Push(
                        PushFileRequest {
                            path: path.clone(),
                            content: local_bytes
                                .expect("changed local file was read before comparison"),
                            base_remote_version: base.map(str::to_owned),
                        },
                        local,
                    )),
                    (local, Some(_), _, false, true) => Some(RemoteFileWork::Pull(local)),
                    (local, None, _, false, true) => {
                        run.report_started(
                            &path,
                            (SyncProgressPhase::DeletingLocal, "Removing local"),
                            &mut progress,
                        );
                        if run.apply(&path, Ok(FileSyncOutcome::ApplyRemote(None, local)))? {
                            run.report_processed(path, true, &mut progress);
                        }
                        continue;
                    }
                    (Some(_), Some(_), _, true, true) => Some(RemoteFileWork::CheckConflict),
                    (None, Some(remote), Some(_), true, false) => {
                        Some(RemoteFileWork::Delete(DeleteFileRequest {
                            path: path.clone(),
                            base_remote_version: Some(remote.to_owned()),
                        }))
                    }
                    (None, Some(remote), Some(_), true, true) if path.starts_with("uniseq/ai/") => {
                        insert_conflict(run.state, &path, None, Some(remote.to_owned()));
                        None
                    }
                    (Some(local), None, Some(_), true, true) => {
                        insert_conflict(run.state, &path, Some(local.hash), None);
                        None
                    }
                    (Some(local), Some(remote), _, false, false) if !scoped => {
                        run.state.conflicts.remove(&path);
                        run.state.files.insert(
                            path.clone(),
                            synced_state(Some(remote.to_owned()), &local, now),
                        );
                        None
                    }
                    (None, None, _, _, _) if !scoped => {
                        run.state.conflicts.remove(&path);
                        run.state.files.remove(&path);
                        None
                    }
                    _ => None,
                };

                if let Some(work) = work {
                    run.report_started(&path, work.progress(), &mut progress);
                    if scoped {
                        let outcome = work.execute(provider, &path, true);
                        run.finish_remote_work(path, outcome, &mut progress)?;
                        continue;
                    }
                    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                        break;
                    }
                    if let Some(work_rx) = work_rx.take() {
                        start_remote_workers(
                            threads,
                            REMOTE_SYNC_CONCURRENCY,
                            work_rx,
                            result_tx.clone(),
                            move |path, work| work.execute(provider, path, false),
                        );
                    }
                    work_tx
                        .send((path, work))
                        .expect("sync workers receive requests");
                    in_flight += 1;
                } else {
                    run.report_processed(path, unchanged || already_deleted, &mut progress);
                }
            }
            Ok(())
        })();

        drop(work_tx);
        drop(result_tx);
        // The remote may already have accepted writes. Apply all outstanding
        // results before saving state or handing an error back for retry.
        for (path, outcome) in result_rx {
            if let Err(error) = run.finish_remote_work(path, outcome, &mut progress)
                && result.is_ok()
            {
                result = Err(error);
            }
        }
        result
    });

    let FileSyncRun {
        pushed,
        pulled,
        deleted_local,
        deleted_remote,
        deferred,
        completed,
        show_count,
        ..
    } = run;
    if let Err(error) = file_result {
        if state != saved_state {
            write_sync_state(root, &state)?;
        }
        return Err(error);
    }

    if !scoped && !deferred && !cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        state.last_synced_at = Some(now);
    }
    state.last_error = None;
    let conflicts = state.conflicts.values().cloned().collect::<Vec<_>>();
    progress(SyncProgress {
        show_count,
        operation: SyncProgressOperation::Sync,
        phase: SyncProgressPhase::Finalizing,
        current: completed,
        total,
        path: None,
        detail: Some("Finalizing sync".to_owned()),
    });
    write_sync_state(root, &state)?;
    Ok(SyncRunSummary {
        deferred,
        pushed,
        pulled,
        deleted_local,
        deleted_remote,
        conflicts,
        status: status_from_config_and_state(
            config.as_ref(),
            &state,
            &read_sync_auth_secrets(root)?,
            false,
        ),
    })
}

pub fn conflict_detail(
    root: &Path,
    provider: &dyn SyncProvider,
    path: &str,
) -> SyncResult<SyncConflictDetail> {
    let state = read_sync_state(root)?;
    let conflict = state
        .conflicts
        .get(path)
        .ok_or_else(|| SyncError::new("sync conflict not found"))?;
    let local = read_local_file(root, &path_from_remote(path)?)?;
    let remote = if conflict.remote_version.is_some() {
        let blob = provider.pull(path)?;
        if path.starts_with("uniseq/ai/")
            && Some(&blob.meta.remote_version) != conflict.remote_version.as_ref()
        {
            return Err(SyncError::new(
                "Remote chat changed. Sync again before resolving.",
            ));
        }
        Some(blob.content)
    } else {
        None
    };
    let display = |bytes: Option<&[u8]>| {
        let Some(bytes) = bytes else {
            return (String::new(), false);
        };
        if let Some(id) = ai_session_id(path) {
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
            return (text, false);
        }
        (String::from_utf8_lossy(bytes).into_owned(), false)
    };
    let (local_content, local_invalid) = display(local.as_deref());
    let (remote_content, remote_invalid) = display(remote.as_deref());
    Ok(SyncConflictDetail {
        expected: conflict.clone(),
        local_invalid,
        remote_invalid,
        local_deleted: conflict.local_hash.is_none(),
        path: path.to_owned(),
        local_content,
        remote_content,
        remote_version: conflict.remote_version.clone(),
    })
}

pub fn resolve_conflict(
    root: &Path,
    provider: &dyn SyncProvider,
    path: &str,
    resolution: SyncConflictResolution,
    expected: Option<&SyncConflictState>,
) -> SyncResult<SyncRunSummary> {
    let mut state = read_sync_state(root)?;
    let conflict = state
        .conflicts
        .get(path)
        .cloned()
        .ok_or_else(|| SyncError::new("sync conflict not found"))?;
    let now = now_unix_secs();
    let using_remote = !matches!(resolution, SyncConflictResolution::UseLocal);
    let keeping_both = matches!(resolution, SyncConflictResolution::KeepBothChats);
    let ai_file = path.starts_with("uniseq/ai/");
    if ai_file {
        let local = read_local_file(root, &path_from_remote(path)?)?;
        if expected != Some(&conflict) || local.as_deref().map(hash_bytes) != conflict.local_hash {
            return Err(SyncError::new(
                "Chat changed since the conflict. Sync again before resolving.",
            ));
        }
    }
    if keeping_both
        && (ai_session_id(path).is_none()
            || conflict.remote_version.is_none()
            || conflict.local_hash.is_none())
    {
        return Err(SyncError::new(
            "Keeping both requires two saved conversations",
        ));
    }
    let deleting_remote = ai_file && !using_remote && conflict.local_hash.is_none();
    let deleting_local = using_remote && conflict.remote_version.is_none();

    match resolution {
        SyncConflictResolution::UseLocal if deleting_remote => {
            if !state.files.contains_key(path) {
                return Err(SyncError::new(
                    "No local deletion to sync for this conversation.",
                ));
            }
            match provider.delete(DeleteFileRequest {
                path: path.to_owned(),
                base_remote_version: conflict.remote_version,
            })? {
                PushResult::Accepted { .. } => {
                    state.conflicts.remove(path);
                    state.files.remove(path);
                }
                PushResult::Conflict { current } => {
                    insert_conflict(&mut state, path, None, Some(current.remote_version));
                }
            }
        }
        SyncConflictResolution::UseLocal => {
            let relative_path = path_from_remote(path)?;
            let content = fs::read(root.join(&relative_path))?;
            if invalid_chat(path, &content) {
                return Err(SyncError::new("The local conversation is invalid"));
            }
            let local = LocalFileMeta {
                hash: hash_bytes(&content),
                size: content.len() as u64,
            };
            let result = provider.push(PushFileRequest {
                path: path.to_owned(),
                content,
                base_remote_version: conflict.remote_version,
            })?;
            match result {
                PushResult::Accepted { remote_version, .. } => {
                    state.conflicts.remove(path);
                    state.files.insert(
                        path.to_owned(),
                        synced_state(Some(remote_version), &local, now),
                    );
                }
                PushResult::Conflict { current } => {
                    insert_conflict(
                        &mut state,
                        path,
                        Some(local.hash),
                        Some(current.remote_version),
                    );
                }
            }
        }
        SyncConflictResolution::UseRemote if conflict.remote_version.is_none() => {
            remove_workspace_file(root, path)?;
            state.conflicts.remove(path);
            state.files.remove(path);
        }
        SyncConflictResolution::UseRemote | SyncConflictResolution::KeepBothChats => {
            let blob = provider.pull(path)?;
            if ai_file && Some(&blob.meta.remote_version) != conflict.remote_version.as_ref() {
                return Err(SyncError::new(
                    "Remote chat changed. Sync again before resolving.",
                ));
            }
            if let Some(id) = ai_session_id(path) {
                if parse_ai_session(id, &blob.content).is_none() {
                    return Err(SyncError::new("The remote conversation is invalid"));
                }
                if keeping_both {
                    // Write the copy first. A failure must leave the local branch recoverable.
                    let bytes = fs::read(root.join(path_from_remote(path)?))?;
                    let chat = parse_ai_session(id, &bytes)
                        .ok_or_else(|| SyncError::new("The local conversation is invalid"))?;
                    // Preserve fields this version doesn't interpret, including
                    // archived citations and per-message metadata.
                    let mut copy: serde_json::Value = serde_json::from_slice(&bytes)?;
                    let new_id = super::next_ai_chat_session_id();
                    let destination = super::ai_chat_session_path(root, &new_id)
                        .map_err(|e| SyncError::new(e.message))?;
                    if destination.try_exists()? {
                        return Err(SyncError::new("Chat copy already exists. Please retry."));
                    }
                    copy["session_id"] = new_id.into();
                    copy["title"] = format!("{} (local copy)", chat.title).into();
                    write_json(&destination, &copy)?;
                }
            } else if keeping_both {
                return Err(SyncError::new("This file is not a saved conversation"));
            }
            write_workspace_file(root, path, &blob.content)?;
            let local = local_file_for_path(root, path)?;
            state.conflicts.remove(path);
            state.files.insert(
                path.to_owned(),
                synced_state(Some(blob.meta.remote_version), &local, now),
            );
        }
    }

    state.last_synced_at = Some(now);
    state.last_error = None;
    write_sync_state(root, &state)?;
    Ok(SyncRunSummary {
        deferred: false,
        pushed: usize::from(
            !using_remote && !deleting_remote && !state.conflicts.contains_key(path),
        ),
        pulled: usize::from(using_remote && !deleting_local),
        deleted_local: usize::from(deleting_local),
        deleted_remote: usize::from(deleting_remote && !state.conflicts.contains_key(path)),
        conflicts: state.conflicts.values().cloned().collect(),
        status: status_from_config_and_state(
            read_sync_config(root)?.as_ref(),
            &state,
            &read_sync_auth_secrets(root)?,
            false,
        ),
    })
}

pub fn sync_config_path(root: &Path) -> PathBuf {
    root.join(UNISEQ_DIR).join(SYNC_CONFIG_FILE_NAME)
}

fn sync_auth_path(root: &Path) -> PathBuf {
    root.join(UNISEQ_DIR).join(SYNC_AUTH_FILE_NAME)
}

fn sync_state_path(root: &Path) -> PathBuf {
    root.join(UNISEQ_DIR).join(SYNC_STATE_FILE_NAME)
}

fn file_write_response(
    response: reqwest::blocking::Response,
    operation: &str,
    path: &str,
) -> SyncResult<PushResult> {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(SyncError::new_auth_expired("sync token expired"));
    }
    if !status.is_success() && status != reqwest::StatusCode::CONFLICT {
        let mut error = SyncError::new(format!(
            "remote {operation} failed for '{path}' with status {status}"
        ));
        if status == reqwest::StatusCode::NOT_FOUND {
            // A workspace 404 must not be mistaken for an already-deleted file.
            error.file_missing = response
                .json::<serde_json::Value>()
                .ok()
                .is_some_and(|body| body["error"].as_str() == Some("File not found"));
        }
        return Err(error);
    }
    push_response_from_response(response)
}

fn push_response_from_response(response: reqwest::blocking::Response) -> SyncResult<PushResult> {
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(PushResult::Accepted {
            remote_version: now_unix_secs().to_string(),
            updated_at: None,
        });
    }
    let payload: PushResponse = response.json()?;
    Ok(match payload {
        PushResponse::Accepted {
            remote_version,
            updated_at,
        } => PushResult::Accepted {
            remote_version,
            updated_at,
        },
        PushResponse::Conflict { current } => PushResult::Conflict { current },
    })
}

fn remove_sync_file_if_exists(path: &Path) -> SyncResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
fn disconnect_deleted_remote_with_provider(
    root: &Path,
    provider: &dyn SyncProvider,
) -> SyncResult<bool> {
    match provider.list() {
        Ok(_) => Ok(false),
        Err(error) if error.remote_missing => {
            clear_sync_metadata(root)?;
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

fn status_from_config_and_state(
    config: Option<&SyncConfig>,
    state: &SyncState,
    secrets: &SyncAuthSecrets,
    syncing: bool,
) -> SyncStatus {
    let Some(config) = config else {
        return SyncStatus {
            kind: SyncStatusKind::Off,
            enabled: false,
            background_loop_running: false,
            provider: None,
            sync_root_url: None,
            remote_workspace_id: None,
            remote_workspace_name: None,
            remote_workspace_url: None,
            auth: None,
            last_synced_at: state.last_synced_at,
            last_error: state.last_error.clone(),
            conflicts: Vec::new(),
        };
    };

    let conflicts = state.conflicts.values().cloned().collect::<Vec<_>>();
    let kind = if !config.enabled {
        SyncStatusKind::Off
    } else if syncing {
        SyncStatusKind::Syncing
    } else if !conflicts.is_empty() {
        SyncStatusKind::Conflict
    } else if state.last_error.is_some() {
        SyncStatusKind::Error
    } else if state.last_synced_at.is_some() {
        SyncStatusKind::Synced
    } else {
        SyncStatusKind::Ready
    };

    SyncStatus {
        kind,
        enabled: config.enabled,
        background_loop_running: false,
        provider: Some(config.provider.clone()),
        sync_root_url: Some(config.sync_root_url.clone()),
        remote_workspace_id: Some(config.remote_workspace_id.clone()),
        remote_workspace_name: Some(config.remote_workspace_name.clone()),
        remote_workspace_url: Some(HttpSyncProvider::workspace_url_for(
            &config.sync_root_url,
            &config.remote_workspace_id,
        )),
        auth: Some(SyncStatusAuth {
            kind: config.auth.kind.clone(),
            has_bearer_token: secrets.bearer_token.is_some(),
        }),
        last_synced_at: state.last_synced_at,
        last_error: state.last_error.clone(),
        conflicts,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalFileMeta {
    hash: String,
    size: u64,
}

impl LocalFileMeta {
    fn from_bytes(content: &[u8]) -> Self {
        Self {
            hash: hash_bytes(content),
            size: content.len() as u64,
        }
    }
}

#[cfg(test)]
fn scan_local_files(root: &Path) -> SyncResult<BTreeMap<String, LocalFileMeta>> {
    scan_local_files_with_progress(root, |_, _, _| {})
}

#[cfg(test)]
fn scan_local_files_with_progress<F>(
    root: &Path,
    mut progress: F,
) -> SyncResult<BTreeMap<String, LocalFileMeta>>
where
    F: FnMut(usize, usize, Option<&str>),
{
    let entries = collect_local_file_entries(root)?;
    let total = entries.len();
    let mut files = BTreeMap::new();
    progress(0, total, None);
    for (index, entry) in entries.iter().enumerate() {
        let content = fs::read(&entry.local_path)?;
        files.insert(
            entry.remote_path.clone(),
            LocalFileMeta {
                hash: hash_bytes(&content),
                size: content.len() as u64,
            },
        );
        progress(index + 1, total, Some(entry.remote_path.as_str()));
    }
    Ok(files)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalFileEntry {
    local_path: PathBuf,
    remote_path: String,
}

fn collect_local_file_entries(root: &Path) -> SyncResult<Vec<LocalFileEntry>> {
    let mut entries = Vec::new();
    collect_local_file_entries_inner(root, root, &mut entries)?;
    entries.sort_by(|left, right| left.remote_path.cmp(&right.remote_path));
    Ok(entries)
}

pub(crate) fn workspace_files_under(root: &Path, directory: &Path) -> SyncResult<Vec<PathBuf>> {
    if !fs::symlink_metadata(directory)?.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    collect_local_file_entries_inner(root, directory, &mut entries)?;
    entries
        .into_iter()
        .map(|entry| path_from_remote(&entry.remote_path))
        .collect()
}

fn collect_local_file_entries_inner(
    root: &Path,
    current: &Path,
    entries: &mut Vec<LocalFileEntry>,
) -> SyncResult<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root).map_err(|_| {
            SyncError::new(format!("path is outside workspace: {}", path.display()))
        })?;
        if should_skip_path(relative) {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_local_file_entries_inner(root, &path, entries)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let remote_path = remote_path_from_relative(relative)?;
        entries.push(LocalFileEntry {
            local_path: path,
            remote_path,
        });
    }
    Ok(())
}

fn local_file_for_path(root: &Path, path: &str) -> SyncResult<LocalFileMeta> {
    let content = fs::read(root.join(path_from_remote(path)?))?;
    Ok(LocalFileMeta::from_bytes(&content))
}

fn read_local_file(root: &Path, relative: &Path) -> SyncResult<Option<Vec<u8>>> {
    match fs::read(root.join(relative)) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

// Call while holding the workspace controller lock shared with editor registration.
fn editor_is_active(state: &super::AppState, root: &Path, relative: &Path) -> bool {
    let page_id = if relative == Path::new(super::SCRATCHPAD_PATH) {
        super::SCRATCHPAD_EDITOR_ID.to_owned()
    } else {
        let Ok(page_id) = PageId::from_workspace_path(relative) else {
            return false;
        };
        super::page_id_to_string(&page_id)
    };
    state
        .sync_editors
        .lock()
        .unwrap()
        .contains(&super::sync_editor::EditorFile {
            root: super::workspace_path_to_string(root),
            page_id,
        })
}

fn apply_remote_file(
    root: &Path,
    path: &str,
    expected: Option<&LocalFileMeta>,
    content: Option<&[u8]>,
    app: Option<&AppHandle>,
    cancelled: Option<&AtomicBool>,
) -> SyncResult<bool> {
    let state = app.map(|app| app.state::<super::AppState>());
    // Match the history -> controller order used by the chat commands.
    let _history = state
        .as_ref()
        .filter(|_| path.starts_with("uniseq/ai/"))
        .map(|state| state.ai_history_lock.lock().unwrap());
    let controller = state.as_ref().map(|state| state.controller.lock().unwrap());
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Ok(false);
    }
    let session = match &controller {
        Some(controller) => match controller.session() {
            Ok(session) if session.workspace_root() == root => Some(session),
            _ => return Ok(false),
        },
        None => None,
    };
    let relative = path_from_remote(path)?;
    if state
        .as_ref()
        .is_some_and(|state| editor_is_active(state, root, &relative))
    {
        return Ok(false);
    }
    let page = PageId::from_workspace_path(&relative).is_ok();
    let scratchpad = relative == Path::new(super::SCRATCHPAD_PATH);
    let current = read_local_file(root, &relative)?;
    if current.as_deref().map(LocalFileMeta::from_bytes).as_ref() != expected {
        return Ok(false);
    }
    match content {
        Some(content) => {
            if (page || scratchpad) && session.is_some() && std::str::from_utf8(content).is_err() {
                return Err(SyncError::new(format!("remote page '{path}' is not UTF-8")));
            }
            write_file_atomically(&root.join(&relative), content)?;
        }
        None => remove_workspace_file(root, path)?,
    }
    if page && let Some(session) = session {
        session
            .reconcile_workspace_file(relative)
            .map_err(|error| SyncError::new(error.to_string()))?;
    }
    if let Some(app) = app
        && let Some(id) = ai_session_id(path)
    {
        let _ = app.emit(
            "ai-session-changed",
            (super::workspace_path_to_string(root), id),
        );
    }
    if scratchpad && let Some(app) = app {
        let _ = app.emit("scratchpad-changed", super::workspace_path_to_string(root));
    }
    if matches!(path, super::STREAM_ORDER_PATH | "uniseq/page-order.json")
        && let Some(app) = app
    {
        let _ = app.emit(
            "workspace-order-changed",
            super::workspace_path_to_string(root),
        );
    }
    Ok(true)
}

fn ai_session_id(path: &str) -> Option<&str> {
    let id = path
        .strip_prefix("uniseq/ai/sessions/")?
        .strip_suffix(".json")?;
    (!id.contains('/')).then_some(id)
}

struct ChatTranscript {
    title: String,
    messages: Vec<super::AiChatMessageDto>,
    archived: bool,
}

fn parse_ai_session(id: &str, bytes: &[u8]) -> Option<ChatTranscript> {
    if !super::valid_ai_chat_session_id(id) {
        return None;
    }
    if let Ok(chat) = serde_json::from_slice::<super::PersistedAiChatSession>(bytes) {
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

fn reject_incoming_chat(root: &Path, path: &str, bytes: &[u8]) -> bool {
    let Some(id) = ai_session_id(path) else {
        return false;
    };
    let Some(chat) = parse_ai_session(id, bytes) else {
        return true;
    };
    chat.archived && super::read_ai_chat_session(root, id).is_ok()
}

fn invalid_chat(path: &str, bytes: &[u8]) -> bool {
    ai_session_id(path).is_some_and(|id| parse_ai_session(id, bytes).is_none())
}

fn record_invalid_chat(
    state: &mut SyncState,
    path: &str,
    local_hash: Option<String>,
    version: String,
) {
    insert_conflict(state, path, local_hash, Some(version));
    state.conflicts.get_mut(path).unwrap().message =
        "Remote conversation is damaged or incompatible".into();
}

fn local_ai_cache(relative: &Path) -> bool {
    let mut components = relative.components();
    ["uniseq", "ai", ".cache"].iter().all(|expected| {
        components
            .next()
            .and_then(component_name)
            .is_some_and(|s| s.eq_ignore_ascii_case(expected))
    })
}

fn should_skip_path(relative: &Path) -> bool {
    if local_ai_cache(relative) {
        return true;
    }
    let mut components = relative.components();
    let first = components.next().and_then(component_name);
    if first == Some(PAGE_TRANSACTION_DIR_NAME) {
        return true;
    }
    if first == Some(UNISEQ_DIR) {
        let second = components.next().and_then(component_name);
        if matches!(
            second,
            Some(
                SYNC_CONFIG_FILE_NAME
                    | SYNC_AUTH_FILE_NAME
                    | SYNC_STATE_FILE_NAME
                    | INITIAL_PULL_FILE_NAME
            )
        ) {
            return true;
        }
    }
    relative
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(".uniseq-txn-") || name.ends_with(".tmp"))
}

fn component_name(component: Component<'_>) -> Option<&str> {
    match component {
        Component::Normal(name) => name.to_str(),
        _ => None,
    }
}

fn remote_path_from_relative(path: &Path) -> SyncResult<String> {
    let mut segments = Vec::new();
    for component in path.components() {
        let Component::Normal(segment) = component else {
            return Err(SyncError::new(
                "workspace path contains unsupported component",
            ));
        };
        let segment = segment
            .to_str()
            .ok_or_else(|| SyncError::new("workspace path is not valid UTF-8"))?;
        segments.push(segment.to_owned());
    }
    Ok(segments.join("/"))
}

fn path_from_remote(path: &str) -> SyncResult<PathBuf> {
    let mut output = PathBuf::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(SyncError::new(format!("invalid remote path '{path}'")));
        }
        if segment.contains('\\') {
            return Err(SyncError::new(format!("invalid remote path '{path}'")));
        }
        output.push(segment);
    }
    Ok(output)
}

fn write_workspace_file(root: &Path, path: &str, content: &[u8]) -> SyncResult<()> {
    let relative = path_from_remote(path)?;
    write_file_atomically(&root.join(relative), content)
}

fn remove_workspace_file(root: &Path, path: &str) -> SyncResult<()> {
    let absolute = root.join(path_from_remote(path)?);
    match fs::remove_file(absolute) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn synced_state(remote_version: Option<String>, local: &LocalFileMeta, now: u64) -> SyncFileState {
    SyncFileState {
        remote_version,
        local_hash: local.hash.clone(),
        size: local.size,
        last_synced_at: now,
    }
}

// Compare current bytes, rather than change history or hashes alone. Never
// normalize whitespace here: it can carry meaning in Markdown and other files.
fn reconcile_file_conflict(
    root: &Path,
    state: &mut SyncState,
    path: &str,
    now: u64,
    app: Option<&AppHandle>,
    remote: RemoteFileBlob,
) -> SyncResult<()> {
    let content = {
        let state = app.map(|app| app.state::<super::AppState>());
        let _controller = state.as_ref().map(|state| state.controller.lock().unwrap());
        fs::read(root.join(path_from_remote(path)?))?
    };
    let local = LocalFileMeta {
        hash: hash_bytes(&content),
        size: content.len() as u64,
    };
    if content == remote.content {
        state.conflicts.remove(path);
        state.files.insert(
            path.to_owned(),
            synced_state(Some(remote.meta.remote_version), &local, now),
        );
    } else {
        insert_conflict(
            state,
            path,
            Some(local.hash),
            Some(remote.meta.remote_version),
        );
    }
    Ok(())
}

fn insert_conflict(
    state: &mut SyncState,
    path: &str,
    local_hash: Option<String>,
    remote_version: Option<String>,
) {
    state.conflicts.insert(
        path.to_owned(),
        SyncConflictState {
            path: path.to_owned(),
            local_hash,
            remote_version,
            message: "local and remote both changed".to_owned(),
        },
    );
}

fn parse_sync_metadata<T: serde::de::DeserializeOwned>(
    path: &Path,
    contents: &str,
) -> SyncResult<T> {
    serde_json::from_str(contents).map_err(|error| {
        SyncError::new(format!(
            "Could not read sync metadata '{}': {error}",
            path.display()
        ))
    })
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> SyncResult<()> {
    write_file_atomically(path, serde_json::to_string_pretty(value)?.as_bytes())
}

pub(crate) fn write_file_atomically(path: &Path, contents: &[u8]) -> SyncResult<()> {
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Readers (including UI status checks) must see a complete old or new file,
    // never the empty/truncated file exposed by writing the destination directly.
    let (temp_path, mut file) = loop {
        let temp_path = path.with_extension(format!(
            "uniseq.{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| -> std::io::Result<()> {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result.map_err(SyncError::from)
}

fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Fnv1a64::default();
    hasher.write(bytes);
    format!("{:016x}", hasher.finish())
}

#[derive(Default)]
struct Fnv1a64(u64);

impl Hasher for Fnv1a64 {
    fn finish(&self) -> u64 {
        if self.0 == 0 {
            0xcbf29ce484222325
        } else {
            self.0
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut hash = self.finish();
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        self.0 = hash;
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_encode_segment(segment: &str) -> String {
    let mut encoded = String::new();
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn header_string(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn normalize_bearer_token(token: Option<String>) -> Option<String> {
    token
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LocalWriteKind {
    EditorSave,
    WorkspaceChange,
}

pub enum SyncLoopMessage {
    EditorSaved(Vec<PathBuf>),
    WorkspaceChanged,
    FocusChanged,
    Stop,
}

pub fn run_sync_loop(
    root: PathBuf,
    app: AppHandle,
    sync_lock: Arc<Mutex<()>>,
    rx: mpsc::Receiver<SyncLoopMessage>,
    cancelled: Arc<AtomicBool>,
) {
    let check_interval = Duration::from_secs(5);
    let state = app.state::<super::AppState>();
    let window_focused = || state.window_focused.load(Ordering::Acquire);
    let mut general_requested = true;
    let mut next_full_sync_at = Instant::now();

    let mut pending_paths = BTreeSet::new();
    let mut retry_local_at = None;
    let run = |scope: SyncScope<'_>| {
        let Ok(_guard) = sync_lock.try_lock() else {
            return None;
        };
        let result = do_background_sync(&root, &app, &cancelled, scope, emit_sync_progress(&app));
        if cancelled.load(Ordering::Acquire) {
            return Some((false, false));
        }
        let error = result
            .as_ref()
            .err()
            .map(|error| error.message().to_owned());
        let failed = error.is_some();
        let complete = result.as_ref().is_ok_and(|(_, deferred)| !deferred);
        let status = result
            .map(|(status, _)| status)
            .unwrap_or_else(|_| sync_status(&root).ok());
        if let Some(mut status) = status {
            status.background_loop_running = true;
            let _ = app.emit("sync-status", &status);
        }
        let _ = app.emit(
            "sync-background-finished",
            BackgroundSyncFinished {
                root: super::workspace_path_to_string(&root),
                error,
                full: !matches!(scope, SyncScope::EditorSaves(_)),
            },
        );
        Some((complete, failed))
    };

    while !cancelled.load(Ordering::Acquire) {
        let full_deadline = (general_requested || window_focused()).then_some(next_full_sync_at);
        let deadline = [full_deadline, retry_local_at].into_iter().flatten().min();
        let message = match deadline {
            Some(deadline) => rx.recv_timeout(deadline.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        match message {
            Ok(SyncLoopMessage::EditorSaved(paths)) => {
                pending_paths.extend(paths);
                retry_local_at.get_or_insert_with(Instant::now);
            }
            Ok(SyncLoopMessage::WorkspaceChanged) => {
                general_requested = true;
                next_full_sync_at = Instant::now();
            }
            Ok(SyncLoopMessage::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(SyncLoopMessage::FocusChanged) | Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        // Check deadlines even when the receiver always has more write notifications.
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let now = Instant::now();
        if (general_requested || window_focused()) && now >= next_full_sync_at {
            next_full_sync_at = now + check_interval;
            if let Some((_, failed)) = run(SyncScope::General) {
                general_requested = failed;
            }
            let finished_at = Instant::now();
            if finished_at >= next_full_sync_at {
                next_full_sync_at = finished_at + check_interval;
            }
        }
        if retry_local_at.is_some_and(|retry| Instant::now() >= retry) {
            retry_local_at = match run(SyncScope::EditorSaves(&pending_paths)) {
                Some((true, _)) => {
                    pending_paths.clear();
                    None
                }
                Some((false, _)) => Some(Instant::now() + Duration::from_secs(5)),
                None => Some(Instant::now() + Duration::from_millis(500)),
            };
        }
    }
}

#[derive(Clone, Serialize)]
struct BackgroundSyncFinished {
    root: String,
    error: Option<String>,
    full: bool,
}

fn do_background_sync<F>(
    root: &Path,
    app: &AppHandle,
    cancelled: &AtomicBool,
    scope: SyncScope<'_>,
    mut progress: F,
) -> SyncResult<(Option<SyncStatus>, bool)>
where
    F: FnMut(SyncProgress),
{
    let Some(config) = read_sync_config(root)?.filter(|config| config.enabled) else {
        return Ok((None, false));
    };
    let secrets = read_sync_auth_secrets(root)?;
    let provider = HttpSyncProvider::new_workspace_with_auth(
        &config.sync_root_url,
        &config.remote_workspace_id,
        secrets.bearer_token.clone(),
    )?;
    let result = match sync_workspace_files(
        root,
        &provider,
        Some(app),
        Some(cancelled),
        scope,
        &mut progress,
    ) {
        Err(error) if error.auth_expired && !cancelled.load(Ordering::Acquire) => {
            let new_secrets = refresh_supabase_auth(&config.sync_root_url, &secrets)?;
            write_sync_auth_secrets(root, &new_secrets)?;
            let new_provider = HttpSyncProvider::new_workspace_with_auth(
                &config.sync_root_url,
                &config.remote_workspace_id,
                new_secrets.bearer_token,
            )?;
            sync_workspace_files(
                root,
                &new_provider,
                Some(app),
                Some(cancelled),
                scope,
                progress,
            )
        }
        other => other,
    };
    match result {
        Ok(summary) => Ok((Some(summary.status), summary.deferred)),
        Err(error) if error.remote_missing && !cancelled.load(Ordering::Acquire) => {
            clear_sync_metadata(root)?;
            sync_status(root).map(|status| (Some(status), false))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_errors_identify_the_file_and_preserve_its_contents() {
        let root = test_root("uniseq-sync-invalid-metadata");
        fs::create_dir_all(root.join(UNISEQ_DIR)).unwrap();
        for path in [
            sync_config_path(&root),
            sync_auth_path(&root),
            sync_state_path(&root),
        ] {
            for contents in ["", "{\"files\":"] {
                fs::write(&path, contents).unwrap();
                let error = if path == sync_config_path(&root) {
                    read_sync_config(&root).unwrap_err()
                } else if path == sync_auth_path(&root) {
                    read_sync_auth_secrets(&root).unwrap_err()
                } else {
                    read_sync_state(&root).unwrap_err()
                };
                assert!(error.message().contains(&path.display().to_string()));
                assert_eq!(fs::read_to_string(&path).unwrap(), contents);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn metadata_remains_readable_during_concurrent_replacement() {
        let root = test_root("uniseq-sync-atomic-metadata");
        write_sync_state(&root, &SyncState::default()).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            let root = &root;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                for timestamp in 0..100 {
                    write_sync_state(
                        root,
                        &SyncState {
                            last_synced_at: Some(timestamp),
                            ..SyncState::default()
                        },
                    )
                    .unwrap();
                }
            });
            barrier.wait();
            for _ in 0..1000 {
                read_sync_state(root).unwrap();
            }
        });
        assert_eq!(read_sync_state(&root).unwrap().last_synced_at, Some(99));
        assert_eq!(fs::read_dir(root.join(UNISEQ_DIR)).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    struct MockProvider {
        list_result: SyncResult<Vec<RemoteFileMeta>>,
    }

    impl SyncProvider for MockProvider {
        fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
            self.list_result.clone()
        }

        fn pull(&self, _path: &str) -> SyncResult<RemoteFileBlob> {
            unreachable!("pull should not be called in these tests");
        }

        fn push(&self, _request: PushFileRequest) -> SyncResult<PushResult> {
            unreachable!("push should not be called in these tests");
        }

        fn delete(&self, _request: DeleteFileRequest) -> SyncResult<PushResult> {
            unreachable!("delete should not be called in these tests");
        }
    }

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("{name}-{}", now_unix_secs()))
    }

    #[test]
    fn editor_save_uploads_its_snapshot_and_the_next_save_advances_from_it() {
        struct ScopedProvider<'a> {
            root: &'a Path,
            push_calls: AtomicU64,
        }
        impl SyncProvider for ScopedProvider<'_> {
            fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
                panic!("a scoped write must not list the workspace");
            }
            fn pull(&self, _path: &str) -> SyncResult<RemoteFileBlob> {
                panic!("an accepted write must not download the file");
            }
            fn push(&self, request: PushFileRequest) -> SyncResult<PushResult> {
                assert_eq!(request.path, "pages/A.md");
                let remote_version = match self.push_calls.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        assert_eq!(request.base_remote_version.as_deref(), Some("v1"));
                        assert_eq!(request.content, b"current");
                        fs::write(self.root.join("pages/A.md"), b"next save").unwrap();
                        "v2"
                    }
                    1 => {
                        assert_eq!(request.base_remote_version.as_deref(), Some("v2"));
                        assert_eq!(request.content, b"next save");
                        "v3"
                    }
                    _ => panic!("only two uploads are expected"),
                };
                Ok(PushResult::Accepted {
                    remote_version: remote_version.to_owned(),
                    updated_at: None,
                })
            }
            fn delete(&self, _request: DeleteFileRequest) -> SyncResult<PushResult> {
                panic!("the selected file still exists");
            }
        }

        let root = conflict_test_workspace("uniseq-scope-push", b"current", Some(b"previous"));
        fs::write(root.join("pages/Unrelated.md"), b"other local edit").unwrap();
        let paths = BTreeSet::from([PathBuf::from("pages/A.md")]);
        let provider = ScopedProvider {
            root: &root,
            push_calls: AtomicU64::new(0),
        };
        for (saved, version) in [(b"current".as_slice(), "v2"), (b"next save", "v3")] {
            let summary = sync_workspace_files(
                &root,
                &provider,
                None,
                None,
                SyncScope::EditorSaves(&paths),
                |_| {},
            )
            .unwrap();
            assert_eq!(summary.pushed, 1);
            let state = read_sync_state(&root).unwrap();
            let synced = &state.files["pages/A.md"];
            assert_eq!(synced.remote_version.as_deref(), Some(version));
            assert_eq!(synced.local_hash, hash_bytes(saved));
            assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"next save");
            assert!(!state.files.contains_key("pages/Unrelated.md"));
            assert_eq!(state.last_synced_at, None);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_editor_save_does_not_delete_the_remote_file() {
        let root = conflict_test_workspace("uniseq-stale-save", b"current", Some(b"previous"));
        fs::remove_file(root.join("pages/A.md")).unwrap();
        let paths = BTreeSet::from([PathBuf::from("pages/A.md")]);
        let provider = MockProvider {
            list_result: Err(SyncError::new("a scoped write must not list the workspace")),
        };

        let summary = sync_workspace_files(
            &root,
            &provider,
            None,
            None,
            SyncScope::EditorSaves(&paths),
            |_| {},
        )
        .unwrap();

        assert_eq!((summary.pushed, summary.deleted_remote), (0, 0));
        assert!(
            read_sync_state(&root)
                .unwrap()
                .files
                .contains_key("pages/A.md")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sync_counter_starts_with_unchanged_paths_and_stays_hidden_without_file_work() {
        let root =
            conflict_test_workspace("uniseq-scope-progress", b"unchanged", Some(b"unchanged"));
        fs::write(root.join("pages/B.md"), b"deleted remotely").unwrap();
        let mut state = read_sync_state(&root).unwrap();
        state.files.insert(
            "pages/B.md".to_owned(),
            synced_state(
                Some("v1".to_owned()),
                &LocalFileMeta::from_bytes(b"deleted remotely"),
                0,
            ),
        );
        write_sync_state(&root, &state).unwrap();

        let provider = MockProvider {
            list_result: Ok(vec![RemoteFileMeta {
                path: "pages/A.md".to_owned(),
                remote_version: "v1".to_owned(),
                size: 9,
                updated_at: None,
            }]),
        };
        let mut progress = Vec::new();
        sync_once_with_progress(&root, &provider, |event| progress.push(event)).unwrap();
        let first_count = progress.iter().find(|event| event.show_count).unwrap();
        assert_eq!(first_count.phase, SyncProgressPhase::DeletingLocal);
        assert_eq!((first_count.current, first_count.total), (1, 2));

        progress.clear();
        sync_once_with_progress(&root, &provider, |event| progress.push(event)).unwrap();
        assert!(progress.iter().all(|event| !event.show_count));
        fs::remove_dir_all(root).unwrap();
    }

    struct FileProvider {
        content: Vec<u8>,
        listed_version: String,
        pulled_version: String,
        fail_pull: bool,
        push_calls: std::sync::atomic::AtomicUsize,
    }

    impl FileProvider {
        fn meta(&self, version: &str) -> RemoteFileMeta {
            RemoteFileMeta {
                path: "pages/A.md".to_owned(),
                remote_version: version.to_owned(),
                size: self.content.len() as u64,
                updated_at: None,
            }
        }
    }

    impl SyncProvider for FileProvider {
        fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
            Ok(vec![self.meta(&self.listed_version)])
        }

        fn pull(&self, path: &str) -> SyncResult<RemoteFileBlob> {
            assert_eq!(path, "pages/A.md");
            if self.fail_pull {
                return Err(SyncError::new("network timeout"));
            }
            Ok(RemoteFileBlob {
                meta: self.meta(&self.pulled_version),
                content: self.content.clone(),
            })
        }

        fn push(&self, request: PushFileRequest) -> SyncResult<PushResult> {
            assert_eq!(request.path, "pages/A.md");
            self.push_calls.fetch_add(1, Ordering::SeqCst);
            Ok(PushResult::Conflict {
                current: self.meta(&self.pulled_version),
            })
        }

        fn delete(&self, _request: DeleteFileRequest) -> SyncResult<PushResult> {
            panic!("reconciliation must never delete a file");
        }
    }

    fn conflict_test_workspace(name: &str, content: &[u8], previous: Option<&[u8]>) -> PathBuf {
        let root = test_root(name);
        fs::create_dir_all(root.join("pages")).unwrap();
        fs::write(root.join("pages/A.md"), content).unwrap();
        write_sync_config(
            &root,
            &SyncConfig::new_with_auth(
                SyncProviderKind::Uniseq,
                "https://sync.example.com".to_owned(),
                "workspace-1".to_owned(),
                "Workspace 1".to_owned(),
                SyncAuthConfig::default(),
            ),
        )
        .unwrap();
        let mut state = SyncState::default();
        if let Some(previous) = previous {
            state.files.insert(
                "pages/A.md".to_owned(),
                synced_state(
                    Some("v1".to_owned()),
                    &LocalFileMeta {
                        hash: hash_bytes(previous),
                        size: previous.len() as u64,
                    },
                    0,
                ),
            );
        }
        insert_conflict(
            &mut state,
            "pages/A.md",
            Some(hash_bytes(content)),
            Some("v1".to_owned()),
        );
        write_sync_state(&root, &state).unwrap();
        root
    }

    #[test]
    fn initial_pull_resumes_completed_files_after_an_interrupted_download() {
        struct DownloadProvider {
            interrupted: Option<Mutex<mpsc::Receiver<()>>>,
            requests: Mutex<BTreeSet<String>>,
        }

        impl SyncProvider for DownloadProvider {
            fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
                Ok(['A', 'B', 'C']
                    .into_iter()
                    .map(|name| RemoteFileMeta {
                        path: format!("pages/{name}.md"),
                        remote_version: if self.interrupted.is_none() && name == 'C' {
                            "v2".to_owned()
                        } else {
                            "v1".to_owned()
                        },
                        size: 2,
                        updated_at: None,
                    })
                    .collect())
            }

            fn pull(&self, path: &str) -> SyncResult<RemoteFileBlob> {
                self.requests.lock().unwrap().insert(path.to_owned());
                if path == "pages/B.md"
                    && let Some(gate) = &self.interrupted
                {
                    gate.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                    return Err(SyncError::new("connection interrupted"));
                }
                let meta = self
                    .list()?
                    .into_iter()
                    .find(|meta| meta.path == path)
                    .unwrap();
                let content = meta.remote_version.as_bytes().to_vec();
                Ok(RemoteFileBlob { meta, content })
            }

            fn push(&self, _request: PushFileRequest) -> SyncResult<PushResult> {
                panic!("initial pull does not upload");
            }

            fn delete(&self, _request: DeleteFileRequest) -> SyncResult<PushResult> {
                panic!("initial pull does not delete remote files");
            }
        }

        let root = conflict_test_workspace("initial-pull-resume", b"old", None);
        let (release, gate) = mpsc::channel();
        let interrupted = DownloadProvider {
            interrupted: Some(Mutex::new(gate)),
            requests: Mutex::default(),
        };
        let error = initial_pull_with_progress(&root, &interrupted, |progress| {
            if progress.phase == SyncProgressPhase::Pulling && progress.current == 2 {
                release.send(()).unwrap();
            }
        })
        .unwrap_err();
        assert_eq!(error.message(), "connection interrupted");
        assert!(initial_pull_pending(&root));
        fs::OpenOptions::new()
            .append(true)
            .open(initial_pull_path(&root))
            .unwrap()
            .write_all(b"[\"interrupted")
            .unwrap();

        let retry = DownloadProvider {
            interrupted: None,
            requests: Mutex::default(),
        };
        let mut counts = Vec::new();
        let summary = initial_pull_with_progress(&root, &retry, |progress| {
            if progress.phase == SyncProgressPhase::Pulling {
                counts.push(progress.current);
            }
        })
        .unwrap();
        assert_eq!(counts, [1, 2, 3]);
        assert_eq!(summary.pulled, 3);
        assert_eq!(
            retry.requests.into_inner().unwrap(),
            BTreeSet::from(["pages/B.md".to_owned(), "pages/C.md".to_owned()])
        );
        assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"v1");
        assert_eq!(fs::read(root.join("pages/C.md")).unwrap(), b"v2");
        assert!(!initial_pull_pending(&root));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn initial_pull_halves_sixteen_requests_down_to_one_under_server_pressure() {
        struct GatedDownloads(mpsc::Sender<(String, mpsc::Sender<Option<PullRetry>>)>);

        impl SyncProvider for GatedDownloads {
            fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
                Ok(('A'..='Q')
                    .map(|name| RemoteFileMeta {
                        path: format!("pages/{name}.md"),
                        remote_version: "listed".to_owned(),
                        size: 0,
                        updated_at: None,
                    })
                    .collect())
            }

            fn pull(&self, path: &str) -> SyncResult<RemoteFileBlob> {
                let (release, gate) = mpsc::channel();
                self.0.send((path.to_owned(), release)).unwrap();
                if let Some(retry) = gate.recv_timeout(Duration::from_secs(5)).unwrap() {
                    let mut error = SyncError::new("temporary download failure");
                    error.pull_retry = Some(retry);
                    return Err(error);
                }
                Ok(RemoteFileBlob {
                    meta: RemoteFileMeta {
                        path: path.to_owned(),
                        remote_version: "downloaded".to_owned(),
                        size: path.len() as u64,
                        updated_at: None,
                    },
                    content: path.as_bytes().to_vec(),
                })
            }

            fn push(&self, _request: PushFileRequest) -> SyncResult<PushResult> {
                panic!("initial pull does not upload");
            }

            fn delete(&self, _request: DeleteFileRequest) -> SyncResult<PushResult> {
                panic!("initial pull does not delete remote files");
            }
        }

        let root = conflict_test_workspace("initial-pull-concurrency", b"old", None);
        fs::write(root.join("pages/Local.md"), b"local only").unwrap();
        let (summary, progress) = std::thread::scope(|threads| {
            let (started, requests) = mpsc::channel();
            let workspace = &root;
            let pull = threads.spawn(move || {
                let mut progress = Vec::new();
                let summary =
                    initial_pull_with_progress(workspace, &GatedDownloads(started), |event| {
                        progress.push(event);
                    })
                    .unwrap();
                (summary, progress)
            });

            for (limit, rate_limited) in [(16, true), (8, false), (4, true), (2, true)] {
                let releases = (0..limit)
                    .map(|_| requests.recv_timeout(Duration::from_secs(5)).unwrap())
                    .collect::<Vec<_>>();
                assert!(matches!(
                    requests.recv_timeout(Duration::from_millis(50)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ));
                for (_, release) in releases {
                    release
                        .send(Some(PullRetry {
                            rate_limited,
                            after: Some(Duration::ZERO),
                        }))
                        .unwrap();
                }
            }
            let mut downloaded = BTreeSet::new();
            for _ in 0..17 {
                let (path, release) = requests.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(downloaded.insert(path), "successes should never be retried");
                assert!(matches!(
                    requests.recv_timeout(Duration::from_millis(20)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ));
                release.send(None).unwrap();
            }
            pull.join().unwrap()
        });

        assert_eq!(summary.pulled, 17);
        assert!(progress.iter().all(|event| {
            event.operation == SyncProgressOperation::InitialPull && event.show_count
        }));
        assert_eq!(progress.first().unwrap().phase, SyncProgressPhase::Listing);
        assert_eq!(
            progress.last().unwrap().phase,
            SyncProgressPhase::Finalizing
        );
        let counts = progress
            .iter()
            .filter(|event| event.phase == SyncProgressPhase::Pulling)
            .map(|event| event.current)
            .collect::<Vec<_>>();
        assert!(counts.into_iter().eq(0..=17));
        assert!(!root.join("pages/Local.md").exists());
        let state = read_sync_state(&root).unwrap();
        for name in 'A'..='Q' {
            let path = format!("pages/{name}.md");
            assert_eq!(fs::read(root.join(&path)).unwrap(), path.as_bytes());
            assert_eq!(
                state.files[&path].remote_version.as_deref(),
                Some("downloaded")
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn initial_pull_recovers_from_transient_and_persistent_http_500() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;

        for failures in [1, MAX_INITIAL_PULL_RETRIES + 1] {
            let interrupted = failures > MAX_INITIAL_PULL_RETRIES;
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let provider = HttpSyncProvider::new_workspace_with_auth_timeout(
                format!("http://{}", listener.local_addr().unwrap()),
                "workspace-1",
                None,
                Duration::from_secs(3),
            )
            .unwrap();
            let root =
                conflict_test_workspace(&format!("initial-pull-http-500-{failures}"), b"old", None);
            let previous_state = read_sync_state(&root).unwrap();
            std::thread::scope(|threads| {
                let server = threads.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut remaining_failures = failures;
                let mut paths = Vec::new();
                for _ in 0..3 + failures + u32::from(interrupted) {
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                            {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(error) => panic!("test server did not receive a request: {error}"),
                        }
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut reader = BufReader::new(&mut stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line.split_ascii_whitespace().nth(1).unwrap().to_owned();
                    while !line.trim().is_empty() {
                        line.clear();
                        reader.read_line(&mut line).unwrap();
                    }
                    let (status, headers, body) = if path.ends_with("/files") {
                        ("200 OK", "Content-Type: application/json\r\n", r#"[{"path":"pages/A.md","remote_version":"v1","size":1},{"path":"pages/B.md","remote_version":"v1","size":1}]"#)
                    } else if path.ends_with("/B.md") && remaining_failures > 0 {
                        remaining_failures -= 1;
                        ("500 Internal Server Error", "X-Request-Id: test-request-500\r\nRetry-After: 0\r\n", "")
                    } else {
                        ("200 OK", "X-Uniseq-Remote-Version: v1\r\n", "a")
                    };
                    write!(stream, "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    paths.push(path);
                }
                paths
            });
                let result = initial_pull_with_progress(&root, &provider, |_| {});
                let summary = if interrupted {
                    let error = result.unwrap_err();
                    assert!(error.message().contains("500 Internal Server Error"));
                    assert!(error.message().contains("test-request-500"));
                    assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"a");
                    assert!(!root.join("pages/B.md").exists());
                    assert_eq!(read_sync_state(&root).unwrap(), previous_state);
                    assert!(initial_pull_pending(&root));

                    let mut progress = Vec::new();
                    let summary =
                        initial_pull_with_progress(&root, &provider, |event| progress.push(event))
                            .unwrap();
                    let pulling: Vec<_> = progress
                        .iter()
                        .filter(|event| event.phase == SyncProgressPhase::Pulling)
                        .map(|event| event.current)
                        .collect();
                    assert_eq!(pulling, [1, 2]);
                    summary
                } else {
                    result.unwrap()
                };
                assert_eq!(summary.pulled, 2);
                assert_eq!(read_sync_state(&root).unwrap().files.len(), 2);
                assert!(!initial_pull_pending(&root));
                let paths = server.join().unwrap();
                assert_eq!(
                    paths.iter().filter(|path| path.ends_with("/A.md")).count(),
                    1
                );
                assert_eq!(
                    paths.iter().filter(|path| path.ends_with("/B.md")).count(),
                    (failures + 1) as usize
                );
            });
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn pull_retry_after_accepts_seconds_and_http_date() {
        use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("10"));
        let now = UNIX_EPOCH + Duration::from_secs(784_111_777);
        assert_eq!(
            retry_after_delay(&headers, now),
            Some(Duration::from_secs(10))
        );
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Sun, 06 Nov 1994 08:49:47 GMT"),
        );
        assert_eq!(
            retry_after_delay(&headers, now),
            Some(Duration::from_secs(10))
        );
    }

    #[test]
    fn general_sync_limits_parallel_requests_and_saves_successes_after_an_error() {
        struct GatedProvider {
            started: mpsc::Sender<(String, mpsc::Sender<()>)>,
        }

        impl SyncProvider for GatedProvider {
            fn list(&self) -> SyncResult<Vec<RemoteFileMeta>> {
                Ok(Vec::new())
            }

            fn pull(&self, _path: &str) -> SyncResult<RemoteFileBlob> {
                panic!("local additions do not need a download");
            }

            fn push(&self, request: PushFileRequest) -> SyncResult<PushResult> {
                let (release, gate) = mpsc::channel();
                self.started.send((request.path.clone(), release)).unwrap();
                gate.recv_timeout(Duration::from_secs(5))
                    .expect("test releases the request");
                if request.path == "pages/F.md" {
                    return Err(SyncError::new("upload failed"));
                }
                Ok(PushResult::Accepted {
                    remote_version: "uploaded".to_owned(),
                    updated_at: None,
                })
            }

            fn delete(&self, _request: DeleteFileRequest) -> SyncResult<PushResult> {
                panic!("local additions do not need a deletion");
            }
        }

        let root = conflict_test_workspace("general-sync-concurrency", b"local", None);
        for name in ['B', 'C', 'D', 'E', 'F', 'G'] {
            fs::write(root.join(format!("pages/{name}.md")), b"local").unwrap();
        }

        std::thread::scope(|threads| {
            let (started, requests) = mpsc::channel();
            let workspace = &root;
            let sync = threads.spawn(move || {
                sync_once_with_progress(workspace, &GatedProvider { started }, |_| {})
            });

            let receive_requests = |count| {
                (0..count)
                    .map(|_| requests.recv_timeout(Duration::from_secs(5)).unwrap())
                    .collect::<Vec<_>>()
            };
            let first = receive_requests(4);
            assert!(matches!(
                requests.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            for (_, release) in first {
                release.send(()).unwrap();
            }

            let last = receive_requests(3);
            for (_, release) in last {
                release.send(()).unwrap();
            }
            assert_eq!(sync.join().unwrap().unwrap_err().message(), "upload failed");
        });

        let state = read_sync_state(&root).unwrap();
        assert_eq!(state.files.len(), 6);
        assert!(!state.files.contains_key("pages/F.md"));
        assert!(
            state
                .files
                .values()
                .all(|file| { file.remote_version.as_deref() == Some("uploaded") })
        );
        assert!(state.last_synced_at.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn identical_changes_and_existing_files_without_history_reconcile_without_writes() {
        for (name, previous) in [
            ("identical-edits", Some(b"old".as_slice())),
            ("identical-no-history", None),
        ] {
            let root = conflict_test_workspace(name, b"same\r\n", previous);
            let provider = FileProvider {
                content: b"same\r\n".to_vec(),
                listed_version: "v2".to_owned(),
                pulled_version: "v3".to_owned(),
                fail_pull: false,
                push_calls: Default::default(),
            };
            let summary = sync_once_with_progress(&root, &provider, |_| {}).unwrap();
            assert!(summary.conflicts.is_empty());
            assert_eq!((summary.pushed, summary.pulled), (0, 0));
            assert_eq!(provider.push_calls.load(Ordering::SeqCst), 0);
            let state = read_sync_state(&root).unwrap();
            assert_eq!(
                state.files["pages/A.md"].remote_version.as_deref(),
                Some("v3")
            );
            assert_eq!(
                state.files["pages/A.md"].local_hash,
                hash_bytes(b"same\r\n")
            );
            assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"same\r\n");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn differing_content_including_whitespace_remains_a_conflict() {
        for (name, local, remote) in [
            ("different-words", b"local".as_slice(), b"remote".as_slice()),
            ("different-newlines", b"same\r\n", b"same\n"),
            ("different-spaces", b"same  \n", b"same\n"),
            ("different-final-newline", b"same\n", b"same"),
        ] {
            let root = conflict_test_workspace(name, local, Some(b"old"));
            let provider = FileProvider {
                content: remote.to_vec(),
                listed_version: "v2".to_owned(),
                pulled_version: "v3".to_owned(),
                fail_pull: false,
                push_calls: Default::default(),
            };
            let summary = sync_once_with_progress(&root, &provider, |_| {}).unwrap();
            assert_eq!(summary.conflicts.len(), 1);
            assert_eq!(summary.conflicts[0].remote_version.as_deref(), Some("v3"));
            assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), local);
            assert_eq!(provider.push_calls.load(Ordering::SeqCst), 0);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn rejected_upload_reconciles_identical_content_but_preserves_different_content() {
        for (name, remote, expected_conflicts) in [
            ("rejected-identical", b"same".as_slice(), 0),
            ("rejected-different", b"other".as_slice(), 1),
        ] {
            let root = conflict_test_workspace(name, b"same", Some(b"old"));
            let provider = FileProvider {
                content: remote.to_vec(),
                listed_version: "v1".to_owned(),
                pulled_version: "v2".to_owned(),
                fail_pull: false,
                push_calls: Default::default(),
            };
            let summary = sync_once_with_progress(&root, &provider, |_| {}).unwrap();
            assert_eq!(summary.conflicts.len(), expected_conflicts);
            assert_eq!(summary.pushed, 0);
            assert_eq!(provider.push_calls.load(Ordering::SeqCst), 1);
            assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"same");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn failed_comparison_preserves_sync_state_and_local_content() {
        let root = conflict_test_workspace("failed-comparison", b"same", Some(b"old"));
        let before = read_sync_state(&root).unwrap();
        let provider = FileProvider {
            content: b"same".to_vec(),
            listed_version: "v2".to_owned(),
            pulled_version: "v2".to_owned(),
            fail_pull: true,
            push_calls: Default::default(),
        };
        assert!(sync_once_with_progress(&root, &provider, |_| {}).is_err());
        assert_eq!(read_sync_state(&root).unwrap(), before);
        assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"same");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn download_records_the_version_actually_pulled() {
        for (name, missing) in [("download-version", false), ("download-new-file", true)] {
            let root = conflict_test_workspace(name, b"old", Some(b"old"));
            if missing {
                fs::remove_file(root.join("pages/A.md")).unwrap();
                write_sync_state(&root, &SyncState::default()).unwrap();
            }
            let provider = FileProvider {
                content: b"new".to_vec(),
                listed_version: "v2".to_owned(),
                pulled_version: "v3".to_owned(),
                fail_pull: false,
                push_calls: Default::default(),
            };
            let summary = sync_once_with_progress(&root, &provider, |_| {}).unwrap();
            assert_eq!(summary.pulled, 1);
            assert!(summary.conflicts.is_empty());
            assert_eq!(
                read_sync_state(&root).unwrap().files["pages/A.md"]
                    .remote_version
                    .as_deref(),
                Some("v3")
            );
            assert_eq!(fs::read(root.join("pages/A.md")).unwrap(), b"new");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn periodic_download_does_not_overwrite_a_local_edit_made_after_comparison() {
        let root = conflict_test_workspace("download-local-edit", b"old", Some(b"old"));
        let provider = FileProvider {
            content: b"remote edit".to_vec(),
            listed_version: "v2".to_owned(),
            pulled_version: "v2".to_owned(),
            fail_pull: false,
            push_calls: Default::default(),
        };
        let path = root.join("pages/A.md");
        let summary = sync_workspace_files(
            &root,
            &provider,
            None,
            None,
            SyncScope::General,
            |progress| {
                if progress.phase == SyncProgressPhase::Pulling {
                    fs::write(&path, b"new local edit").unwrap();
                }
            },
        )
        .unwrap();
        assert_eq!(summary.pulled, 0);
        assert!(summary.deferred);
        assert_eq!(fs::read(&path).unwrap(), b"new local edit");
        assert_eq!(
            read_sync_state(&root).unwrap().files["pages/A.md"]
                .remote_version
                .as_deref(),
            Some("v1")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn file_comparison_observes_edits_made_after_listing() {
        let root = conflict_test_workspace("edit-after-listing", b"old", Some(b"old"));
        let provider = FileProvider {
            content: b"old".to_vec(),
            listed_version: "v1".to_owned(),
            pulled_version: "v1".to_owned(),
            fail_pull: false,
            push_calls: Default::default(),
        };
        let path = root.join("pages/A.md");
        sync_once_with_progress(&root, &provider, |progress| {
            if progress.phase == SyncProgressPhase::Comparing && progress.current == 0 {
                fs::write(&path, b"new local edit").unwrap();
            }
        })
        .unwrap();
        assert_eq!(provider.push_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fs::read(&path).unwrap(), b"new local edit");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_deletion_conflicts_with_a_local_edit_until_resolved() {
        let root = conflict_test_workspace("delete-with-local-edit", b"local edit", Some(b"old"));
        let provider = MockProvider {
            list_result: Ok(Vec::new()),
        };
        let summary = sync_once_with_progress(&root, &provider, |_| {}).unwrap();
        let path = "pages/A.md";
        assert_eq!(summary.deleted_local, 0);
        assert_eq!(summary.conflicts.len(), 1);
        assert_eq!(
            conflict_detail(&root, &provider, path)
                .unwrap()
                .remote_version,
            None
        );
        assert_eq!(fs::read(root.join(path)).unwrap(), b"local edit");

        let summary = resolve_conflict(
            &root,
            &provider,
            path,
            SyncConflictResolution::UseRemote,
            None,
        )
        .unwrap();
        assert_eq!(summary.deleted_local, 1);
        assert!(summary.conflicts.is_empty());
        assert!(!root.join(path).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_conflict_clears_when_both_sides_return_to_the_synced_state() {
        let root = conflict_test_workspace("stale-conflict", b"old", Some(b"old"));
        let provider = FileProvider {
            content: b"old".to_vec(),
            listed_version: "v1".to_owned(),
            pulled_version: "v1".to_owned(),
            // Neither side changed, so no download should be needed.
            fail_pull: true,
            push_calls: Default::default(),
        };
        let summary = sync_once_with_progress(&root, &provider, |_| {}).unwrap();
        assert!(summary.conflicts.is_empty());
        assert_eq!((summary.pushed, summary.pulled), (0, 0));
        assert_eq!(provider.push_calls.load(Ordering::SeqCst), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_paths_reject_parent_segments() {
        assert!(path_from_remote("pages/A.md").is_ok());
        assert!(path_from_remote("../pages/A.md").is_err());
        assert!(path_from_remote("pages/../A.md").is_err());
        assert!(path_from_remote("pages\\A.md").is_err());
    }

    #[test]
    fn local_scan_skips_sync_state_and_transaction_files() {
        let root = test_root("uniseq-sync-test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pages")).unwrap();
        fs::create_dir_all(root.join("uniseq")).unwrap();
        fs::create_dir_all(root.join(".uniseq-page-transaction")).unwrap();
        fs::write(root.join("pages").join("A.md"), "a").unwrap();
        fs::write(root.join(super::super::SCRATCHPAD_PATH), "quick note").unwrap();
        fs::write(root.join("uniseq").join("sync-config.json"), "{}").unwrap();
        fs::write(root.join("uniseq").join("sync-auth.json"), "{}").unwrap();
        fs::write(root.join("uniseq").join("sync-state.json"), "{}").unwrap();
        fs::write(
            root.join(".uniseq-page-transaction").join("manifest.json"),
            "{}",
        )
        .unwrap();

        let files = scan_local_files(&root).unwrap();

        assert!(files.contains_key("pages/A.md"));
        assert!(files.contains_key(super::super::SCRATCHPAD_PATH));
        assert!(!files.contains_key("uniseq/sync-config.json"));
        assert!(!files.contains_key("uniseq/sync-auth.json"));
        assert!(!files.contains_key("uniseq/sync-state.json"));
        assert!(!files.contains_key(".uniseq-page-transaction/manifest.json"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn local_scan_reports_progress_while_hashing_files() {
        let root = test_root("uniseq-sync-progress");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pages")).unwrap();
        fs::write(root.join("pages").join("A.md"), "a").unwrap();
        fs::write(root.join("pages").join("B.md"), "b").unwrap();

        let mut ticks = Vec::new();
        let files = scan_local_files_with_progress(&root, |current, total, path| {
            ticks.push((current, total, path.map(str::to_owned)));
        })
        .unwrap();

        assert_eq!(files.len(), 2);
        assert_eq!(ticks.first(), Some(&(0, 2, None)));
        assert_eq!(ticks.last(), Some(&(2, 2, Some("pages/B.md".to_owned()))));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn disconnect_deleted_remote_clears_stale_sync_metadata() {
        let root = test_root("uniseq-sync-disconnect-missing");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pages")).unwrap();
        write_sync_config(
            &root,
            &SyncConfig::new_with_auth(
                SyncProviderKind::Uniseq,
                "https://sync.example.com/demo".to_owned(),
                "workspace-1".to_owned(),
                "Workspace 1".to_owned(),
                SyncAuthConfig {
                    kind: SyncAuthKind::Bearer,
                },
            ),
        )
        .unwrap();
        write_sync_auth_secrets(
            &root,
            &SyncAuthSecrets {
                bearer_token: Some("token".to_owned()),
                refresh_token: Some("refresh".to_owned()),
                supabase_publishable_key: Some("key".to_owned()),
            },
        )
        .unwrap();
        write_sync_state(
            &root,
            &SyncState {
                files: BTreeMap::new(),
                conflicts: BTreeMap::new(),
                last_synced_at: Some(42),
                last_error: None,
            },
        )
        .unwrap();

        let disconnected = disconnect_deleted_remote_with_provider(
            &root,
            &MockProvider {
                list_result: Err(SyncError::new_remote_missing("remote workspace not found")),
            },
        )
        .unwrap();

        assert!(disconnected);
        assert!(read_sync_config(&root).unwrap().is_none());
        assert_eq!(
            read_sync_auth_secrets(&root).unwrap(),
            SyncAuthSecrets::default()
        );
        assert_eq!(read_sync_state(&root).unwrap(), SyncState::default());
        assert_eq!(sync_status(&root).unwrap().kind, SyncStatusKind::Off);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn disconnect_deleted_remote_ignores_transient_sync_errors() {
        let root = test_root("uniseq-sync-disconnect-network");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pages")).unwrap();
        let config = SyncConfig::new_with_auth(
            SyncProviderKind::Uniseq,
            "https://sync.example.com/demo".to_owned(),
            "workspace-1".to_owned(),
            "Workspace 1".to_owned(),
            SyncAuthConfig::default(),
        );
        write_sync_config(&root, &config).unwrap();

        let disconnected = disconnect_deleted_remote_with_provider(
            &root,
            &MockProvider {
                list_result: Err(SyncError::new("network timeout")),
            },
        )
        .unwrap();

        assert!(!disconnected);
        assert_eq!(read_sync_config(&root).unwrap(), Some(config));

        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod ai_tests;
