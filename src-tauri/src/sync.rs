use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::Hasher;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager};
use uniseq_backend::PageId;

use serde::{Deserialize, Serialize};

const UNISEQ_DIR: &str = "uniseq";
pub const SYNC_CONFIG_FILE_NAME: &str = "sync-config.json";
pub const SYNC_AUTH_FILE_NAME: &str = "sync-auth.json";
const SYNC_STATE_FILE_NAME: &str = "sync-state.json";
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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SyncConflictDetail {
    pub path: String,
    pub local_content: String,
    pub remote_content: String,
    pub remote_version: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictResolution {
    UseLocal,
    UseRemote,
}

#[derive(Debug, Clone)]
pub struct SyncError {
    message: String,
    pub auth_expired: bool,
    pub remote_missing: bool,
    file_missing: bool,
}

type SyncResult<T> = Result<T, SyncError>;

pub trait SyncProvider {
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
        }
    }

    pub fn new_auth_expired(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            auth_expired: true,
            remote_missing: false,
            file_missing: false,
        }
    }

    pub fn new_remote_missing(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            auth_expired: false,
            remote_missing: true,
            file_missing: false,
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
        Self::new(value.to_string())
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
            return Err(SyncError::new(format!(
                "remote pull failed for '{path}' with status {}",
                response.status()
            )));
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
    Ok(())
}

pub fn initial_pull_with_progress<F>(
    root: &Path,
    provider: &dyn SyncProvider,
    mut progress: F,
) -> SyncResult<SyncRunSummary>
where
    F: FnMut(SyncProgress),
{
    fs::create_dir_all(root)?;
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
    let total = remote_files.len();
    progress(SyncProgress {
        show_count: true,
        operation: SyncProgressOperation::InitialPull,
        phase: SyncProgressPhase::Pulling,
        current: 0,
        total,
        path: None,
        detail: Some(format!("Downloading {total} remote files")),
    });
    for (index, meta) in remote_files.iter().enumerate() {
        let blob = provider.pull(&meta.path)?;
        write_workspace_file(root, &meta.path, &blob.content)?;
        progress(SyncProgress {
            show_count: true,
            operation: SyncProgressOperation::InitialPull,
            phase: SyncProgressPhase::Pulling,
            current: index + 1,
            total,
            path: Some(meta.path.clone()),
            detail: Some(format!("Downloaded {} of {total} files", index + 1)),
        });
    }
    let remote_paths = remote_files
        .iter()
        .map(|meta| meta.path.clone())
        .collect::<BTreeSet<_>>();
    for local_path in scan_local_files(root)?.into_keys() {
        if !remote_paths.contains(&local_path) {
            remove_workspace_file(root, &local_path)?;
        }
    }
    let local_files = scan_local_files(root)?;
    let now = now_unix_secs();
    let mut state = SyncState::default();
    for meta in remote_files {
        if let Some(local) = local_files.get(&meta.path) {
            state.files.insert(
                meta.path.clone(),
                SyncFileState {
                    remote_version: Some(meta.remote_version),
                    local_hash: local.hash.clone(),
                    size: local.size,
                    last_synced_at: now,
                },
            );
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
    Ok(SyncRunSummary {
        deferred: false,
        pushed: 0,
        pulled: state.files.len(),
        deleted_local: 0,
        deleted_remote: 0,
        conflicts: Vec::new(),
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
    let mut pushed = 0;
    let mut pulled = 0;
    let mut deleted_local = 0;
    let mut deleted_remote = 0;
    let mut deferred = false;
    let mut completed = 0;
    let mut show_count = false;
    let saved_state = state.clone();

    let file_result = (|| -> SyncResult<()> {
        for path in all_paths {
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
                    deferred = true;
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
            let previous = state.files.get(&path).cloned();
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

            let operation = match (&local, remote, &previous, local_changed, remote_changed) {
                (Some(_), None, _, true, false) | (Some(_), Some(_), _, true, false) => {
                    Some((SyncProgressPhase::Pushing, "Uploading"))
                }
                (Some(_), Some(_), _, false, true) | (None, Some(_), _, false, true) => {
                    Some((SyncProgressPhase::Pulling, "Downloading"))
                }
                (Some(_), Some(_), _, true, true) => {
                    Some((SyncProgressPhase::Pulling, "Checking conflict for"))
                }
                (None, Some(_), Some(_), true, false) => {
                    Some((SyncProgressPhase::DeletingRemote, "Removing remote"))
                }
                (Some(_), None, Some(_), false, true) => {
                    Some((SyncProgressPhase::DeletingLocal, "Removing local"))
                }
                _ => None,
            };
            let file_work = operation.is_some();
            let unchanged = !local_changed && !remote_changed;
            let already_deleted = local.is_none() && remote.is_none();
            if let Some((phase, verb)) = operation {
                show_count = true;
                progress(SyncProgress {
                    show_count,
                    operation: SyncProgressOperation::Sync,
                    phase,
                    current: completed,
                    total,
                    path: Some(path.clone()),
                    detail: Some(format!("{verb} {}", path)),
                });
            }

            match (
                local,
                remote,
                previous.as_ref(),
                local_changed,
                remote_changed,
            ) {
                (Some(local), _, _, true, false) => {
                    let result = provider.push(PushFileRequest {
                        path: path.clone(),
                        content: local_bytes
                            .expect("changed local file was read before comparison"),
                        base_remote_version: base.map(str::to_owned),
                    });
                    match result {
                        Err(error) if scoped && base.is_some() && error.file_missing => {
                            insert_conflict(&mut state, &path, Some(local.hash), None);
                        }
                        Err(error) => return Err(error),
                        Ok(PushResult::Accepted { remote_version, .. }) => {
                            pushed += 1;
                            state.conflicts.remove(&path);
                            state.files.insert(
                                path.clone(),
                                synced_state(Some(remote_version), &local, now),
                            );
                        }
                        Ok(PushResult::Conflict { .. }) => {
                            reconcile_file_conflict(root, provider, &mut state, &path, now, app)?;
                        }
                    }
                }
                (local, remote, _previous, false, true) => {
                    let blob = remote.map(|_| provider.pull(&path)).transpose()?;
                    if !apply_remote_file(
                        root,
                        &path,
                        local.as_ref(),
                        blob.as_ref().map(|blob| blob.content.as_slice()),
                        app,
                        cancelled,
                    )? {
                        deferred = true;
                        continue;
                    }
                    state.conflicts.remove(&path);
                    if let Some(blob) = blob {
                        let updated = LocalFileMeta::from_bytes(&blob.content);
                        pulled += 1;
                        state.files.insert(
                            path.clone(),
                            synced_state(Some(blob.meta.remote_version), &updated, now),
                        );
                    } else {
                        deleted_local += 1;
                        state.files.remove(&path);
                    }
                }
                (Some(_local), Some(_remote), _previous, true, true) => {
                    reconcile_file_conflict(root, provider, &mut state, &path, now, app)?;
                }
                (None, Some(remote), Some(_previous), true, false) => {
                    let result = provider.delete(DeleteFileRequest {
                        path: path.clone(),
                        base_remote_version: Some(remote.to_owned()),
                    });
                    match result {
                        Err(error) => return Err(error),
                        Ok(PushResult::Accepted { .. }) => {
                            deleted_remote += 1;
                            state.conflicts.remove(&path);
                            state.files.remove(&path);
                        }
                        Ok(PushResult::Conflict { current }) => {
                            insert_conflict(&mut state, &path, None, Some(current.remote_version));
                        }
                    }
                }
                (Some(local), None, Some(_previous), true, true) => {
                    insert_conflict(&mut state, &path, Some(local.hash), None);
                }
                (Some(local), Some(remote), _previous, false, false) if !scoped => {
                    state.conflicts.remove(&path);
                    state.files.insert(
                        path.clone(),
                        synced_state(Some(remote.to_owned()), &local, now),
                    );
                }
                (None, None, Some(_previous), true, true)
                | (None, None, Some(_previous), true, false) => {
                    state.conflicts.remove(&path);
                    state.files.remove(&path);
                }
                _ => {}
            }

            if file_work || unchanged || already_deleted {
                completed += 1;
            }
            progress(SyncProgress {
                show_count,
                operation: SyncProgressOperation::Sync,
                phase: SyncProgressPhase::Comparing,
                current: completed,
                total,
                path: Some(path.clone()),
                detail: Some(format!("Processed {completed} of {total} files")),
            });
        }
        Ok(())
    })();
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
    let local_content = match fs::read(root.join(path_from_remote(path)?)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).to_string(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let remote_content = if conflict.remote_version.is_some() {
        String::from_utf8_lossy(&provider.pull(path)?.content).to_string()
    } else {
        String::new()
    };
    Ok(SyncConflictDetail {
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
) -> SyncResult<SyncRunSummary> {
    let mut state = read_sync_state(root)?;
    let conflict = state
        .conflicts
        .get(path)
        .cloned()
        .ok_or_else(|| SyncError::new("sync conflict not found"))?;
    let now = now_unix_secs();
    let using_remote = matches!(resolution, SyncConflictResolution::UseRemote);
    let deleting_local = using_remote && conflict.remote_version.is_none();

    match resolution {
        SyncConflictResolution::UseLocal => {
            let relative_path = path_from_remote(path)?;
            let content = fs::read(root.join(&relative_path))?;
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
        SyncConflictResolution::UseRemote => {
            let blob = provider.pull(path)?;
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
        pushed: usize::from(matches!(resolution, SyncConflictResolution::UseLocal)),
        pulled: usize::from(using_remote && !deleting_local),
        deleted_local: usize::from(deleting_local),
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

fn scan_local_files(root: &Path) -> SyncResult<BTreeMap<String, LocalFileMeta>> {
    scan_local_files_with_progress(root, |_, _, _| {})
}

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
    if scratchpad && let Some(app) = app {
        let _ = app.emit("scratchpad-changed", super::workspace_path_to_string(root));
    }
    Ok(true)
}

fn should_skip_path(relative: &Path) -> bool {
    let mut components = relative.components();
    let first = components.next().and_then(component_name);
    if first == Some(PAGE_TRANSACTION_DIR_NAME) {
        return true;
    }
    if first == Some(UNISEQ_DIR) {
        let second = components.next().and_then(component_name);
        if matches!(
            second,
            Some(SYNC_CONFIG_FILE_NAME | SYNC_AUTH_FILE_NAME | SYNC_STATE_FILE_NAME)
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
    let absolute = root.join(relative);
    if let Some(parent) = absolute.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(absolute, content)?;
    Ok(())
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
    provider: &dyn SyncProvider,
    state: &mut SyncState,
    path: &str,
    now: u64,
    app: Option<&AppHandle>,
) -> SyncResult<()> {
    let remote = provider.pull(path)?;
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
        let result = do_background_sync(&root, &app, &cancelled, scope, |progress| {
            let _ = app.emit(super::SYNC_PROGRESS_EVENT, &progress);
        });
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

        let summary =
            resolve_conflict(&root, &provider, path, SyncConflictResolution::UseRemote).unwrap();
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
