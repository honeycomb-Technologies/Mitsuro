//! Async HTTP + SSE worker bridging `mitsuro-server` and Rune's `AppHandle`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures::StreamExt;
use mitsuro_protocol::{
    build_pairing_uri, CreateProjectRequest, EnqueueInputRequest, PairedDeviceDto,
    PairingInvitationDto, PairingOverviewDto, ProjectListResponse, QrMatrix,
    QueuedInputListResponse, SyncServerMessage, ThreadSearchResponse, ThreadTaskDto,
    ThreadTaskListResponse,
};
use mitsuro_ui::{
    draft_key_for_context, ArtifactDetailView, ArtifactSummaryView, BrowseDirEntry, BrowserTabView,
    ChatTurn, ChildAgentStatus, ChildAgentView, CitationView, ConnectionStatus, GitBranchView,
    GitChangedFileView, GitDiffScopeUi, GitFileDiffView, GitStatusView, GitWorktreeView,
    McpServerView, MemorySummaryView, MitsuroUiState, ModelOption, NoticeTone, PendingApprovalView,
    PendingInteractionUi, PermissionModeUi, PlanTaskPreviewUi, PreviewPortView, ProcessSummaryView,
    ProviderStatusView, QuestionItemUi, QuestionOptionUi, RecoveryNoticeView, ScheduleSummary,
    ServerAccessView, SkillSummaryView, ThinkingLevelUi, ThreadSummary, ToolCallStatus,
    ToolCallView, ToolFamily, UiCommand, WorkModeUi,
};
use rune::{AppHandle, TextEdit};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex};

use crate::artifact_server::ArtifactHttpServer;
use crate::browser_stream::{ActiveInputChannels, BrowserInputMsg, BrowserStreamManager};
use crate::projection::{
    apply_unwrapped_result_to_tool, extract_citations_from_value, extract_message_markdown,
    messages_to_turns, parse_child_completion_text, parse_compaction_boundary_text,
    parse_process_completion_text, parse_tool_arguments, sanitize_terminal_text,
    settle_background_agent_turn, settle_background_process_turn, unwrap_tool_result, WireMessage,
    MAX_TOOL_OUTPUT_BYTES,
};
use crate::server::{
    is_local_url, is_server_version_older, resolve_or_autostart_server, restart_local_server,
};
use crate::sync_client::{spawn_sync_client, SyncCommand};
use crate::terminal_host::{open_external_ghostty, TerminalHostManager};
use crate::webview_host::{NativeWebViewController, WebViewIpcCommand};

#[derive(Debug, Deserialize)]
struct WireSession {
    id: String,
    title: String,
    #[serde(default)]
    agent_state: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    project_dir: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    model_key: Option<Value>,
    #[serde(default)]
    token_count: Option<usize>,
    #[serde(default)]
    permission_mode: Option<String>,
    #[serde(default)]
    parent_session_id: Option<String>,
    #[serde(default)]
    is_pinch: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct WireChildAgent {
    child_session_id: String,
    #[serde(default)]
    parent_session_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    task: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    background: bool,
    #[serde(default)]
    worktree: bool,
    #[serde(default)]
    status: String,
    #[serde(default)]
    current_tool: Option<String>,
    #[serde(default)]
    tool_calls: usize,
    #[serde(default)]
    tokens_used: usize,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    started_at_ms: Option<u64>,
    #[serde(default)]
    updated_at: String,
}

impl WireChildAgent {
    fn into_view(self, fallback_parent: &str) -> ChildAgentView {
        ChildAgentView {
            child_session_id: self.child_session_id,
            parent_session_id: if self.parent_session_id.is_empty() {
                fallback_parent.to_string()
            } else {
                self.parent_session_id
            },
            title: self.title,
            task: self.task,
            mode: if self.mode.is_empty() {
                "write".to_string()
            } else {
                self.mode
            },
            model: if self.model.is_empty() {
                "inherit".to_string()
            } else {
                self.model
            },
            background: self.background,
            worktree: self.worktree,
            status: ChildAgentStatus::from_wire(&self.status),
            current_tool: self.current_tool,
            tool_calls: self.tool_calls,
            tokens_used: self.tokens_used,
            stop_reason: self.stop_reason,
            summary: self.summary,
            started_at_ms: self.started_at_ms,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
struct WireBrowseEntry {
    name: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct WireBrowseResponse {
    current: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    directories: Vec<WireBrowseEntry>,
}

#[derive(Debug, Deserialize)]
struct WireSessionWithMessages {
    session: WireSession,
    #[serde(default)]
    messages: Vec<WireMessage>,
}

#[derive(Debug, Deserialize)]
struct WireSessionState {
    #[serde(default)]
    agent_state: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    permission_mode: Option<String>,
    #[serde(default)]
    recovery: Option<Value>,
    #[serde(default)]
    pending_interactions: Vec<Value>,
    #[serde(default)]
    live_partial_assistant: Option<Value>,
    #[serde(default)]
    agent_stream_generation: u64,
    #[serde(default)]
    agent_stream_sequence: u64,
}

struct LiveAttachCursor {
    generation: u64,
    sequence: u64,
}

struct HydratedThread {
    working_dir: Option<String>,
    model: Option<String>,
    model_key: Option<Value>,
    work_mode: Option<WorkModeUi>,
    permission_mode: Option<PermissionModeUi>,
    stream_generation: u64,
    stream_sequence: u64,
    attach: Option<LiveAttachCursor>,
}

/// Bounded in-memory LRU snapshot of recently viewed threads so switching back to a thread
/// renders its full transcript and metadata in < 1 ms while background revalidation runs.
#[derive(Clone)]
struct CachedThread {
    working_dir: Option<String>,
    model: Option<String>,
    model_key: Option<Value>,
    saved_perm: Option<String>,
    work_mode: Option<WorkModeUi>,
    permission_mode: Option<PermissionModeUi>,
    token_count: usize,
    turns: Vec<ChatTurn>,
    tasks: Vec<ThreadTaskDto>,
}

struct ThreadCache {
    capacity: usize,
    entries: Vec<(String, CachedThread)>,
}

impl ThreadCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: Vec::with_capacity(capacity.max(1)),
        }
    }

    fn get(&mut self, session_id: &str) -> Option<CachedThread> {
        let pos = self.entries.iter().position(|(id, _)| id == session_id)?;
        let entry = self.entries.remove(pos);
        let cloned = entry.1.clone();
        self.entries.push(entry);
        Some(cloned)
    }

    fn put(&mut self, session_id: String, value: CachedThread) {
        if let Some(pos) = self.entries.iter().position(|(id, _)| id == &session_id) {
            self.entries.remove(pos);
        } else if self.entries.len() >= self.capacity {
            self.entries.remove(0);
        }
        self.entries.push((session_id, value));
    }

    fn remove(&mut self, session_id: &str) {
        self.entries.retain(|(id, _)| id != session_id);
    }
}

enum WorkerEvent {
    ThreadHydrated {
        session_id: String,
        epoch: u64,
        hydrated: HydratedThread,
    },
    SessionBound {
        session_id: String,
    },
    WorkspaceDirChanged {
        path: String,
    },
    RefreshGitNow,
}

/// Abort-safe tracker for whichever session currently owns a local HTTP SSE stream,
/// preventing `/ws/sync` from double-applying tokens emitted on the same stream.
#[derive(Clone, Default)]
struct LocalSseTracker {
    next_token: Arc<AtomicU64>,
    active: Arc<StdMutex<Option<(u64, String)>>>,
}

struct LocalSseGuard {
    token: u64,
    active: Arc<StdMutex<Option<(u64, String)>>>,
}

impl LocalSseTracker {
    fn acquire(&self, session_id: Option<String>) -> LocalSseGuard {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(sid) = session_id {
            if let Ok(mut guard) = self.active.lock() {
                *guard = Some((token, sid));
            }
        }
        LocalSseGuard {
            token,
            active: Arc::clone(&self.active),
        }
    }

    fn is_active_for(&self, session_id: &str) -> bool {
        self.active
            .lock()
            .ok()
            .is_some_and(|guard| guard.as_ref().is_some_and(|(_, sid)| sid == session_id))
    }
}

impl LocalSseGuard {
    fn set_session(&self, session_id: String) {
        if let Ok(mut guard) = self.active.lock() {
            *guard = Some((self.token, session_id));
        }
    }
}

impl Drop for LocalSseGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active.lock() {
            if guard.as_ref().is_some_and(|(tok, _)| *tok == self.token) {
                *guard = None;
            }
        }
    }
}

/// 60 Hz frame-paced coalescer for high-frequency SSE deltas (`text_delta`, `thinking_delta`,
/// `tool_output_delta`). Preserves 0 ms TTFT by flushing immediately whenever ≥ 16 ms has elapsed
/// since the previous flush, and flushes immediately before any structural/terminal event so
/// ordering is 100% preserved.
const SSE_COALESCE_INTERVAL: Duration = Duration::from_millis(16);

#[derive(Default)]
struct SseDeltaBatch {
    text: String,
    thinking: String,
    tool_outputs: Vec<(String, String)>,
}

impl SseDeltaBatch {
    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.thinking.is_empty() && self.tool_outputs.is_empty()
    }

    fn push_event(&mut self, event: &Value) -> bool {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text_delta" => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    self.text.push_str(delta);
                }
                true
            }
            "thinking_delta" => {
                if let Some(delta) = event
                    .get("thinking")
                    .or_else(|| event.get("delta"))
                    .and_then(Value::as_str)
                {
                    self.thinking.push_str(delta);
                }
                true
            }
            "tool_output_delta" => {
                let id = event
                    .get("id")
                    .or_else(|| event.get("tool_call_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    let clean = sanitize_terminal_text(delta);
                    if !clean.is_empty() {
                        if let Some((last_id, last_buf)) = self.tool_outputs.last_mut() {
                            if last_id == id {
                                last_buf.push_str(&clean);
                                return true;
                            }
                        }
                        self.tool_outputs.push((id.to_string(), clean));
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn flush(&mut self, selected: Selected<'_>) {
        if self.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text);
        let thinking = std::mem::take(&mut self.thinking);
        let tool_outputs = std::mem::take(&mut self.tool_outputs);
        selected.update(move |s, _| {
            if !thinking.is_empty() {
                s.push_thinking_delta(&thinking);
            }
            for (id, delta) in tool_outputs {
                s.append_tool_output_delta(&id, &delta, MAX_TOOL_OUTPUT_BYTES);
            }
            if !text.is_empty() {
                s.push_text_delta(&text);
            }
        });
    }
}

#[derive(Debug, Deserialize)]
struct WireSchedule {
    id: String,
    name: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    next_run_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireScheduleList {
    #[serde(default)]
    schedules: Vec<WireSchedule>,
}

#[derive(Debug, Deserialize)]
struct WireModel {
    #[serde(default)]
    key: Option<Value>,
    id: String,
    display_name: String,
    provider: String,
    #[serde(default)]
    provider_id: Option<Value>,
    #[serde(default)]
    context_window: usize,
    #[serde(default)]
    max_output: usize,
    #[serde(default)]
    supports_thinking: bool,
    #[serde(default)]
    reasoning_control: Option<String>,
    #[serde(default)]
    supported_reasoning_levels: Vec<String>,
    #[serde(default)]
    default_reasoning_level: Option<String>,
    #[serde(default)]
    reasoning_is_mandatory: bool,
    #[serde(default)]
    supports_fast_mode: bool,
}

#[derive(Debug, Deserialize)]
struct WireModelsList {
    #[serde(default)]
    models: Vec<WireModel>,
    #[serde(default)]
    default_model: Option<String>,
    #[serde(default)]
    default_model_key: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct WireProviderStatus {
    id: String,
    name: String,
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    has_oauth: bool,
    #[serde(default)]
    supports_oauth: bool,
    #[serde(default)]
    is_local: bool,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    default_base_url: Option<String>,
    #[serde(default)]
    context_window: Option<usize>,
    #[serde(default)]
    has_api_key: bool,
    #[serde(default)]
    discovered_models: Option<usize>,
    #[serde(default)]
    connection_error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireSkill {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct WireMemory {
    id: String,
    #[serde(default)]
    memory_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    content_preview: Option<String>,
    #[serde(default)]
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct WireMemoryList {
    #[serde(default)]
    memories: Vec<WireMemory>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireMcpServer {
    name: String,
    #[serde(default)]
    server_type: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    tool_count: usize,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireGitStatus {
    #[serde(default)]
    in_repo: bool,
    #[serde(default)]
    repo_root: Option<String>,
    #[serde(default)]
    main_repo_root: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    upstream: Option<String>,
    #[serde(default)]
    has_remote: bool,
    #[serde(default)]
    is_unborn_head: bool,
    #[serde(default)]
    is_linked_worktree: bool,
    #[serde(default)]
    pr_number: Option<u64>,
    #[serde(default)]
    ahead: usize,
    #[serde(default)]
    behind: usize,
    #[serde(default)]
    staged: usize,
    #[serde(default)]
    modified: usize,
    #[serde(default)]
    untracked: usize,
    #[serde(default)]
    conflicted: usize,
    #[serde(default)]
    total_changes: usize,
}

#[derive(Debug, Deserialize)]
struct WireGitChangedFile {
    path: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    additions: usize,
    #[serde(default)]
    deletions: usize,
}

#[derive(Debug, Deserialize)]
struct WireGitChanges {
    #[serde(default)]
    in_repo: bool,
    #[serde(default)]
    base_ref: Option<String>,
    #[serde(default)]
    files: Vec<WireGitChangedFile>,
}

#[derive(Debug, Deserialize)]
struct WireGitBranch {
    name: String,
    #[serde(default)]
    is_current: bool,
    #[serde(default)]
    upstream: Option<String>,
    #[serde(default)]
    is_remote: bool,
    #[serde(default)]
    checked_out_worktree: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireGitBranchesResponse {
    #[serde(default)]
    branches: Vec<WireGitBranch>,
}

#[derive(Debug, Deserialize)]
struct WireGitWorktree {
    path: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    head: Option<String>,
    #[serde(default)]
    is_current: bool,
    #[serde(default)]
    is_main: bool,
}

#[derive(Debug, Deserialize)]
struct WireGitWorktreesResponse {
    #[serde(default)]
    worktrees: Vec<WireGitWorktree>,
}

#[derive(Debug, Deserialize)]
struct WireGitInitResponse {
    branch: String,
    #[serde(default)]
    already_initialized: bool,
}

#[derive(Debug, Deserialize)]
struct WireGitFetchResponse {
    #[serde(default)]
    fetched: bool,
}

#[derive(Debug, Deserialize)]
struct WireGitShipMessageResponse {
    message: String,
}

#[derive(Debug, Deserialize)]
struct WireGitShipResponse {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    pr_url: Option<String>,
    #[serde(default)]
    new_working_dir: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireGitCreateWorktreeResponse {
    worktree_path: String,
    branch: String,
}

#[derive(Debug, Deserialize)]
struct WireGitRemoveWorktreeResponse {
    removed_path: String,
}

#[derive(Debug, Deserialize)]
struct WireGitFileDiff {
    path: String,
    #[serde(default)]
    patch: String,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    binary: bool,
}

#[derive(Debug, Deserialize)]
struct WireReportSummary {
    id: String,
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    created_at: String,
}

#[derive(Debug, Deserialize)]
struct WireReportList {
    #[serde(default)]
    reports: Vec<WireReportSummary>,
}

#[derive(Debug, Deserialize)]
struct WireReportDetail {
    id: String,
    title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    created_at: String,
}

#[derive(Debug, Deserialize)]
struct WireToolExecuteResponse {
    #[serde(default)]
    output: String,
    #[serde(default)]
    is_error: bool,
}

#[derive(Debug, Deserialize)]
struct WireProcess {
    id: String,
    command: String,
    #[serde(default)]
    status_code: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    elapsed_secs: u64,
    #[serde(default)]
    exit_code: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct WirePortEntry {
    port: u16,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    active: bool,
}

#[derive(Debug, Deserialize)]
struct WirePortList {
    #[serde(default)]
    ports: Vec<WirePortEntry>,
}

#[derive(Debug, Deserialize)]
struct WireHealth {
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireTailscaleAccess {
    #[serde(default)]
    status: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireServerAccess {
    #[serde(default)]
    local_url: String,
    #[serde(default)]
    remote_access_enabled: bool,
    #[serde(default)]
    remote_access_token_available: bool,
    #[serde(default)]
    revealed_remote_access_token: Option<String>,
    #[serde(default)]
    remote_launch_url: Option<String>,
    tailscale: WireTailscaleAccess,
}

impl WireServerAccess {
    fn into_view(self, preserve_revealed: Option<String>) -> ServerAccessView {
        let revealed_token =
            self.revealed_remote_access_token
                .or(if self.remote_access_token_available {
                    preserve_revealed
                } else {
                    None
                });
        ServerAccessView {
            local_url: self.local_url,
            remote_access_enabled: self.remote_access_enabled,
            remote_access_token_available: self.remote_access_token_available,
            revealed_token,
            remote_launch_url: self.remote_launch_url,
            tailscale_status: self.tailscale.status,
            tailscale_url: self.tailscale.url,
            tailscale_detail: self.tailscale.detail,
        }
    }
}

#[derive(Debug, Deserialize)]
struct WireServerStatus {
    #[serde(default)]
    active_agent_streams: usize,
}

fn build_mobile_pairing_link(server_url: &str, token: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("url", server_url.trim())
        .append_pair("token", token.trim())
        .finish();
    format!("mitsuro://connect?{query}")
}

struct ChatTurnParams {
    session_id: Option<String>,
    working_dir: Option<String>,
    model: Option<String>,
    model_key: Option<Value>,
    thinking: ThinkingLevelUi,
    work_mode: WorkModeUi,
    permission_mode: Option<PermissionModeUi>,
    fast_mode: bool,
}

/// Validate ownership on the UI thread, after the callback leaves the worker.
#[derive(Clone, Copy)]
enum Selected<'a> {
    Epoch {
        app: &'a AppHandle<MitsuroUiState>,
        epoch: u64,
    },
    Session {
        app: &'a AppHandle<MitsuroUiState>,
        session_id: &'a str,
    },
}

impl<'a> Selected<'a> {
    fn epoch(app: &'a AppHandle<MitsuroUiState>, epoch: u64) -> Self {
        Self::Epoch { app, epoch }
    }

    fn session(app: &'a AppHandle<MitsuroUiState>, session_id: &'a str) -> Self {
        Self::Session { app, session_id }
    }

    fn app(self) -> &'a AppHandle<MitsuroUiState> {
        match self {
            Self::Epoch { app, .. } | Self::Session { app, .. } => app,
        }
    }

    fn update(self, f: impl FnOnce(&mut MitsuroUiState, &mut rune::Tx) + Send + 'static) {
        match self {
            Self::Epoch { app, epoch } => {
                app.update(move |s, tx| s.if_current(epoch, |s| f(s, tx)));
            }
            Self::Session { app, session_id } => {
                let expected = session_id.to_string();
                app.update(move |s, tx| {
                    if s.active_thread_id.as_deref() == Some(expected.as_str()) {
                        f(s, tx);
                    }
                });
            }
        }
    }
}

/// Start the background Tokio runtime driving server discovery, workspace refresh,
/// model catalog, settings endpoints, git status, live SSE streaming, `libghostty-vt` PTY tabs,
/// embedded Atlas Chromium viewport streaming, loopback artifact HTTP hosting, and WebKitGTK.
pub fn spawn_worker(
    handle: AppHandle<MitsuroUiState>,
    browser_surface: rune::NativeSurface,
    artifact_preview_surface: rune::NativeSurface,
) -> mpsc::UnboundedSender<UiCommand> {
    let (tx, mut rx) = mpsc::unbounded_channel::<UiCommand>();

    std::thread::Builder::new()
        .name("mitsuro-desktop-net".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
            else {
                return;
            };

            rt.block_on(async move {
                let desktop_client_id = format!("desktop-{}", uuid::Uuid::new_v4());
                let mut default_headers = reqwest::header::HeaderMap::new();
                if let Ok(val) = reqwest::header::HeaderValue::from_str(&desktop_client_id) {
                    default_headers.insert(
                        reqwest::header::HeaderName::from_static("x-mitsuro-client-id"),
                        val,
                    );
                }
                default_headers.insert(
                    reqwest::header::HeaderName::from_static("x-mitsuro-surface"),
                    reqwest::header::HeaderValue::from_static("desktop"),
                );
                let client = reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .default_headers(default_headers)
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());

                let mut base_url: Option<String> = None;
                let mut current_session_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
                let mut current_working_dir: Option<String> = None;
                let mut current_git_scope = GitDiffScopeUi::WorkingTree;
                let mut current_model: Option<String> = None;
                let mut current_model_key: Option<Value> = None;
                let mut current_thinking = crate::prefs::load_ui_prefs()
                    .thinking_level
                    .as_deref()
                    .and_then(crate::prefs::parse_thinking_level)
                    .unwrap_or(ThinkingLevelUi::Medium);
                let mut current_work_mode = WorkModeUi::Build;
                let mut current_permission_mode: Option<PermissionModeUi> = None;
                let mut current_fast_mode = false;
                let mut current_browser_viewport_mode = "desktop".to_string();
                let mut active_stream: Option<tokio::task::JoinHandle<()>> = None;
                let mut select_thread_task: Option<tokio::task::JoinHandle<()>> = None;
                let mut active_select_epoch: Option<u64> = None;
                let thread_cache = Arc::new(Mutex::new(ThreadCache::new(16)));
                let (worker_ev_tx, mut worker_ev_rx) = mpsc::unbounded_channel::<WorkerEvent>();
                let (sync_in_tx, mut sync_in_rx) = mpsc::unbounded_channel::<SyncServerMessage>();
                let sync_tx = spawn_sync_client(
                    desktop_client_id.clone(),
                    "desktop".to_string(),
                    sync_in_tx,
                );
                let local_sse = LocalSseTracker::default();
                let mut ws_connected = false;
                let mut has_auto_resumed_continuity = false;
                let mut sync_ask_user_cache: HashMap<String, Vec<QuestionItemUi>> = HashMap::new();
                let mut sync_delta_batch = SseDeltaBatch::default();
                let mut sync_delta_session: Option<String> = None;
                let mut sync_last_flush = tokio::time::Instant::now()
                    .checked_sub(SSE_COALESCE_INTERVAL)
                    .unwrap_or_else(tokio::time::Instant::now);
                let mut terminal_host = TerminalHostManager::new();
                let browser_input_router = ActiveInputChannels::new();
                let browser_stream = Arc::new(Mutex::new(BrowserStreamManager::new(
                    browser_input_router.clone(),
                )));
                browser_stream
                    .lock()
                    .await
                    .bind_surfaces(browser_surface, artifact_preview_surface)
                    .await;
                let artifact_http = ArtifactHttpServer::start().await.ok().map(Arc::new);
                let mut webview_ctrl = NativeWebViewController::new();
                let mut pairing_poll_task: Option<tokio::task::JoinHandle<()>> = None;

                // Background pre-warming (0ms impact on first paint):
                // 1) Load AOT-cached / Cranelift-compiled `libghostty-vt` WASM so Terminal opens in < 1ms.
                // 2) Boot local headless Chromium CDP + standby blank targets so Browser & Artifacts render in ~20ms.
                let _ = std::thread::Builder::new()
                    .name("mitsuro-ghostty-prewarm".to_string())
                    .spawn(crate::ghostty::prewarm);
                {
                    let bm_warm = Arc::clone(&browser_stream);
                    let c_warm = client.clone();
                    let h_warm = handle.clone();
                    tokio::spawn(async move {
                        bm_warm.lock().await.prewarm(&c_warm, h_warm).await;
                    });
                }

                loop {
                    let sync_flush_deadline = if !sync_delta_batch.is_empty() {
                        Some(sync_last_flush + SSE_COALESCE_INTERVAL)
                    } else {
                        None
                    };
                    let cmd = tokio::select! {
                        biased;
                        maybe_cmd = rx.recv() => match maybe_cmd {
                            Some(c) => c,
                            None => break,
                        },
                        Some(ev) = worker_ev_rx.recv() => {
                            match ev {
                                WorkerEvent::ThreadHydrated {
                                    session_id,
                                    epoch,
                                    hydrated,
                                } => {
                                    if active_select_epoch == Some(epoch) {
                                        current_model_key = hydrated.model_key.filter(|k| {
                                            hydrated
                                                .model
                                                .as_ref()
                                                .is_some_and(|m| model_key_matches(m, k))
                                        });
                                        if hydrated.model.is_some() {
                                            current_model = hydrated.model;
                                        }
                                        if hydrated.working_dir.is_some() {
                                            current_working_dir = hydrated.working_dir;
                                        }
                                        if let Some(wm) = hydrated.work_mode {
                                            current_work_mode = wm;
                                        }
                                        if hydrated.permission_mode.is_some() {
                                            current_permission_mode = hydrated.permission_mode;
                                        }
                                        // Stay permanently subscribed to this session over `/ws/sync`
                                        // (replaying any missed live frames after `hydrate_thread`'s cursor).
                                        let _ = sync_tx.send(SyncCommand::SubscribeSession {
                                            session_id: session_id.clone(),
                                            after_generation: hydrated.stream_generation,
                                            after_sequence: hydrated.stream_sequence,
                                            focus: true,
                                        });
                                        if !ws_connected {
                                            if let (Some(cursor), Some(url)) =
                                                (hydrated.attach, base_url.as_ref())
                                            {
                                                if let Some(task) = active_stream.take() {
                                                    task.abort();
                                                }
                                                let c = client.clone();
                                                let u = url.clone();
                                                let h = handle.clone();
                                                let tc = Arc::clone(&thread_cache);
                                                let sse_tracker = local_sse.clone();
                                                active_stream = Some(tokio::spawn(async move {
                                                    let _guard = sse_tracker
                                                        .acquire(Some(session_id.clone()));
                                                    observe_session_stream(
                                                        &c,
                                                        &u,
                                                        session_id,
                                                        cursor.generation,
                                                        cursor.sequence,
                                                        Selected::epoch(&h, epoch),
                                                        tc,
                                                    )
                                                    .await;
                                                }));
                                            }
                                        }
                                    }
                                }
                                WorkerEvent::SessionBound { session_id } => {
                                    let _ = sync_tx.send(SyncCommand::SubscribeSession {
                                        session_id,
                                        after_generation: 0,
                                        after_sequence: 0,
                                        focus: true,
                                    });
                                }
                                WorkerEvent::WorkspaceDirChanged { path } => {
                                    current_working_dir = Some(path.clone());
                                    let path_ui = path.clone();
                                    handle.update(move |s, _| {
                                        s.active_directory = Some(path_ui.clone());
                                        s.expanded_folders.insert(path_ui);
                                        s.git_file_diffs.clear();
                                    });
                                    if let Some(ref url) = base_url {
                                        let c = client.clone();
                                        let u = url.clone();
                                        let h = handle.clone();
                                        let scope = current_git_scope;
                                        tokio::spawn(async move {
                                            refresh_git(&c, &u, Some(path.as_str()), scope, &h).await;
                                        });
                                    }
                                }
                                WorkerEvent::RefreshGitNow => {
                                    if let Some(ref url) = base_url {
                                        let c = client.clone();
                                        let u = url.clone();
                                        let wd = current_working_dir.clone();
                                        let scope = current_git_scope;
                                        let h = handle.clone();
                                        tokio::spawn(async move {
                                            refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                        });
                                    }
                                }
                            }
                            continue;
                        }
                        Some(sync_msg) = sync_in_rx.recv() => {
                            handle_sync_server_message(
                                sync_msg,
                                &desktop_client_id,
                                &client,
                                base_url.as_deref(),
                                &handle,
                                &current_session_id,
                                &current_working_dir,
                                current_git_scope,
                                &thread_cache,
                                &sync_tx,
                                &local_sse,
                                &mut ws_connected,
                                &mut has_auto_resumed_continuity,
                                &mut sync_ask_user_cache,
                                &mut sync_delta_batch,
                                &mut sync_delta_session,
                                &mut sync_last_flush,
                            )
                            .await;
                            continue;
                        }
                        _ = async {
                            match sync_flush_deadline {
                                Some(d) => tokio::time::sleep_until(d).await,
                                None => std::future::pending::<()>().await,
                            }
                        } => {
                            if let Some(ref sid) = sync_delta_session {
                                sync_delta_batch.flush(Selected::session(&handle, sid));
                                sync_last_flush = tokio::time::Instant::now();
                            } else {
                                sync_delta_batch = SseDeltaBatch::default();
                            }
                            continue;
                        }
                    };
                    // Commands that work even before or without a Honey server connection
                    match cmd {
                        UiCommand::SaveUiPrefs => {
                            handle.update(|s, _| {
                                let snapshot = crate::prefs::snapshot_ui_prefs(s);
                                crate::prefs::save_ui_prefs(&snapshot);
                            });
                            continue;
                        }
                        UiCommand::UpdateDraft {
                            draft_key,
                            session_id,
                            text,
                            cursor_offset,
                        } => {
                            let _ = sync_tx.send(SyncCommand::UpdateDraft {
                                draft_key,
                                session_id,
                                text,
                                cursor_offset,
                            });
                            continue;
                        }
                        UiCommand::OpenNativeWebView {
                            title,
                            url,
                            html,
                            dark: _,
                        } => {
                            let res = if let Some(raw_u) = url {
                                if let Some(ws_path) = raw_u.strip_prefix("workspace-file://") {
                                    let hosted_url = if let Some(ref srv) = artifact_http {
                                        resolve_hosted_artifact_url(
                                            srv,
                                            &client,
                                            base_url.as_deref(),
                                            "webview-active",
                                            html.unwrap_or_default(),
                                            Some(ws_path),
                                            current_working_dir.as_deref(),
                                        )
                                        .await
                                    } else {
                                        raw_u
                                    };
                                    webview_ctrl.send(WebViewIpcCommand::OpenUrl {
                                        title,
                                        url: hosted_url,
                                    })
                                } else {
                                    webview_ctrl.send(WebViewIpcCommand::OpenUrl { title, url: raw_u })
                                }
                            } else if let Some(h) = html {
                                let hosted = if let Some(ref srv) = artifact_http {
                                    Some(srv.register("webview-active", h.clone()).await)
                                } else {
                                    None
                                };
                                if let Some(hosted_url) = hosted {
                                    webview_ctrl.send(WebViewIpcCommand::OpenUrl {
                                        title,
                                        url: hosted_url,
                                    })
                                } else {
                                    webview_ctrl.send(WebViewIpcCommand::LoadHtml {
                                        title,
                                        html: h,
                                        base_url: None,
                                    })
                                }
                            } else {
                                Ok(())
                            };
                            if let Err(err) = res {
                                let msg = format!("Could not open native WebView window: {err}");
                                handle.update(move |s, _| {
                                    s.native_webview_open = false;
                                    s.status_banner = Some(msg);
                                });
                            }
                            continue;
                        }
                        UiCommand::CreateTerminal {
                            tab_id,
                            working_dir,
                            cols,
                            rows,
                        } => {
                            let wd = working_dir.or_else(|| current_working_dir.clone());
                            let server_base = base_url.clone().unwrap_or_default();
                            terminal_host.create_tab(
                                tab_id,
                                wd,
                                cols,
                                rows,
                                true,
                                client.clone(),
                                server_base,
                                handle.clone(),
                            );
                            continue;
                        }
                        UiCommand::CloseTerminal { tab_id } => {
                            terminal_host.close_tab(&tab_id);
                            continue;
                        }
                        UiCommand::TerminalInput { tab_id, bytes } => {
                            terminal_host.send_input(&tab_id, bytes);
                            continue;
                        }
                        UiCommand::TerminalResize { tab_id, cols, rows } => {
                            terminal_host.resize(&tab_id, cols, rows);
                            continue;
                        }
                        UiCommand::TerminalScroll {
                            tab_id,
                            delta_lines,
                        } => {
                            terminal_host.scroll(&tab_id, delta_lines);
                            continue;
                        }
                        UiCommand::TerminalClear { tab_id } => {
                            terminal_host.clear(&tab_id);
                            continue;
                        }
                        UiCommand::ReconnectTerminal { tab_id } => {
                            let server_base = base_url.clone().unwrap_or_default();
                            terminal_host.reconnect_tab(
                                tab_id,
                                true,
                                client.clone(),
                                server_base,
                                handle.clone(),
                            );
                            continue;
                        }
                        UiCommand::OpenExternalGhostty { working_dir } => {
                            let wd = working_dir.or_else(|| current_working_dir.clone());
                            open_external_ghostty(wd.as_deref());
                            continue;
                        }
                        UiCommand::RefreshPreview => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                let preferred = if let Some(ref url) = b {
                                    refresh_preview(&c, url, &h).await
                                } else {
                                    None
                                };
                                bm.lock()
                                    .await
                                    .ensure_preview_attached(&c, b.as_deref(), preferred, &h)
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::PreviewArtifactInBrowser {
                            artifact_id,
                            title,
                            html,
                            workspace_path,
                        } => {
                            if let Some(ref srv) = artifact_http {
                                let srv = Arc::clone(srv);
                                let c = client.clone();
                                let b = base_url.clone();
                                let h = handle.clone();
                                let bm = Arc::clone(&browser_stream);
                                let wd = current_working_dir.clone();
                                tokio::spawn(async move {
                                    let hosted_url = resolve_hosted_artifact_url(
                                        &srv,
                                        &c,
                                        b.as_deref(),
                                        &artifact_id,
                                        html,
                                        workspace_path.as_deref(),
                                        wd.as_deref(),
                                    )
                                    .await;
                                    bm.lock()
                                        .await
                                        .preview_artifact_url(
                                            &c,
                                            b.as_deref(),
                                            &title,
                                            hosted_url,
                                            &h,
                                        )
                                        .await;
                                });
                            } else {
                                handle.update(|s, _| {
                                    s.artifact_preview_loading = false;
                                    s.artifact_preview_error = Some(
                                        "Local artifact HTTP host could not bind loopback port."
                                            .to_string(),
                                    );
                                });
                            }
                            continue;
                        }
                        UiCommand::BrowserNavigate {
                            url: target_url,
                            new_tab,
                        } => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .navigate(&c, b.as_deref(), target_url, new_tab, &h)
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserSelectTab { session_id } => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .select_tab(&c, b.as_deref(), session_id, &h)
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserCloseTab { session_id } => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .close_tab(&c, b.as_deref(), session_id, &h)
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserBack => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .run_nav_action(
                                        &c,
                                        b.as_deref(),
                                        json!({ "type": "back" }),
                                        &h,
                                    )
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserForward => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .run_nav_action(
                                        &c,
                                        b.as_deref(),
                                        json!({ "type": "forward" }),
                                        &h,
                                    )
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserReload => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .run_nav_action(
                                        &c,
                                        b.as_deref(),
                                        json!({ "type": "reload" }),
                                        &h,
                                    )
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserTakeControl { session_id } => {
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .take_control(&c, b.as_deref(), session_id, &h)
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserToggleViewport { session_id: _, mode } => {
                            current_browser_viewport_mode = mode.clone();
                            let m_ui = mode.clone();
                            handle.update(move |s, _| s.browser_viewport_mode = m_ui);
                            let c = client.clone();
                            let b = base_url.clone();
                            let h = handle.clone();
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock()
                                    .await
                                    .run_nav_action(
                                        &c,
                                        b.as_deref(),
                                        json!({ "type": "viewport", "mode": mode }),
                                        &h,
                                    )
                                    .await;
                            });
                            continue;
                        }
                        UiCommand::BrowserResize { width, height } => {
                            let bm = Arc::clone(&browser_stream);
                            let mode = current_browser_viewport_mode.clone();
                            tokio::spawn(async move {
                                bm.lock().await.resize_preview(width, height, &mode);
                            });
                            continue;
                        }
                        UiCommand::ArtifactResize { width, height } => {
                            let bm = Arc::clone(&browser_stream);
                            tokio::spawn(async move {
                                bm.lock().await.resize_artifact(width, height);
                            });
                            continue;
                        }
                        UiCommand::BrowserMouseEvent {
                            session_id,
                            event_type,
                            x_milli,
                            y_milli,
                            button,
                            click_count,
                            delta_x_milli,
                            delta_y_milli,
                        } => {
                            // Lock-free fast-path: zero waiting on HTTP or browser tab lifecycle!
                            browser_input_router.send(
                                &session_id,
                                BrowserInputMsg::Mouse {
                                    event_type,
                                    x: x_milli as f32 / 1000.0,
                                    y: y_milli as f32 / 1000.0,
                                    button,
                                    click_count,
                                    delta_x: delta_x_milli as f32 / 1000.0,
                                    delta_y: delta_y_milli as f32 / 1000.0,
                                },
                            );
                            continue;
                        }
                        UiCommand::BrowserKeyEvent {
                            session_id,
                            event_type,
                            key,
                            code,
                            text,
                        } => {
                            browser_input_router.send(
                                &session_id,
                                BrowserInputMsg::Key {
                                    event_type,
                                    key,
                                    code,
                                    text,
                                },
                            );
                            continue;
                        }
                        other => {
                            let cmd = other;
                            if let UiCommand::ConnectServer { ref server_url } = cmd {
                        let cleaned = server_url.trim().trim_end_matches('/').to_string();
                        base_url = Some(cleaned.clone());
                        let _ = sync_tx.send(SyncCommand::SetServerUrl(cleaned.clone()));
                        handle.update(move |s, _| {
                            s.connection = ConnectionStatus::Connected {
                                server_url: cleaned.clone(),
                            };
                            s.server_url_input = TextEdit::new(&cleaned);
                            s.settings_notice = Some(format!("Connected to {cleaned}"));
                        });
                        if let Some(ref url) = base_url {
                            let (catalog, default_dir, _) = tokio::join!(
                                refresh_models(&client, url, &handle, false),
                                refresh_workspace(&client, url, &handle),
                                refresh_settings_data(&client, url, &handle),
                            );
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                            if current_working_dir.is_none() {
                                current_working_dir = default_dir;
                            }
                            if let Some(wd) = current_working_dir.clone() {
                                let c = client.clone();
                                let u = url.clone();
                                let scope = current_git_scope;
                                let h = handle.clone();
                                tokio::spawn(async move {
                                    refresh_git(&c, &u, Some(wd.as_str()), scope, &h).await;
                                });
                            }
                            let sync_client = client.clone();
                            let sync_url = url.clone();
                            let sync_handle = handle.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(1600)).await;
                                let _ =
                                    refresh_models(&sync_client, &sync_url, &sync_handle, false)
                                        .await;
                            });
                        }
                        continue;
                    }

                    if matches!(cmd, UiCommand::RestartLocalServer) {
                        let target = base_url
                            .clone()
                            .unwrap_or_else(|| "http://127.0.0.1:3000".to_string());
                        handle.update(|s, _| {
                            s.server_runtime.restarting = true;
                            s.settings_notice = Some("Restarting local Mitsuro server…".to_string());
                        });
                        match restart_local_server(&client, &target).await {
                            Ok(new_url) => {
                                base_url = Some(new_url.clone());
                                let _ = sync_tx.send(SyncCommand::SetServerUrl(new_url.clone()));
                                let connected_url = new_url.clone();
                                handle.update(move |s, _| {
                                    s.server_runtime.restarting = false;
                                    s.connection = ConnectionStatus::Connected {
                                        server_url: connected_url.clone(),
                                    };
                                    s.server_url_input = TextEdit::new(&connected_url);
                                    s.settings_notice = Some(format!(
                                        "Local Mitsuro server restarted ({connected_url})."
                                    ));
                                    s.status_banner = None;
                                });
                                let (catalog, default_dir, _) = tokio::join!(
                                    refresh_models(&client, &new_url, &handle, false),
                                    refresh_workspace(&client, &new_url, &handle),
                                    refresh_settings_data(&client, &new_url, &handle),
                                );
                                sync_worker_model(
                                    &catalog,
                                    &mut current_model,
                                    &mut current_model_key,
                                    &mut current_thinking,
                                );
                                if current_working_dir.is_none() {
                                    current_working_dir = default_dir;
                                }
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                handle.update(move |s, _| {
                                    s.server_runtime.restarting = false;
                                    s.settings_notice = Some(msg);
                                });
                            }
                        }
                        continue;
                    }

                    if base_url.is_none() {
                        match resolve_or_autostart_server(&client).await {
                            Ok(url) => {
                                let connected_url = url.clone();
                                handle.update(move |s, _| {
                                    s.connection = ConnectionStatus::Connected {
                                        server_url: connected_url.clone(),
                                    };
                                    s.server_url_input = TextEdit::new(&connected_url);
                                    s.status_banner = None;
                                });
                                let _ = sync_tx.send(SyncCommand::SetServerUrl(url.clone()));
                                base_url = Some(url);
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                handle.update(move |s, _| {
                                    s.connection = ConnectionStatus::Disconnected {
                                        reason: msg.clone(),
                                    };
                                    s.status_banner = Some(msg);
                                });
                                continue;
                            }
                        }
                    }

                    let Some(ref url) = base_url else {
                        continue;
                    };

                    match cmd {
                        UiCommand::ConnectServer { .. } | UiCommand::RestartLocalServer => {}
                        UiCommand::RefreshDevicePairing => {
                            let _ = refresh_device_pairing(&client, url, &handle).await;
                        }
                        UiCommand::CreateDevicePairingQr => {
                            if let Some(prev) = pairing_poll_task.take() {
                                prev.abort();
                            }
                            let mut access = match client
                                .get(format!("{url}/api/server/access"))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    resp.json::<WireServerAccess>().await.ok()
                                }
                                _ => None,
                            };
                            if access
                                .as_ref()
                                .is_some_and(|a| !a.remote_access_enabled)
                            {
                                if let Ok(resp) = client
                                    .patch(format!("{url}/api/server/access"))
                                    .json(&json!({ "enabled": true }))
                                    .send()
                                    .await
                                {
                                    if resp.status().is_success() {
                                        if let Ok(updated) = resp.json::<WireServerAccess>().await {
                                            access = Some(updated);
                                        }
                                    }
                                }
                            }
                            let origin = access
                                .as_ref()
                                .and_then(|a| {
                                    a.remote_launch_url
                                        .clone()
                                        .or_else(|| a.tailscale.url.clone())
                                })
                                .unwrap_or_else(|| url.clone());
                            if let Some(wire) = access {
                                handle.update(move |s, _| {
                                    let prev = s
                                        .server_access
                                        .as_ref()
                                        .and_then(|a| a.revealed_token.clone());
                                    s.server_access = Some(wire.into_view(prev));
                                });
                            }
                            match client
                                .post(format!("{url}/api/device-pairing/invitations"))
                                .json(&json!({ "origin": origin }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    match resp.json::<PairingInvitationDto>().await {
                                        Ok(inv) => {
                                            let uri = build_pairing_uri(&inv.origin, &inv.secret);
                                            match QrMatrix::encode(&uri) {
                                                Ok(qr) => {
                                                    let inv_id = inv.id.clone();
                                                    let inv_exp = inv.expires_at;
                                                    handle.update(move |s, _| {
                                                        s.device_pairing.loading = false;
                                                        s.device_pairing.error = None;
                                                        s.device_pairing.active_invitation =
                                                            Some(inv);
                                                        s.device_pairing.active_qr = Some(qr);
                                                        s.device_pairing.active_pair_uri =
                                                            Some(uri);
                                                    });
                                                    let poll_client = client.clone();
                                                    let poll_url = url.clone();
                                                    let poll_handle = handle.clone();
                                                    pairing_poll_task = Some(tokio::spawn(
                                                        async move {
                                                            let mut ticker = tokio::time::interval(
                                                                Duration::from_millis(1500),
                                                            );
                                                            for _ in 0..90 {
                                                                ticker.tick().await;
                                                                let _ = refresh_device_pairing(
                                                                    &poll_client,
                                                                    &poll_url,
                                                                    &poll_handle,
                                                                )
                                                                .await;
                                                                let now_secs =
                                                                    std::time::SystemTime::now()
                                                                        .duration_since(
                                                                            std::time::UNIX_EPOCH,
                                                                        )
                                                                        .map(|d| d.as_secs() as i64)
                                                                        .unwrap_or(0);
                                                                if now_secs >= inv_exp {
                                                                    let expired_id = inv_id.clone();
                                                                    poll_handle.update(move |s, _| {
                                                                        if s.device_pairing
                                                                            .active_invitation
                                                                            .as_ref()
                                                                            .is_some_and(|i| {
                                                                                i.id == expired_id
                                                                            })
                                                                        {
                                                                            s.device_pairing
                                                                                .active_invitation =
                                                                                None;
                                                                            s.device_pairing
                                                                                .active_qr = None;
                                                                            s.device_pairing
                                                                                .active_pair_uri =
                                                                                None;
                                                                        }
                                                                    });
                                                                    break;
                                                                }
                                                            }
                                                        },
                                                    ));
                                                }
                                                Err(err) => {
                                                    handle.update(move |s, _| {
                                                        s.device_pairing.loading = false;
                                                        s.device_pairing.error = Some(err);
                                                    });
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            let msg = format!("Invalid invitation payload: {err}");
                                            handle.update(move |s, _| {
                                                s.device_pairing.loading = false;
                                                s.device_pairing.error = Some(msg);
                                            });
                                        }
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.device_pairing.loading = false;
                                        s.device_pairing.error = Some(format!(
                                            "Could not create pairing QR ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.device_pairing.loading = false;
                                        s.device_pairing.error = Some(format!(
                                            "Could not reach server for pairing QR: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::ApproveDevicePairing { invitation_id } => {
                            match client
                                .post(format!(
                                    "{url}/api/device-pairing/invitations/{invitation_id}/approve"
                                ))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let device_name = resp
                                        .json::<PairedDeviceDto>()
                                        .await
                                        .map(|d| d.name)
                                        .unwrap_or_else(|_| "device".to_string());
                                    if let Some(prev) = pairing_poll_task.take() {
                                        prev.abort();
                                    }
                                    let cleared_id = invitation_id.clone();
                                    handle.update(move |s, _| {
                                        if s.device_pairing
                                            .active_invitation
                                            .as_ref()
                                            .is_some_and(|i| i.id == cleared_id)
                                        {
                                            s.device_pairing.active_invitation = None;
                                            s.device_pairing.active_qr = None;
                                            s.device_pairing.active_pair_uri = None;
                                        }
                                        s.device_pairing.error = None;
                                        s.settings_notice = Some(format!(
                                            "Approved {device_name} — paired and ready."
                                        ));
                                    });
                                    let _ = refresh_device_pairing(&client, url, &handle).await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.device_pairing.error = Some(format!(
                                            "Could not approve device ({status}): {err}"
                                        ));
                                    });
                                    let _ = refresh_device_pairing(&client, url, &handle).await;
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.device_pairing.error =
                                            Some(format!("Approval request failed: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::CancelDevicePairing { invitation_id } => {
                            let _ = client
                                .delete(format!(
                                    "{url}/api/device-pairing/invitations/{invitation_id}"
                                ))
                                .send()
                                .await;
                            let cleared_id = invitation_id.clone();
                            handle.update(move |s, _| {
                                if s.device_pairing
                                    .active_invitation
                                    .as_ref()
                                    .is_some_and(|i| i.id == cleared_id)
                                {
                                    s.device_pairing.active_invitation = None;
                                    s.device_pairing.active_qr = None;
                                    s.device_pairing.active_pair_uri = None;
                                }
                            });
                            if let Some(prev) = pairing_poll_task.take() {
                                prev.abort();
                            }
                            let _ = refresh_device_pairing(&client, url, &handle).await;
                        }
                        UiCommand::RevokePairedDevice { device_id } => {
                            match client
                                .delete(format!("{url}/api/device-pairing/devices/{device_id}"))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(|s, _| {
                                        s.settings_notice =
                                            Some("Paired device access revoked.".to_string());
                                    });
                                    let _ = refresh_device_pairing(&client, url, &handle).await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to revoke device ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice =
                                            Some(format!("Failed to revoke device: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SetRemoteAccess { enabled } => {
                            match client
                                .patch(format!("{url}/api/server/access"))
                                .json(&json!({ "enabled": enabled }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    if let Ok(wire) = resp.json::<WireServerAccess>().await {
                                        let notice = if wire.remote_access_enabled {
                                            if wire.tailscale.status == "available" {
                                                "Remote access enabled over Tailscale HTTPS."
                                                    .to_string()
                                            } else if let Some(ref detail) = wire.tailscale.detail {
                                                format!("Remote access enabled. {detail}")
                                            } else {
                                                "Remote access enabled.".to_string()
                                            }
                                        } else {
                                            "Remote access disabled.".to_string()
                                        };
                                        handle.update(move |s, _| {
                                            let prev = s
                                                .server_access
                                                .as_ref()
                                                .and_then(|a| a.revealed_token.clone());
                                            s.server_access = Some(wire.into_view(prev));
                                            s.settings_notice = Some(notice);
                                        });
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to update remote access ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to update remote access: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::RevealRemoteToken => {
                            match client
                                .patch(format!("{url}/api/server/access"))
                                .json(&json!({ "reveal_token": true }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    if let Ok(wire) = resp.json::<WireServerAccess>().await {
                                        handle.update(move |s, _| {
                                            s.server_access = Some(wire.into_view(None));
                                        });
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to reveal remote access token ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to reveal remote access token: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::RotateRemoteToken => {
                            match client
                                .patch(format!("{url}/api/server/access"))
                                .json(&json!({ "rotate_token": true }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    if let Ok(wire) = resp.json::<WireServerAccess>().await {
                                        handle.update(move |s, _| {
                                            s.server_access = Some(wire.into_view(None));
                                            s.settings_notice = Some(
                                                "Rotated remote access token. Re-pair mobile devices with the new pairing link.".to_string(),
                                            );
                                        });
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to rotate remote access token ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to rotate remote access token: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::CopyRemotePairingLink => {
                            match client
                                .patch(format!("{url}/api/server/access"))
                                .json(&json!({ "reveal_token": true }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    if let Ok(wire) = resp.json::<WireServerAccess>().await {
                                        let target_url = wire
                                            .remote_launch_url
                                            .clone()
                                            .or_else(|| wire.tailscale.url.clone());
                                        let token = wire
                                            .revealed_remote_access_token
                                            .clone()
                                            .filter(|t| !t.trim().is_empty());
                                        let enabled = wire.remote_access_enabled;
                                        handle.update(move |s, tx| {
                                            s.server_access = Some(wire.into_view(None));
                                            match (enabled, target_url, token) {
                                                (true, Some(ts_url), Some(tok)) => {
                                                    let link =
                                                        build_mobile_pairing_link(&ts_url, &tok);
                                                    tx.copy(link);
                                                    s.settings_notice = Some(
                                                        "Copied mobile pairing link to clipboard."
                                                            .to_string(),
                                                    );
                                                }
                                                (false, _, _) => {
                                                    s.settings_notice = Some(
                                                        "Enable remote access before copying a mobile pairing link.".to_string(),
                                                    );
                                                }
                                                (_, None, _) => {
                                                    s.settings_notice = Some(
                                                        "Tailscale HTTPS URL is not available on this host yet.".to_string(),
                                                    );
                                                }
                                                (_, _, None) => {
                                                    s.settings_notice = Some(
                                                        "No remote access token is available yet."
                                                            .to_string(),
                                                    );
                                                }
                                            }
                                        });
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to fetch pairing credentials ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to fetch pairing credentials: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::RefreshWorkspace => {
                            let (catalog, default_dir, _) = tokio::join!(
                                refresh_models(&client, url, &handle, false),
                                refresh_workspace(&client, url, &handle),
                                refresh_settings_data(&client, url, &handle),
                            );
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                            if current_working_dir.is_none() {
                                current_working_dir = default_dir;
                            }
                            if let Some(wd) = current_working_dir.clone() {
                                let c = client.clone();
                                let u = url.clone();
                                let scope = current_git_scope;
                                let h = handle.clone();
                                tokio::spawn(async move {
                                    refresh_git(&c, &u, Some(wd.as_str()), scope, &h).await;
                                });
                            }
                            let sync_client = client.clone();
                            let sync_url = url.clone();
                            let sync_handle = handle.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(1600)).await;
                                let _ =
                                    refresh_models(&sync_client, &sync_url, &sync_handle, false)
                                        .await;
                            });
                        }
                        UiCommand::RefreshSettingsData => {
                            refresh_settings_data(&client, url, &handle).await;
                            let catalog = refresh_models(&client, url, &handle, false).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                        }
                        UiCommand::RefreshModels => {
                            let catalog = refresh_models(&client, url, &handle, true).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                        }
                        UiCommand::BrowseDirectory { path } => {
                            browse_directory(&client, url, path.as_deref(), &handle).await;
                        }
                        UiCommand::SelectDirectory { path } => {
                            let cleaned = path.trim().to_string();
                            if cleaned.is_empty() {
                                continue;
                            }
                            let name = folder_name_from_path(&cleaned);
                            let req = CreateProjectRequest {
                                name,
                                root_path: Some(cleaned.clone()),
                                default_branch: None,
                                settings: None,
                            };
                            match client
                                .post(format!("{url}/api/projects"))
                                .json(&req)
                                .send()
                                .await
                            {
                                Ok(resp)
                                    if resp.status().is_success()
                                        || resp.status().as_u16() == 409 =>
                                {
                                    current_working_dir = Some(cleaned.clone());
                                    let dir_for_ui = cleaned.clone();
                                    handle.update(move |s, _| {
                                        s.active_directory = Some(dir_for_ui.clone());
                                        s.expanded_folders.insert(dir_for_ui);
                                        s.folder_picker_open = false;
                                        s.folder_browse_error = None;
                                        s.status_banner = None;
                                    });
                                    let _ = refresh_workspace(&client, url, &handle).await;
                                    refresh_git(
                                        &client,
                                        url,
                                        current_working_dir.as_deref(),
                                        current_git_scope,
                                        &handle,
                                    )
                                    .await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    let msg = format!("Could not add folder ({status}): {err}");
                                    let banner = msg.clone();
                                    handle.update(move |s, _| {
                                        s.folder_browse_error = Some(msg);
                                        s.status_banner = Some(banner);
                                    });
                                }
                                Err(err) => {
                                    let msg = format!("Could not add folder: {err}");
                                    let banner = msg.clone();
                                    handle.update(move |s, _| {
                                        s.folder_browse_error = Some(msg);
                                        s.status_banner = Some(banner);
                                    });
                                }
                            }
                        }
                        UiCommand::NewThreadInDirectory { directory } => {
                            if let Some(task) = select_thread_task.take() {
                                task.abort();
                            }
                            active_select_epoch = None;
                            *current_session_id.lock().await = None;
                            current_working_dir = directory;
                            let dk = draft_key_for_context(None, current_working_dir.as_deref());
                            let _ = sync_tx.send(SyncCommand::SubscribeDraft { draft_key: dk });
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                            });
                        }
                        UiCommand::SelectProject { project_id } => {
                            current_working_dir =
                                lookup_project_root(&client, url, project_id.as_deref()).await;
                            let wd_ui = current_working_dir.clone();
                            handle.update(move |s, _| {
                                s.active_directory = wd_ui;
                            });
                            refresh_sessions(&client, url, &handle).await;
                            refresh_git(
                                &client,
                                url,
                                current_working_dir.as_deref(),
                                current_git_scope,
                                &handle,
                            )
                            .await;
                        }
                        UiCommand::CreateProject { name, root_path } => {
                            let req = CreateProjectRequest {
                                name,
                                root_path: root_path.clone(),
                                default_branch: None,
                                settings: None,
                            };
                            match client
                                .post(format!("{url}/api/projects"))
                                .json(&req)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    if let Some(rp) = root_path {
                                        current_working_dir = Some(rp.clone());
                                        handle.update(move |s, _| {
                                            s.active_directory = Some(rp.clone());
                                            s.expanded_folders.insert(rp);
                                            s.status_banner = None;
                                        });
                                    } else {
                                        handle.update(|s, _| s.status_banner = None);
                                    }
                                    let _ = refresh_workspace(&client, url, &handle).await;
                                    refresh_git(
                                        &client,
                                        url,
                                        current_working_dir.as_deref(),
                                        current_git_scope,
                                        &handle,
                                    )
                                    .await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Project creation failed ({status}): {err}"));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Project creation failed: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SelectThread { session_id, epoch } => {
                            if let Some(task) = active_stream.take() {
                                task.abort();
                            }
                            if let Some(task) = select_thread_task.take() {
                                task.abort();
                            }
                            active_select_epoch = Some(epoch);
                            current_session_id = Arc::new(Mutex::new(Some(session_id.clone())));

                            // Instant < 1 ms UI paint from LRU cache while background revalidation runs.
                            if let Some(hit) = thread_cache.lock().await.get(&session_id) {
                                current_model_key = hit.model_key.clone().filter(|k| {
                                    hit.model
                                        .as_ref()
                                        .is_some_and(|m| model_key_matches(m, k))
                                });
                                if hit.model.is_some() {
                                    current_model = hit.model.clone();
                                }
                                if hit.working_dir.is_some() {
                                    current_working_dir = hit.working_dir.clone();
                                }
                                if let Some(wm) = hit.work_mode {
                                    current_work_mode = wm;
                                }
                                if hit.permission_mode.is_some() {
                                    current_permission_mode = hit.permission_mode;
                                }
                                let sid_ui = session_id.clone();
                                Selected::epoch(&handle, epoch).update(move |s, _| {
                                    s.active_thread_id = Some(sid_ui);
                                    if let Some(ref wd) = hit.working_dir {
                                        s.active_directory = Some(wd.clone());
                                        s.expanded_folders.insert(wd.clone());
                                    }
                                    if let Some(m) = hit.model {
                                        let synced_key = hit
                                            .model_key
                                            .filter(|k| model_key_matches(&m, k))
                                            .or_else(|| {
                                                s.models
                                                    .iter()
                                                    .find(|opt| opt.id == m)
                                                    .and_then(|opt| opt.key.clone())
                                            });
                                        s.active_model = Some(m);
                                        s.active_model_key = synced_key;
                                    }
                                    if let Some(wm) = hit.work_mode {
                                        s.work_mode = wm;
                                    }
                                    s.restore_permission(hit.saved_perm.as_deref());
                                    s.token_count = hit.token_count;
                                    s.turns = hit.turns;
                                    s.tasks = hit.tasks;
                                    s.is_streaming = false;
                                    s.set_pending_interaction(None);
                                    s.recovery_notice = None;
                                    s.status_banner = None;
                                    s.sync_markdown_images_for_turns();
                                });
                            }

                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let sid = session_id.clone();
                            let tc = Arc::clone(&thread_cache);
                            let ev_tx = worker_ev_tx.clone();
                            let scope = current_git_scope;
                            select_thread_task = Some(tokio::spawn(async move {
                                let hydrated = hydrate_thread(
                                    &c,
                                    &u,
                                    &sid,
                                    Selected::epoch(&h, epoch),
                                    tc,
                                )
                                .await;
                                let wd_for_git = hydrated.working_dir.clone();
                                let _ = ev_tx.send(WorkerEvent::ThreadHydrated {
                                    session_id: sid,
                                    epoch,
                                    hydrated,
                                });
                                refresh_git(&c, &u, wd_for_git.as_deref(), scope, &h).await;
                            }));
                        }
                        UiCommand::DeleteThread { session_id } => {
                            thread_cache.lock().await.remove(&session_id);
                            {
                                let mut sid_guard = current_session_id.lock().await;
                                if sid_guard.as_deref() == Some(session_id.as_str()) {
                                    *sid_guard = None;
                                    if let Some(task) = select_thread_task.take() {
                                        task.abort();
                                    }
                                    active_select_epoch = None;
                                }
                            }
                            match client
                                .delete(format!("{url}/api/sessions/{session_id}"))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(|s, _| s.status_banner = None);
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner = Some(format!(
                                            "Failed to delete thread ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Failed to delete thread: {msg}"));
                                    });
                                }
                            }
                            refresh_sessions(&client, url, &handle).await;
                        }
                        UiCommand::NewThread { project_id } => {
                            if let Some(task) = select_thread_task.take() {
                                task.abort();
                            }
                            active_select_epoch = None;
                            *current_session_id.lock().await = None;
                            current_working_dir =
                                lookup_project_root(&client, url, project_id.as_deref()).await;
                            let dk = draft_key_for_context(None, current_working_dir.as_deref());
                            let _ = sync_tx.send(SyncCommand::SubscribeDraft { draft_key: dk });
                            let wd_ui = current_working_dir.clone();
                            handle.update(move |s, _| {
                                s.active_directory = wd_ui;
                            });
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                            });
                        }
                        UiCommand::SelectModel {
                            model_id,
                            model_key,
                        } => {
                            let valid_key =
                                model_key.filter(|k| model_key_matches(&model_id, k));
                            current_model = Some(model_id.clone());
                            current_model_key = valid_key.clone();
                            let mut payload = json!({ "model": model_id });
                            if let Some(key) = valid_key {
                                payload["model_key"] = key;
                            }
                            match client
                                .put(format!("{url}/api/models/current"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(|s, _| s.status_banner = None);
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Could not switch model ({status}): {err}"));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Could not switch model: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SetPermissionMode { mode } => {
                            current_permission_mode = Some(mode);
                        }
                        UiCommand::SetWorkMode { mode } => {
                            current_work_mode = mode;
                        }
                        UiCommand::SetThinkingLevel { level } => {
                            current_thinking = level;
                            handle.update(move |s, _| {
                                s.thinking_level = level;
                                let snapshot = crate::prefs::snapshot_ui_prefs(s);
                                crate::prefs::save_ui_prefs(&snapshot);
                            });
                        }
                        UiCommand::SetFastMode { enabled } => {
                            current_fast_mode = enabled;
                        }
                        UiCommand::SearchThreads { query } => {
                            search_threads(&client, url, &query, &handle).await;
                        }
                        UiCommand::CancelStream { session_id } => {
                            if let Some(task) = active_stream.take() {
                                task.abort();
                            }
                            let resolved_sid = match session_id {
                                Some(sid) if !sid.trim().is_empty() => Some(sid),
                                _ => current_session_id.lock().await.clone(),
                            };
                            if let Some(sid) = resolved_sid {
                                let _ = client
                                    .post(format!("{url}/api/sessions/{sid}/cancel"))
                                    .timeout(Duration::from_secs(3))
                                    .send()
                                    .await;
                                refresh_sessions(&client, url, &handle).await;
                                refresh_child_agents(
                                    &client,
                                    url,
                                    &sid,
                                    Selected::session(&handle, &sid),
                                )
                                .await;
                            }
                        }
                        UiCommand::ApproveTool {
                            session_id,
                            tool_call_id,
                            approved,
                        } => {
                            let resolved_sid = if session_id.trim().is_empty() {
                                current_session_id.lock().await.clone().unwrap_or_default()
                            } else {
                                session_id
                            };
                            if !resolved_sid.is_empty() {
                                let _ = client
                                    .post(format!("{url}/api/sessions/{resolved_sid}/tool-approval"))
                                    .json(&json!({
                                        "tool_call_id": tool_call_id,
                                        "approved": approved,
                                    }))
                                    .send()
                                    .await;
                            }
                        }
                        UiCommand::SubmitToolResult {
                            epoch,
                            session_id,
                            tool_call_id,
                            result,
                        } => {
                            if let Some(task) = active_stream.take() {
                                task.abort();
                            }
                            let resolved_sid = if session_id.trim().is_empty() {
                                current_session_id.lock().await.clone().unwrap_or_default()
                            } else {
                                session_id
                            };
                            if resolved_sid.is_empty() {
                                Selected::epoch(&handle, epoch).update(|s, _| {
                                    s.finish_stream();
                                    s.status_banner = Some(
                                        "Cannot continue interactive prompt: missing session ID."
                                            .to_string(),
                                    );
                                });
                                continue;
                            }
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let shared_sid = Arc::clone(&current_session_id);
                            let tc = Arc::clone(&thread_cache);
                            let sse_tracker = local_sse.clone();
                            let ev_tx = worker_ev_tx.clone();
                            tc.lock().await.remove(&resolved_sid);
                            let thinking = current_thinking;
                            let fast_mode = current_fast_mode;
                            let permission_mode = current_permission_mode;
                            active_stream = Some(tokio::spawn(async move {
                                let guard = sse_tracker.acquire(Some(resolved_sid.clone()));
                                stream_tool_result_continuation(
                                    &c,
                                    &u,
                                    resolved_sid,
                                    tool_call_id,
                                    result,
                                    thinking,
                                    fast_mode,
                                    permission_mode,
                                    shared_sid,
                                    Selected::epoch(&h, epoch),
                                    tc,
                                    guard,
                                    ev_tx,
                                )
                                .await;
                            }));
                        }
                        UiCommand::RunSchedule { schedule_id } => {
                            let _ = client
                                .post(format!("{url}/api/schedules/{schedule_id}/run"))
                                .send()
                                .await;
                            let _ = refresh_workspace(&client, url, &handle).await;
                        }
                        UiCommand::ToggleSchedulePause { schedule_id, pause } => {
                            let action = if pause { "pause" } else { "resume" };
                            let _ = client
                                .post(format!("{url}/api/schedules/{schedule_id}/{action}"))
                                .send()
                                .await;
                            refresh_schedules(&client, url, &handle).await;
                        }
                        UiCommand::SaveProviderKey {
                            provider_id,
                            api_key,
                        } => {
                            match client
                                .post(format!("{url}/api/credentials/{provider_id}"))
                                .json(&json!({ "api_key": api_key }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Saved API key for {provider_id} and refreshed models."
                                        ));
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                    let catalog = refresh_models(&client, url, &handle, true).await;
                                    sync_worker_model(
                                        &catalog,
                                        &mut current_model,
                                        &mut current_model_key,
                                        &mut current_thinking,
                                    );
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err_txt = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed saving key ({status}): {err_txt}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!("Request error: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SaveLocalProvider {
                            provider_id,
                            base_url,
                            api_key,
                            context_window,
                        } => {
                            let payload = json!({
                                "base_url": base_url,
                                "api_key": api_key,
                                "context_window": context_window,
                            });
                            match client
                                .post(format!("{url}/api/credentials/{provider_id}"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let status_body = resp.json::<WireProviderStatus>().await.ok();
                                    let notice = match status_body {
                                        Some(st) if st.connection_error.is_some() => format!(
                                            "Saved {} endpoint, but daemon unreachable: {}",
                                            st.name,
                                            st.connection_error.unwrap_or_default()
                                        ),
                                        Some(st) => {
                                            let count = st.discovered_models.unwrap_or(0);
                                            format!(
                                                "Connected {} ({} model{} discovered).",
                                                st.name,
                                                count,
                                                if count == 1 { "" } else { "s" }
                                            )
                                        }
                                        None => format!("Saved local endpoint for {provider_id}."),
                                    };
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(notice);
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                    let catalog = refresh_models(&client, url, &handle, false).await;
                                    sync_worker_model(
                                        &catalog,
                                        &mut current_model,
                                        &mut current_model_key,
                                        &mut current_thinking,
                                    );
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err_txt = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed connecting {provider_id} ({status}): {err_txt}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!("Request error: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::DeleteProviderKey { provider_id } => {
                            let _ = client
                                .delete(format!("{url}/api/credentials/{provider_id}"))
                                .send()
                                .await;
                            handle.update(move |s, _| {
                                s.settings_notice =
                                    Some(format!("Removed API key for {provider_id}."));
                            });
                            refresh_settings_data(&client, url, &handle).await;
                            let catalog = refresh_models(&client, url, &handle, true).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                        }
                        UiCommand::StartProviderOAuth { provider_id } => {
                            let mut payload = json!({ "provider": provider_id });
                            if provider_id == "openai" {
                                payload["flow_type"] = json!("browser");
                            }
                            match client
                                .post(format!("{url}/api/auth/oauth/start"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let body = resp.json::<Value>().await.ok();
                                    let paste_code = body
                                        .as_ref()
                                        .and_then(|v| v.get("paste_code"))
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false);
                                    let auth_url = body
                                        .as_ref()
                                        .and_then(|v| v.get("auth_url"))
                                        .and_then(Value::as_str)
                                        .map(str::trim)
                                        .filter(|u| !u.is_empty())
                                        .map(ToOwned::to_owned);
                                    if let Some(ref open_url) = auth_url {
                                        let _ = std::process::Command::new("xdg-open")
                                            .arg(open_url)
                                            .spawn();
                                    }
                                    if paste_code {
                                        let pid_ui = provider_id.clone();
                                        handle.update(move |s, _| {
                                            s.oauth_paste_provider_id = Some(pid_ui.clone());
                                            s.oauth_code_input = TextEdit::new("");
                                            s.settings_notice = Some(format!(
                                                "Browser opened for {pid_ui}. Complete login, copy the authorization code, and paste it below."
                                            ));
                                            s.status_banner = None;
                                        });
                                    } else {
                                        let pid_ui = provider_id.clone();
                                        handle.update(move |s, _| {
                                            s.oauth_paste_provider_id = None;
                                            s.settings_notice = Some(format!(
                                                "Browser sign-in opened for {pid_ui}. Complete login in your browser…"
                                            ));
                                            s.status_banner = None;
                                        });
                                        // Poll OAuth completion in the background and auto-refresh providers + models.
                                        let poll_client = client.clone();
                                        let poll_url = url.clone();
                                        let poll_handle = handle.clone();
                                        let poll_pid = provider_id.clone();
                                        tokio::spawn(async move {
                                            for _ in 0..90 {
                                                tokio::time::sleep(Duration::from_secs(2)).await;
                                                let Ok(r) = poll_client
                                                    .get(format!(
                                                        "{poll_url}/api/auth/oauth/status/{poll_pid}"
                                                    ))
                                                    .send()
                                                    .await
                                                else {
                                                    break;
                                                };
                                                if !r.status().is_success() {
                                                    break;
                                                }
                                                let Ok(st) = r.json::<Value>().await else {
                                                    break;
                                                };
                                                let active = st
                                                    .get("flow_active")
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false);
                                                if !active {
                                                    let has_tok = st
                                                        .get("has_token")
                                                        .and_then(Value::as_bool)
                                                        .unwrap_or(false);
                                                    let completed = st
                                                        .get("completed")
                                                        .and_then(Value::as_bool)
                                                        .unwrap_or(false);
                                                    let err_msg = st
                                                        .get("error")
                                                        .and_then(Value::as_str)
                                                        .map(ToOwned::to_owned);
                                                    refresh_settings_data(
                                                        &poll_client,
                                                        &poll_url,
                                                        &poll_handle,
                                                    )
                                                    .await;
                                                    let _ = refresh_models(
                                                        &poll_client,
                                                        &poll_url,
                                                        &poll_handle,
                                                        true,
                                                    )
                                                    .await;
                                                    let msg = if let Some(err) = err_msg {
                                                        err
                                                    } else if completed || has_tok {
                                                        format!(
                                                            "✓ Signed in to {poll_pid}! Credentials saved and live models refreshed."
                                                        )
                                                    } else {
                                                        format!(
                                                            "OAuth flow for {poll_pid} ended without a token. Try again."
                                                        )
                                                    };
                                                    poll_handle.update(move |s, _| {
                                                        s.settings_notice = Some(msg);
                                                    });
                                                    break;
                                                }
                                            }
                                        });
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "OAuth sign-in failed for {provider_id} ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "OAuth sign-in request failed for {provider_id}: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::SubmitOAuthCode { provider_id, code } => {
                            let (clean_code, state_part) = match code.split_once('#') {
                                Some((c, st)) => {
                                    (c.trim().to_string(), Some(st.trim().to_string()))
                                }
                                None => (code.trim().to_string(), None),
                            };
                            let mut payload = json!({
                                "provider": provider_id,
                                "code": clean_code,
                            });
                            if let Some(st) = state_part.filter(|s| !s.is_empty()) {
                                payload["state"] = json!(st);
                            }
                            match client
                                .post(format!("{url}/api/auth/oauth/exchange"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let pid_ui = provider_id.clone();
                                    handle.update(move |s, _| {
                                        s.oauth_paste_provider_id = None;
                                        s.oauth_code_input = TextEdit::new("");
                                        s.settings_notice = Some(format!(
                                            "Signed in to {pid_ui} and refreshed live models."
                                        ));
                                        s.status_banner = None;
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                    let catalog = refresh_models(&client, url, &handle, true).await;
                                    sync_worker_model(
                                        &catalog,
                                        &mut current_model,
                                        &mut current_model_key,
                                        &mut current_thinking,
                                    );
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Code exchange failed for {provider_id} ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Code exchange request failed for {provider_id}: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::RefreshSkills => {
                            let _ = client
                                .post(format!("{url}/api/skills/refresh"))
                                .send()
                                .await;
                            refresh_settings_data(&client, url, &handle).await;
                        }
                        UiCommand::ToggleSkill { name, enabled } => {
                            let target_url = url::Url::parse(&format!("{url}/api/skills"))
                                .ok()
                                .and_then(|mut parsed| {
                                    parsed
                                        .path_segments_mut()
                                        .ok()?
                                        .push(&name)
                                        .push("policy");
                                    Some(parsed.to_string())
                                })
                                .unwrap_or_else(|| format!("{url}/api/skills/{name}/policy"));
                            match client
                                .post(target_url)
                                .json(&json!({ "enabled": enabled }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    refresh_settings_data(&client, url, &handle).await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let detail = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to update skill {name} ({status}): {detail}"
                                        ));
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed to update skill {name}: {msg}"
                                        ));
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                }
                            }
                        }
                        UiCommand::RefreshGit => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                            });
                        }
                        UiCommand::SetGitScope { scope } => {
                            current_git_scope = scope;
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                            });
                        }
                        UiCommand::SwitchWorkspaceDir { path } => {
                            let cleaned = path.trim().to_string();
                            if cleaned.is_empty() {
                                continue;
                            }
                            current_working_dir = Some(cleaned.clone());
                            let c = client.clone();
                            let u = url.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_git(&c, &u, Some(cleaned.as_str()), scope, &h).await;
                            });
                        }
                        UiCommand::InitGitRepo => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .post(format!("{u}/api/git/init"))
                                    .json(&json!({
                                        "path": wd,
                                        "default_branch": "main",
                                        "seed_gitignore": true,
                                    }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        let notice = resp
                                            .json::<WireGitInitResponse>()
                                            .await
                                            .map(|r| {
                                                if r.already_initialized {
                                                    format!("Repository ready on {}", r.branch)
                                                } else {
                                                    format!("Initialized Git repository on {}", r.branch)
                                                }
                                            })
                                            .unwrap_or_else(|_| "Initialized Git repository".to_string());
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = None;
                                            s.git_notice = Some(notice);
                                        });
                                        refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                    }
                                    Ok(resp) => {
                                        let err = extract_error_body(resp).await;
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(err);
                                        });
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(msg);
                                        });
                                    }
                                }
                            });
                        }
                        UiCommand::FetchGitRepo => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .post(format!("{u}/api/git/fetch"))
                                    .json(&json!({ "path": wd }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        let fetched = resp
                                            .json::<WireGitFetchResponse>()
                                            .await
                                            .map(|r| r.fetched)
                                            .unwrap_or(true);
                                        let notice = if fetched {
                                            "Synced remote refs.".to_string()
                                        } else {
                                            "No remote configured.".to_string()
                                        };
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = None;
                                            s.git_notice = Some(notice);
                                        });
                                        refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                    }
                                    Ok(resp) => {
                                        let err = extract_error_body(resp).await;
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(err);
                                        });
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(msg);
                                        });
                                    }
                                }
                            });
                        }
                        UiCommand::DraftGitShipMessage => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let model = current_model.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .post(format!("{u}/api/git/ship/message"))
                                    .json(&json!({
                                        "path": wd,
                                        "model": model,
                                    }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        if let Ok(body) = resp.json::<WireGitShipMessageResponse>().await {
                                            h.update(move |s, _| {
                                                s.git_ship_drafting = false;
                                                if s.git_ship_message.text.trim().is_empty()
                                                    || !s.git_ship_busy
                                                {
                                                    s.git_ship_message = TextEdit::new(body.message);
                                                }
                                            });
                                            return;
                                        }
                                    }
                                    _ => {}
                                }
                                h.update(|s, _| {
                                    s.git_ship_drafting = false;
                                });
                            });
                        }
                        UiCommand::ShipGitChanges {
                            message,
                            mode_pr,
                            cleanup_worktree,
                        } => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let model = current_model.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            let ev_tx = worker_ev_tx.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .post(format!("{u}/api/git/ship"))
                                    .json(&json!({
                                        "path": wd,
                                        "message": message,
                                        "mode": if mode_pr { "pull_request" } else { "direct_main" },
                                        "cleanup_worktree": cleanup_worktree,
                                        "model": model,
                                    }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        if let Ok(body) = resp.json::<WireGitShipResponse>().await {
                                            let notice = match body.pr_url {
                                                Some(ref pr) => format!("{} ({pr})", body.summary),
                                                None => body.summary,
                                            };
                                            let next_dir = body.new_working_dir;
                                            h.update(move |s, _| {
                                                s.git_ship_busy = false;
                                                s.git_ship_open = false;
                                                s.git_ship_message = TextEdit::new("");
                                                s.git_error = None;
                                                s.git_notice = Some(notice);
                                            });
                                            if let Some(dir) = next_dir {
                                                let _ = ev_tx.send(WorkerEvent::WorkspaceDirChanged {
                                                    path: dir,
                                                });
                                            } else {
                                                refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                            }
                                        } else {
                                            h.update(|s, _| {
                                                s.git_ship_busy = false;
                                                s.git_ship_open = false;
                                                s.git_notice = Some("Shipped changes.".to_string());
                                            });
                                            refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                        }
                                    }
                                    Ok(resp) => {
                                        let err = extract_error_body(resp).await;
                                        h.update(move |s, _| {
                                            s.git_ship_busy = false;
                                            s.git_error = Some(err);
                                        });
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        h.update(move |s, _| {
                                            s.git_ship_busy = false;
                                            s.git_error = Some(msg);
                                        });
                                    }
                                }
                            });
                        }
                        UiCommand::CheckoutGitBranch { branch } => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .post(format!("{u}/api/git/checkout"))
                                    .json(&json!({
                                        "branch": branch,
                                        "path": wd,
                                    }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = None;
                                            s.git_notice = Some(format!("Switched to {branch}"));
                                        });
                                        refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                    }
                                    Ok(resp) => {
                                        let err = extract_error_body(resp).await;
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(err);
                                        });
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(msg);
                                        });
                                    }
                                }
                            });
                        }
                        UiCommand::CreateGitWorktree { name } => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let h = handle.clone();
                            let ev_tx = worker_ev_tx.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .post(format!("{u}/api/git/worktrees"))
                                    .json(&json!({
                                        "name": name,
                                        "path": wd,
                                    }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        if let Ok(body) =
                                            resp.json::<WireGitCreateWorktreeResponse>().await
                                        {
                                            let notice =
                                                format!("Created worktree {}", body.branch);
                                            h.update(move |s, _| {
                                                s.git_busy = false;
                                                s.git_switcher_open = false;
                                                s.git_new_worktree_input = TextEdit::new("");
                                                s.git_error = None;
                                                s.git_notice = Some(notice);
                                            });
                                            let _ = ev_tx.send(WorkerEvent::WorkspaceDirChanged {
                                                path: body.worktree_path,
                                            });
                                        } else {
                                            h.update(|s, _| s.git_busy = false);
                                        }
                                    }
                                    Ok(resp) => {
                                        let err = extract_error_body(resp).await;
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(err);
                                        });
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(msg);
                                        });
                                    }
                                }
                            });
                        }
                        UiCommand::RemoveGitWorktree { worktree_path } => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                let res = c
                                    .delete(format!("{u}/api/git/worktrees"))
                                    .json(&json!({
                                        "worktree_path": worktree_path,
                                        "path": wd,
                                        "delete_branch": true,
                                        "force": false,
                                    }))
                                    .send()
                                    .await;
                                match res {
                                    Ok(resp) if resp.status().is_success() => {
                                        let removed = resp
                                            .json::<WireGitRemoveWorktreeResponse>()
                                            .await
                                            .map(|r| r.removed_path)
                                            .unwrap_or(worktree_path);
                                        let name = removed
                                            .trim_end_matches('/')
                                            .rsplit('/')
                                            .next()
                                            .unwrap_or(&removed)
                                            .to_string();
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = None;
                                            s.git_notice = Some(format!("Removed worktree {name}"));
                                        });
                                        refresh_git(&c, &u, wd.as_deref(), scope, &h).await;
                                    }
                                    Ok(resp) => {
                                        let err = extract_error_body(resp).await;
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(err);
                                        });
                                    }
                                    Err(err) => {
                                        let msg = err.to_string();
                                        h.update(move |s, _| {
                                            s.git_busy = false;
                                            s.git_error = Some(msg);
                                        });
                                    }
                                }
                            });
                        }
                        UiCommand::LoadGitDiff { file_path } => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let scope = current_git_scope;
                            let h = handle.clone();
                            tokio::spawn(async move {
                                load_git_diff(&c, &u, wd.as_deref(), &file_path, scope, &h).await;
                            });
                        }
                        UiCommand::RefreshArtifacts => {
                            let c = client.clone();
                            let u = url.clone();
                            let wd = current_working_dir.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_artifacts(&c, &u, wd.as_deref(), &h).await;
                            });
                        }
                        UiCommand::LoadArtifact { report_id } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                load_artifact(&c, &u, &report_id, &h).await;
                            });
                        }
                        UiCommand::LoadArtifactFile { artifact_id, path } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let wd = current_working_dir.clone();
                            tokio::spawn(async move {
                                let resolved =
                                    resolve_desktop_workspace_path(&path, wd.as_deref());
                                load_artifact_file(&c, &u, &artifact_id, &resolved, &h).await;
                            });
                        }
                        UiCommand::OpenMarkdownLink { url: link_url } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let wd = current_working_dir.clone();
                            tokio::spawn(async move {
                                handle_open_markdown_link(&c, &u, &link_url, wd.as_deref(), &h)
                                    .await;
                            });
                        }
                        UiCommand::PromoteArtifactToMemory { report_id } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                promote_artifact_to_memory(&c, &u, &report_id, &h).await;
                            });
                        }
                        UiCommand::RunTerminalCommand { command } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let wd = current_working_dir.clone();
                            tokio::spawn(async move {
                                run_terminal_command(&c, &u, wd.as_deref(), command, &h).await;
                            });
                        }
                        UiCommand::RefreshProcesses => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_processes(&c, &u, &h).await;
                            });
                        }
                        UiCommand::KillProcess { process_id } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                let _ = c
                                    .post(format!("{u}/api/processes/{process_id}/kill"))
                                    .send()
                                    .await;
                                refresh_processes(&c, &u, &h).await;
                            });
                        }
                        UiCommand::OpenSubagent {
                            child_session_id,
                            title,
                        } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                load_subagent_transcript(&c, &u, &child_session_id, &title, &h)
                                    .await;
                            });
                        }
                        UiCommand::RefreshSubagents { session_id } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                refresh_child_agents(
                                    &c,
                                    &u,
                                    &session_id,
                                    Selected::session(&h, &session_id),
                                )
                                .await;
                            });
                        }
                        UiCommand::FetchMarkdownImage { src, resolved_path } => {
                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            tokio::spawn(async move {
                                fetch_markdown_image(&c, &u, src, &resolved_path, &h).await;
                            });
                        }
                        UiCommand::SaveUiPrefs
                        | UiCommand::CreateTerminal { .. }
                        | UiCommand::CloseTerminal { .. }
                        | UiCommand::TerminalInput { .. }
                        | UiCommand::TerminalResize { .. }
                        | UiCommand::TerminalScroll { .. }
                        | UiCommand::TerminalClear { .. }
                        | UiCommand::ReconnectTerminal { .. }
                        | UiCommand::OpenExternalGhostty { .. }
                        | UiCommand::OpenNativeWebView { .. }
                        | UiCommand::RefreshPreview
                        | UiCommand::PreviewArtifactInBrowser { .. }
                        | UiCommand::BrowserNavigate { .. }
                        | UiCommand::BrowserSelectTab { .. }
                        | UiCommand::BrowserCloseTab { .. }
                        | UiCommand::BrowserBack
                        | UiCommand::BrowserForward
                        | UiCommand::BrowserReload
                        | UiCommand::BrowserTakeControl { .. }
                        | UiCommand::BrowserToggleViewport { .. }
                        | UiCommand::BrowserResize { .. }
                        | UiCommand::ArtifactResize { .. }
                        | UiCommand::BrowserMouseEvent { .. }
                        | UiCommand::BrowserKeyEvent { .. }
                        | UiCommand::UpdateDraft { .. } => {}
                        UiCommand::CancelQueuedInput {
                            session_id,
                            input_id,
                        } => {
                            let resolved_sid = if session_id.trim().is_empty() {
                                current_session_id.lock().await.clone().unwrap_or_default()
                            } else {
                                session_id
                            };
                            if resolved_sid.is_empty() {
                                continue;
                            }
                            match client
                                .delete(format!(
                                    "{url}/api/sessions/{resolved_sid}/queue/{input_id}"
                                ))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    refresh_queue(&client, url, &resolved_sid, &handle).await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner = Some(format!(
                                            "Could not cancel queued follow-up ({status}): {err}"
                                        ));
                                    });
                                    refresh_queue(&client, url, &resolved_sid, &handle).await;
                                }
                                Err(err) => {
                                    let msg = format!("Could not cancel queued follow-up: {err}");
                                    handle.update(move |s, _| {
                                        s.status_banner = Some(msg);
                                    });
                                    refresh_queue(&client, url, &resolved_sid, &handle).await;
                                }
                            }
                        }
                        UiCommand::SendMessage {
                            prompt,
                            epoch,
                            session_id,
                            permission,
                            queued,
                            steer,
                        } => {
                            if steer {
                                let resolved_sid = match session_id {
                                    Some(sid) if !sid.trim().is_empty() => Some(sid),
                                    _ => current_session_id.lock().await.clone(),
                                };
                                let Some(sid) = resolved_sid else {
                                    Selected::epoch(&handle, epoch).update(|s, _| {
                                        s.reject_submit(
                                            "Wait for the session before steering a live turn."
                                                .to_string(),
                                        );
                                    });
                                    continue;
                                };
                                let resp = client
                                    .post(format!("{url}/api/chat/steer"))
                                    .json(&json!({
                                        "session_id": sid,
                                        "message": prompt,
                                    }))
                                    .send()
                                    .await;
                                match resp {
                                    Ok(r) if r.status().is_success() => {
                                        Selected::epoch(&handle, epoch).update(move |s, _| {
                                            s.accept_steer(prompt);
                                        });
                                    }
                                    Ok(r) => {
                                        let status = r.status();
                                        let err = extract_error_body(r).await;
                                        Selected::epoch(&handle, epoch).update(move |s, _| {
                                            s.reject_submit(format!(
                                                "Live steer rejected ({status}): {err}"
                                            ));
                                        });
                                    }
                                    Err(err) => {
                                        Selected::epoch(&handle, epoch).update(move |s, _| {
                                            s.reject_submit(format!(
                                                "Live steer failed: {err}"
                                            ));
                                        });
                                    }
                                }
                                continue;
                            }
                            if queued {
                                if let Some(sid) = session_id {
                                    let req = EnqueueInputRequest {
                                        content: json!(prompt),
                                        client_turn_id: None,
                                    };
                                    let receipt = async {
                                        client.post(format!("{url}/api/sessions/{sid}/queue")).json(&req).send().await?.error_for_status()?.json::<mitsuro_protocol::QueuedInputDto>().await
                                    }.await;
                                    Selected::epoch(&handle, epoch).update(move |s, _| match receipt {
                                        Ok(item) if item.session_id == sid && item.content == req.content => {
                                            s.accept_submit(prompt, true);
                                            s.queued_inputs.retain(|q| q.id != item.id);
                                            s.queued_inputs.push(item);
                                        }
                                        Ok(_) => s.reject_submit("Queue receipt did not match this follow-up.".into()),
                                        Err(err) => s.reject_submit(format!("Follow-up not acknowledged: {err}")),
                                    });
                                }
                                continue;
                            }

                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let shared_sid = Arc::clone(&current_session_id);
                            let tc = Arc::clone(&thread_cache);
                            let sse_tracker = local_sse.clone();
                            let ev_tx = worker_ev_tx.clone();
                            if let Some(ref sid) = session_id {
                                tc.lock().await.remove(sid);
                            }
                            let safe_key = current_model.as_deref().and_then(|m| {
                                current_model_key
                                    .as_ref()
                                    .filter(|k| model_key_matches(m, k))
                                    .cloned()
                            });
                            let initial_sid = session_id.clone();
                            let params = ChatTurnParams {
                                session_id,
                                working_dir: current_working_dir.clone(),
                                model: current_model.clone(),
                                model_key: safe_key,
                                thinking: current_thinking,
                                work_mode: current_work_mode,
                                permission_mode: permission,
                                fast_mode: current_fast_mode,
                            };

                            active_stream = Some(tokio::spawn(async move {
                                let guard = sse_tracker.acquire(initial_sid);
                                stream_chat_turn(
                                    &c,
                                    &u,
                                    params,
                                    prompt,
                                    shared_sid,
                                    Selected::epoch(&h, epoch),
                                    tc,
                                    guard,
                                    ev_tx,
                                )
                                .await;
                            }));
                        }
                    }
                        }
                    }
                }
            });
        })
        .ok();

    tx
}

struct ModelCatalogSnapshot {
    options: Vec<ModelOption>,
    default_model: Option<String>,
    default_key: Option<Value>,
}

fn model_key_matches(model_id: &str, key: &Value) -> bool {
    key.get("model_id").and_then(Value::as_str) == Some(model_id)
}

fn sync_worker_model(
    catalog: &ModelCatalogSnapshot,
    current_model: &mut Option<String>,
    current_model_key: &mut Option<Value>,
    current_thinking: &mut ThinkingLevelUi,
) {
    let mut model_changed = false;
    if let Some(ref cur_id) = *current_model {
        if let Some(opt) = catalog.options.iter().find(|o| o.id == *cur_id) {
            let valid = current_model_key
                .as_ref()
                .is_some_and(|k| model_key_matches(cur_id, k));
            if !valid {
                *current_model_key = opt.key.clone();
            }
            *current_thinking =
                MitsuroUiState::normalize_thinking_for_model(*current_thinking, opt);
            return;
        }
        // Current model is no longer in the configured catalog — fall back to catalog default.
        if catalog.default_model.is_some() {
            *current_model = catalog.default_model.clone();
            *current_model_key = catalog.default_key.clone();
            model_changed = true;
        }
    } else if catalog.default_model.is_some() {
        *current_model = catalog.default_model.clone();
        *current_model_key = catalog.default_key.clone();
        model_changed = true;
    }

    if let Some(ref cur_id) = *current_model {
        if current_model_key
            .as_ref()
            .is_some_and(|k| !model_key_matches(cur_id, k))
        {
            *current_model_key = None;
        }
        if let Some(opt) = catalog.options.iter().find(|o| o.id == *cur_id) {
            if model_changed && crate::prefs::load_ui_prefs().thinking_level.is_none() {
                if let Some(default) = opt.default_reasoning_level {
                    *current_thinking = MitsuroUiState::normalize_thinking_for_model(default, opt);
                    return;
                }
            }
            *current_thinking =
                MitsuroUiState::normalize_thinking_for_model(*current_thinking, opt);
        }
    }
}

fn folder_name_from_path(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    std::path::Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| trimmed.to_string())
}

async fn extract_error_body(resp: reqwest::Response) -> String {
    let raw = resp.text().await.unwrap_or_default();
    if let Ok(json) = serde_json::from_str::<Value>(&raw) {
        if let Some(msg) = json
            .get("error")
            .or_else(|| json.get("message"))
            .and_then(Value::as_str)
        {
            return msg.to_string();
        }
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "Request rejected by server".to_string()
    } else {
        trimmed.chars().take(200).collect()
    }
}

async fn browse_directory(
    client: &reqwest::Client,
    base_url: &str,
    path: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut req = client.get(format!("{base_url}/api/files/browse"));
    if let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) {
        req = req.query(&[("path", p)]);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => match resp.json::<WireBrowseResponse>().await {
            Ok(data) => {
                let entries = data
                    .directories
                    .into_iter()
                    .map(|d| BrowseDirEntry {
                        name: d.name,
                        path: d.path,
                    })
                    .collect();
                handle.update(move |s, _| {
                    s.folder_browse_current = data.current;
                    s.folder_browse_parent = data.parent;
                    s.folder_browse_entries = entries;
                    s.folder_browse_error = None;
                });
            }
            Err(err) => {
                let msg = format!("Failed to decode folder list: {err}");
                handle.update(move |s, _| s.folder_browse_error = Some(msg));
            }
        },
        Ok(resp) => {
            let status = resp.status();
            let err = extract_error_body(resp).await;
            let msg = format!("Browse failed ({status}): {err}");
            handle.update(move |s, _| s.folder_browse_error = Some(msg));
        }
        Err(err) => {
            let msg = format!("Browse failed: {err}");
            handle.update(move |s, _| s.folder_browse_error = Some(msg));
        }
    }
}

async fn refresh_models(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
    force_live: bool,
) -> ModelCatalogSnapshot {
    let empty = ModelCatalogSnapshot {
        options: Vec::new(),
        default_model: None,
        default_key: None,
    };
    let resp = if force_live {
        match client
            .post(format!("{base_url}/api/models/refresh"))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => resp,
            _ => {
                let Ok(resp) = client.get(format!("{base_url}/api/models")).send().await else {
                    return empty;
                };
                resp
            }
        }
    } else {
        let Ok(resp) = client.get(format!("{base_url}/api/models")).send().await else {
            return empty;
        };
        resp
    };
    if !resp.status().is_success() {
        return empty;
    }
    let Ok(list) = resp.json::<WireModelsList>().await else {
        return empty;
    };

    let options: Vec<ModelOption> = list
        .models
        .into_iter()
        .map(|m| {
            let provider_id = m
                .provider_id
                .as_ref()
                .and_then(|v| v.as_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| m.provider.to_ascii_lowercase());
            let levels = m
                .supported_reasoning_levels
                .iter()
                .filter(|lvl| !lvl.trim().eq_ignore_ascii_case("ultra"))
                .filter_map(|lvl| ThinkingLevelUi::from_wire(lvl))
                .collect();
            let default_reasoning_level = m
                .default_reasoning_level
                .as_deref()
                .filter(|lvl| !lvl.trim().eq_ignore_ascii_case("ultra"))
                .and_then(ThinkingLevelUi::from_wire);
            let reasoning_output_only = m
                .reasoning_control
                .as_deref()
                .is_some_and(|ctrl| ctrl.trim().eq_ignore_ascii_case("output_only"));
            ModelOption {
                id: m.id,
                display_name: m.display_name,
                provider: m.provider,
                provider_id,
                key: m.key,
                context_window: m.context_window,
                max_output: m.max_output,
                supports_thinking: m.supports_thinking,
                supported_reasoning_levels: levels,
                default_reasoning_level,
                reasoning_is_mandatory: m.reasoning_is_mandatory,
                reasoning_output_only,
                supports_fast_mode: m.supports_fast_mode,
            }
        })
        .collect();

    // Always resolve (default_model, default_key) as a matched pair from the catalog so
    // we never send a `model` ID paired with a different `model_key` (which triggers 400).
    let matched_default = list
        .default_model_key
        .as_ref()
        .and_then(|dk| {
            let key_mid = dk.get("model_id").and_then(Value::as_str);
            options
                .iter()
                .find(|opt| opt.key.as_ref() == Some(dk) || key_mid == Some(opt.id.as_str()))
        })
        .or_else(|| {
            list.default_model
                .as_deref()
                .and_then(|dm| options.iter().find(|opt| opt.id == dm))
        })
        .or_else(|| options.first());

    let (default_model, default_key) = if let Some(opt) = matched_default {
        (Some(opt.id.clone()), opt.key.clone())
    } else {
        let dm = list.default_model;
        let dk = list
            .default_model_key
            .filter(|k| dm.as_deref().is_some_and(|m| model_key_matches(m, k)));
        (dm, dk)
    };

    let options_ui = options.clone();
    let dm_ui = default_model.clone();
    let dk_ui = default_key.clone();
    handle.update(move |s, _| {
        s.models = options_ui;
        let active_valid = s
            .active_model
            .as_deref()
            .and_then(|cur| s.models.iter().find(|opt| opt.id == cur))
            .map(|opt| opt.key.clone());
        match active_valid {
            Some(matched_key) => {
                let key_ok = s.active_model.as_deref().is_some_and(|cur| {
                    s.active_model_key
                        .as_ref()
                        .is_some_and(|k| model_key_matches(cur, k))
                });
                if !key_ok {
                    s.active_model_key = matched_key;
                }
            }
            None => {
                if dm_ui.is_some() || s.active_model.is_none() {
                    s.active_model = dm_ui;
                    s.active_model_key = dk_ui;
                    if crate::prefs::load_ui_prefs().thinking_level.is_none() {
                        if let Some(default) = s
                            .selected_model_option()
                            .and_then(|opt| opt.default_reasoning_level)
                        {
                            s.thinking_level = default;
                        }
                    }
                }
            }
        }
        let _ = s.reconcile_thinking_level();
    });

    ModelCatalogSnapshot {
        options,
        default_model,
        default_key,
    }
}

async fn refresh_device_pairing(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) -> Option<PairingOverviewDto> {
    let resp = client
        .get(format!("{base_url}/api/device-pairing"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let overview = resp.json::<PairingOverviewDto>().await.ok()?;
    let pending = overview.pending.clone();
    let devices = overview.devices.clone();
    handle.update(move |s, _| {
        s.device_pairing.pending = pending;
        s.device_pairing.devices = devices;
    });
    Some(overview)
}

async fn refresh_settings_data(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let (creds_res, skills_res, mem_res, mcp_res, health_res, access_res, status_res, _) = tokio::join!(
        client.get(format!("{base_url}/api/credentials")).send(),
        client.get(format!("{base_url}/api/skills")).send(),
        client
            .get(format!("{base_url}/api/memories"))
            .query(&[("include_content", "true")])
            .send(),
        client.get(format!("{base_url}/api/mcp")).send(),
        client.get(format!("{base_url}/health")).send(),
        client.get(format!("{base_url}/api/server/access")).send(),
        client.get(format!("{base_url}/api/server/status")).send(),
        refresh_device_pairing(client, base_url, handle),
    );

    let local_endpoint = is_local_url(base_url);

    if let Ok(resp) = health_res {
        if resp.status().is_success() {
            if let Ok(health) = resp.json::<WireHealth>().await {
                let update_available = local_endpoint
                    && health
                        .version
                        .as_deref()
                        .is_some_and(|v| is_server_version_older(v, env!("CARGO_PKG_VERSION")));
                handle.update(move |s, _| {
                    s.server_runtime.version = health.version;
                    s.server_runtime.pid = health.pid;
                    s.server_runtime.update_available_local = update_available;
                    s.server_runtime.desktop_version = env!("CARGO_PKG_VERSION").to_string();
                });
            }
        }
    }

    if let Ok(resp) = access_res {
        if resp.status().is_success() {
            if let Ok(wire) = resp.json::<WireServerAccess>().await {
                handle.update(move |s, _| {
                    let prev = s
                        .server_access
                        .as_ref()
                        .and_then(|a| a.revealed_token.clone());
                    s.server_access = Some(wire.into_view(prev));
                });
            }
        }
    }

    if let Ok(resp) = status_res {
        if resp.status().is_success() {
            if let Ok(status) = resp.json::<WireServerStatus>().await {
                handle.update(move |s, _| {
                    s.server_runtime.active_agent_streams = status.active_agent_streams;
                });
            }
        }
    }

    if let Ok(resp) = creds_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireProviderStatus>>().await {
                let providers = list
                    .into_iter()
                    .map(|p| ProviderStatusView {
                        id: p.id,
                        name: p.name,
                        configured: p.configured,
                        has_oauth: p.has_oauth,
                        supports_oauth: p.supports_oauth,
                        is_local: p.is_local,
                        base_url: p.base_url,
                        default_base_url: p.default_base_url,
                        context_window: p.context_window,
                        has_api_key: p.has_api_key,
                    })
                    .collect();
                handle.update(move |s, _| s.providers = providers);
            }
        }
    }

    if let Ok(resp) = skills_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSkill>>().await {
                let skills = list
                    .into_iter()
                    .map(|sk| SkillSummaryView {
                        name: sk.name,
                        description: sk.description,
                        source: sk.source,
                        enabled: sk.enabled,
                    })
                    .collect();
                handle.update(move |s, _| s.skills = skills);
            }
        }
    }

    if let Ok(resp) = mem_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireMemoryList>().await {
                let memories = list
                    .memories
                    .into_iter()
                    .map(|mem| {
                        let preview = mem
                            .content_preview
                            .filter(|p| !p.trim().is_empty())
                            .unwrap_or_else(|| mem.content.chars().take(240).collect());
                        MemorySummaryView {
                            id: mem.id,
                            memory_type: mem.memory_type,
                            title: mem.title,
                            preview,
                            updated_at: compact_timestamp(&mem.updated_at),
                        }
                    })
                    .collect();
                handle.update(move |s, _| s.memories = memories);
            }
        }
    }

    if let Ok(resp) = mcp_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireMcpServer>>().await {
                let servers = list
                    .into_iter()
                    .map(|srv| McpServerView {
                        name: srv.name,
                        server_type: srv.server_type,
                        status: srv.status,
                        connected: srv.connected,
                        tool_count: srv.tool_count,
                        error: srv.error,
                    })
                    .collect();
                handle.update(move |s, _| s.mcp_servers = servers);
            }
        }
    }
}

async fn refresh_git(
    client: &reqwest::Client,
    base_url: &str,
    path: Option<&str>,
    scope: GitDiffScopeUi,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut status_req = client.get(format!("{base_url}/api/git/status"));
    let mut changes_req = client
        .get(format!("{base_url}/api/git/changes"))
        .query(&[("scope", scope.as_wire_str())]);
    if let Some(p) = path {
        status_req = status_req.query(&[("path", p)]);
        changes_req = changes_req.query(&[("path", p)]);
    }

    let (status_res, changes_res) = tokio::join!(status_req.send(), changes_req.send());
    let mut view = GitStatusView {
        scope,
        ..GitStatusView::default()
    };

    if let Ok(resp) = status_res {
        if resp.status().is_success() {
            if let Ok(st) = resp.json::<WireGitStatus>().await {
                view.in_repo = st.in_repo;
                view.repo_root = st.repo_root;
                view.main_repo_root = st.main_repo_root;
                view.branch = st.branch;
                view.default_branch = st.default_branch;
                view.upstream = st.upstream;
                view.has_remote = st.has_remote;
                view.is_unborn_head = st.is_unborn_head;
                view.is_linked_worktree = st.is_linked_worktree;
                view.pr_number = st.pr_number;
                view.ahead = st.ahead;
                view.behind = st.behind;
                view.staged = st.staged;
                view.modified = st.modified;
                view.untracked = st.untracked;
                view.conflicted = st.conflicted;
                view.total_changes = st.total_changes;
            }
        }
    }

    if let Ok(resp) = changes_res {
        if resp.status().is_success() {
            if let Ok(ch) = resp.json::<WireGitChanges>().await {
                view.in_repo |= ch.in_repo;
                view.base_ref = ch.base_ref;
                view.files = ch
                    .files
                    .into_iter()
                    .map(|f| GitChangedFileView {
                        path: f.path,
                        status: f.status,
                        additions: f.additions,
                        deletions: f.deletions,
                    })
                    .collect();
            }
        }
    }

    if view.in_repo {
        let mut br_req = client.get(format!("{base_url}/api/git/branches"));
        let mut wt_req = client.get(format!("{base_url}/api/git/worktrees"));
        if let Some(p) = path {
            br_req = br_req.query(&[("path", p)]);
            wt_req = wt_req.query(&[("path", p)]);
        }
        let (br_res, wt_res) = tokio::join!(br_req.send(), wt_req.send());
        if let Ok(resp) = br_res {
            if resp.status().is_success() {
                if let Ok(brs) = resp.json::<WireGitBranchesResponse>().await {
                    view.branches = brs
                        .branches
                        .into_iter()
                        .map(|b| GitBranchView {
                            name: b.name,
                            is_current: b.is_current,
                            upstream: b.upstream,
                            is_remote: b.is_remote,
                            checked_out_worktree: b.checked_out_worktree,
                        })
                        .collect();
                }
            }
        }
        if let Ok(resp) = wt_res {
            if resp.status().is_success() {
                if let Ok(wts) = resp.json::<WireGitWorktreesResponse>().await {
                    view.worktrees = wts
                        .worktrees
                        .into_iter()
                        .map(|w| GitWorktreeView {
                            path: w.path,
                            branch: w.branch,
                            head: w.head,
                            is_current: w.is_current,
                            is_main: w.is_main,
                        })
                        .collect();
                }
            }
        }
    }

    let first_file = view.files.first().map(|f| f.path.clone());
    handle.update(move |s, _| {
        s.git_file_diffs.clear();
        let keep_sel = s
            .selected_diff_file
            .as_deref()
            .is_some_and(|sel| view.files.iter().any(|f| f.path == sel));
        if !keep_sel {
            s.selected_diff_file = first_file;
        }
        s.git_scope = view.scope;
        s.git = view;
    });
}

async fn load_git_diff(
    client: &reqwest::Client,
    base_url: &str,
    path: Option<&str>,
    file_path: &str,
    scope: GitDiffScopeUi,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut req = client
        .get(format!("{base_url}/api/git/diff"))
        .query(&[("file", file_path), ("scope", scope.as_wire_str())]);
    if let Some(p) = path {
        req = req.query(&[("path", p)]);
    }
    let key = file_path.to_string();
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(diff) = resp.json::<WireGitFileDiff>().await {
                let view = GitFileDiffView {
                    path: diff.path,
                    patch: diff.patch,
                    binary: diff.binary,
                    truncated: diff.truncated,
                };
                handle.update(move |s, _| {
                    s.git_file_diffs.insert(key.clone(), view);
                    if s.loading_diff_file.as_deref() == Some(key.as_str()) {
                        s.loading_diff_file = None;
                    }
                });
                return;
            }
        }
        _ => {}
    }
    handle.update(move |s, _| {
        if s.loading_diff_file.as_deref() == Some(key.as_str()) {
            s.loading_diff_file = None;
        }
    });
}

async fn refresh_artifacts(
    client: &reqwest::Client,
    base_url: &str,
    project_dir: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut req = client.get(format!("{base_url}/api/reports"));
    if let Some(pd) = project_dir {
        req = req.query(&[("project_dir", pd)]);
    }
    if let Ok(resp) = req.send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireReportList>().await {
                let items = list
                    .reports
                    .into_iter()
                    .map(|r| ArtifactSummaryView {
                        id: r.id,
                        title: r.title,
                        summary: r.summary,
                        tags: r.tags,
                        created_at: compact_timestamp(&r.created_at),
                    })
                    .collect();
                handle.update(move |s, _| s.artifacts = items);
            }
        }
    }
}

async fn load_artifact(
    client: &reqwest::Client,
    base_url: &str,
    report_id: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client
        .get(format!("{base_url}/api/reports/{report_id}"))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(detail) = resp.json::<WireReportDetail>().await {
                let record_id = format!("report-{}", detail.id);
                let created_at = compact_timestamp(&detail.created_at);
                let content_cache = detail.content.clone();
                let sources_rec = detail.sources.clone();
                let tags_rec = detail.tags.clone();
                let summary_rec = detail.summary.clone();
                let title_rec = detail.title.clone();
                let view = ArtifactDetailView {
                    id: detail.id.clone(),
                    title: detail.title,
                    content: detail.content,
                    summary: detail.summary,
                    tags: detail.tags,
                    sources: detail.sources,
                    created_at: created_at.clone(),
                };
                handle.update(move |s, _| {
                    s.artifact_cache
                        .insert(record_id.clone(), content_cache.clone());
                    s.active_artifact = Some(view);
                    if let Some(ref mut rec) = s.active_artifact_record {
                        if rec.id == record_id {
                            rec.title = title_rec;
                            rec.summary = summary_rec;
                            rec.content = Some(content_cache);
                            rec.tags = tags_rec;
                            rec.sources = sources_rec;
                            rec.created_at = created_at;
                            rec.loading = false;
                        }
                    }
                });
                return;
            }
        }
    }
    let rid = format!("report-{report_id}");
    handle.update(move |s, _| {
        if let Some(ref mut rec) = s.active_artifact_record {
            if rec.id == rid {
                rec.loading = false;
            }
        }
    });
}

fn resolve_desktop_workspace_path(raw: &str, working_dir: Option<&str>) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("file://localhost/")
        .map(|rest| format!("/{rest}"))
        .or_else(|| trimmed.strip_prefix("file://").map(ToOwned::to_owned))
        .or_else(|| {
            trimmed
                .strip_prefix("sandbox:///")
                .map(|rest| format!("/{}", rest.trim_start_matches('/')))
        })
        .or_else(|| {
            trimmed
                .strip_prefix("sandbox://")
                .map(|rest| format!("/{}", rest.trim_start_matches('/')))
        })
        .unwrap_or_else(|| trimmed.to_string());
    let clean = stripped.split(['?', '#']).next().unwrap_or(&stripped).trim();
    if clean.starts_with('/') {
        return clean.to_string();
    }
    if let Some(dir) = working_dir.map(str::trim).filter(|d| !d.is_empty()) {
        let rel = clean.trim_start_matches("./");
        return format!("{}/{}", dir.trim_end_matches('/'), rel);
    }
    clean.to_string()
}

async fn mint_server_preview_grant(
    client: &reqwest::Client,
    base_url: &str,
    path: &str,
    working_dir: Option<&str>,
) -> Option<(String, String)> {
    let mut payload = json!({ "path": path });
    if let Some(wd) = working_dir.filter(|d| !d.is_empty()) {
        payload["root_dir"] = json!(wd);
    }
    let resp = client
        .post(format!("{base_url}/api/files/preview-grant"))
        .json(&payload)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.json::<Value>().await.ok()?;
    let rel_url = body.get("url").and_then(Value::as_str)?;
    let rel_download = body.get("download_url").and_then(Value::as_str).unwrap_or(rel_url);
    let base = base_url.trim_end_matches('/');
    let to_abs = |u: &str| {
        if u.starts_with("http://") || u.starts_with("https://") {
            u.to_string()
        } else {
            format!("{base}{}", if u.starts_with('/') { u.to_string() } else { format!("/{u}") })
        }
    };
    Some((to_abs(rel_url), to_abs(rel_download)))
}

async fn resolve_hosted_artifact_url(
    srv: &ArtifactHttpServer,
    client: &reqwest::Client,
    base_url: Option<&str>,
    artifact_id: &str,
    html: String,
    workspace_path: Option<&str>,
    working_dir: Option<&str>,
) -> String {
    if let Some(raw_path) = workspace_path {
        let resolved = resolve_desktop_workspace_path(raw_path, working_dir);
        let ext = resolved
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_video = matches!(ext.as_str(), "mp4" | "webm" | "mov" | "m4v" | "mkv");
        let is_pdf = ext == "pdf";
        let file_path = std::path::PathBuf::from(&resolved);
        if file_path.is_file() {
            if let Ok(canon_file) = std::fs::canonicalize(&file_path) {
                let mount_root = working_dir
                    .and_then(|wd| std::fs::canonicalize(wd).ok())
                    .filter(|wd| canon_file.starts_with(wd))
                    .or_else(|| canon_file.parent().map(std::path::Path::to_path_buf));
                if let Some(root) = mount_root {
                    if let Ok(rel) = canon_file.strip_prefix(&root) {
                        if let Some(hosted) =
                            srv.register_workspace_dir(artifact_id, root, rel).await
                        {
                            return if is_video {
                                format!("{hosted}?viewer=video")
                            } else {
                                hosted
                            };
                        }
                    }
                }
            }
        }
        if let Some(base) = base_url {
            if let Some((grant_url, _)) =
                mint_server_preview_grant(client, base, &resolved, working_dir).await
            {
                return if is_video {
                    format!("{grant_url}?viewer=video")
                } else if is_pdf {
                    format!("{grant_url}?viewer=pdf")
                } else {
                    grant_url
                };
            }
        }
    }
    srv.register(artifact_id, html).await
}

fn sanitize_download_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("download.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '_' | '-' | ' ' => c,
            _ => '_',
        })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']);
    if cleaned.is_empty() {
        "download.bin".to_string()
    } else {
        cleaned.to_string()
    }
}

fn format_download_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

async fn stream_download_to_downloads(
    client: &reqwest::Client,
    download_url: &str,
    file_name: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    use tokio::io::AsyncWriteExt;

    let safe_name = sanitize_download_filename(file_name);
    let downloads_dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(std::env::temp_dir);
    if let Err(err) = tokio::fs::create_dir_all(&downloads_dir).await {
        let msg = format!("Could not prepare Downloads folder for {safe_name}: {err}");
        handle.update(move |s, _| s.status_banner = Some(msg));
        return;
    }

    let dest_path = downloads_dir.join(&safe_name);
    let part_path = downloads_dir.join(format!("{safe_name}.part"));
    let start_msg = format!("Downloading {safe_name}…");
    handle.update(move |s, _| s.status_banner = Some(start_msg));

    let resp = match client.get(download_url).send().await {
        Ok(resp) if resp.status().is_success() => resp,
        Ok(resp) => {
            let msg = format!(
                "Download failed for {safe_name} (HTTP {}).",
                resp.status().as_u16()
            );
            handle.update(move |s, _| s.status_banner = Some(msg));
            return;
        }
        Err(err) => {
            let msg = format!("Download failed for {safe_name}: {err}");
            handle.update(move |s, _| s.status_banner = Some(msg));
            return;
        }
    };

    let total_bytes = resp.content_length();
    let mut file = match tokio::fs::File::create(&part_path).await {
        Ok(file) => file,
        Err(err) => {
            let msg = format!("Could not create download file for {safe_name}: {err}");
            handle.update(move |s, _| s.status_banner = Some(msg));
            return;
        }
    };

    let mut written: u64 = 0;
    let mut last_report = std::time::Instant::now();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                if let Err(err) = file.write_all(&bytes).await {
                    let _ = tokio::fs::remove_file(&part_path).await;
                    let msg = format!("Write error while saving {safe_name}: {err}");
                    handle.update(move |s, _| s.status_banner = Some(msg));
                    return;
                }
                written = written.saturating_add(bytes.len() as u64);
                if last_report.elapsed() >= Duration::from_millis(250) {
                    last_report = std::time::Instant::now();
                    let progress = match total_bytes {
                        Some(total) if total > 0 => format!(
                            "Downloading {safe_name}… {} / {} ({}%)",
                            format_download_bytes(written),
                            format_download_bytes(total),
                            (written.saturating_mul(100) / total).min(100)
                        ),
                        _ => format!("Downloading {safe_name}… {}", format_download_bytes(written)),
                    };
                    handle.update(move |s, _| s.status_banner = Some(progress));
                }
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                let msg = format!("Stream interrupted while downloading {safe_name}: {err}");
                handle.update(move |s, _| s.status_banner = Some(msg));
                return;
            }
        }
    }

    if let Err(err) = file.flush().await {
        let _ = tokio::fs::remove_file(&part_path).await;
        let msg = format!("Could not flush {safe_name}: {err}");
        handle.update(move |s, _| s.status_banner = Some(msg));
        return;
    }
    drop(file);

    if let Err(err) = tokio::fs::rename(&part_path, &dest_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        let msg = format!("Could not finalize {safe_name}: {err}");
        handle.update(move |s, _| s.status_banner = Some(msg));
        return;
    }

    let _ = std::process::Command::new("xdg-open")
        .arg(&downloads_dir)
        .spawn();
    let done_msg = format!(
        "Downloaded {safe_name} ({}) to {}",
        format_download_bytes(written),
        dest_path.display()
    );
    handle.update(move |s, _| s.status_banner = Some(done_msg));
}

async fn handle_open_markdown_link(
    client: &reqwest::Client,
    base_url: &str,
    raw_url: &str,
    working_dir: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
    {
        let _ = std::process::Command::new("xdg-open").arg(trimmed).spawn();
        return;
    }

    let resolved = resolve_desktop_workspace_path(trimmed, working_dir);
    let ext = resolved
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let file_name = resolved
        .rsplit('/')
        .next()
        .unwrap_or(&resolved)
        .to_string();

    // 1. Images -> open natively inside Desktop's full-screen lightbox.
    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico"
    ) {
        let local_path = std::path::Path::new(&resolved);
        let loaded = if local_path.is_file() {
            std::fs::read(local_path).ok().map(|bytes| {
                let mime = match ext.as_str() {
                    "jpg" | "jpeg" => "image/jpeg",
                    "gif" => "image/gif",
                    "webp" => "image/webp",
                    "bmp" => "image/bmp",
                    _ => "image/png",
                };
                (bytes, mime.to_string())
            })
        } else if let Ok(mut preview_url) = url::Url::parse(&format!("{base_url}/api/files/preview"))
        {
            preview_url.query_pairs_mut().append_pair("path", &resolved);
            match client.get(preview_url).timeout(Duration::from_secs(15)).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let mime = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("image/png")
                        .to_string();
                    resp.bytes().await.ok().map(|b| (b.to_vec(), mime))
                }
                _ => None,
            }
        } else {
            None
        };

        if let Some((bytes, mime)) = loaded {
            let src = resolved.clone();
            let alt = file_name.clone();
            handle.update(move |s, _| {
                s.open_image_lightbox_bytes(src, alt, bytes, &mime);
            });
            return;
        }
    }

    // 2. Downloadable binaries, installers, and archives -> reveal locally or stream straight to ~/Downloads.
    // PDFs and videos fall through to step 3 and open in-app inside the Artifact Inspector.
    if matches!(
        ext.as_str(),
        "apk"
            | "aab"
            | "ipa"
            | "dmg"
            | "appimage"
            | "deb"
            | "rpm"
            | "exe"
            | "msi"
            | "pck"
            | "iso"
            | "zip"
            | "tar"
            | "gz"
            | "gzip"
            | "tgz"
            | "7z"
            | "rar"
    ) {
        let local_path = std::path::Path::new(&resolved);
        if local_path.is_file() {
            let reveal_target = if matches!(
                ext.as_str(),
                "apk" | "aab" | "ipa" | "dmg" | "appimage" | "deb" | "rpm" | "exe" | "msi" | "pck" | "iso"
            ) {
                local_path.parent().unwrap_or(local_path)
            } else {
                local_path
            };
            let _ = std::process::Command::new("xdg-open").arg(reveal_target).spawn();
            let banner = format!("Located {file_name} at {resolved}");
            handle.update(move |s, _| {
                s.status_banner = Some(banner);
            });
            return;
        }
        if let Some((_, download_url)) =
            mint_server_preview_grant(client, base_url, &resolved, working_dir).await
        {
            stream_download_to_downloads(client, &download_url, &file_name, handle).await;
            return;
        }
        handle.update(move |s, _| {
            s.status_banner = Some(format!("Could not open {file_name}: file unavailable."));
        });
        return;
    }

    // 3. HTML galleries, SVG, Markdown, and source files -> open in Desktop's Artifact Inspector.
    let kind = mitsuro_ui::ArtifactKind::from_extension(&resolved)
        .unwrap_or(mitsuro_ui::ArtifactKind::Code);
    let record = mitsuro_ui::ArtifactRecord {
        id: format!("link-open-{resolved}"),
        title: file_name,
        summary: resolved.clone(),
        kind,
        language: ext,
        content: None,
        tags: vec!["workspace".to_string()],
        sources: vec![resolved.clone()],
        created_at: "Workspace file".to_string(),
        file_path: Some(resolved.clone()),
        origin: mitsuro_ui::ArtifactOrigin::WorkspaceFile { path: resolved },
        loading: false,
    };
    handle.update(move |s, _| {
        s.open_artifact(record);
    });
}

async fn load_artifact_file(
    client: &reqwest::Client,
    base_url: &str,
    artifact_id: &str,
    path: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut loaded_text: Option<String> = None;
    if let Ok(resp) = client
        .get(format!("{base_url}/api/files"))
        .query(&[("path", path)])
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<Value>().await {
                loaded_text = val
                    .get("content")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
            }
        }
    }
    if loaded_text.is_none() {
        // Fallback to direct local disk read if path is local.
        loaded_text = std::fs::read_to_string(path).ok();
    }
    let aid = artifact_id.to_string();
    let path_owned = path.to_string();
    handle.update(move |s, _| {
        if let Some(ref content) = loaded_text {
            s.artifact_cache.insert(aid.clone(), content.clone());
        }
        let mut preview_cmd = None;
        let dark = s.dark_override.unwrap_or(true);
        if let Some(ref mut rec) = s.active_artifact_record {
            if rec.id == aid {
                rec.loading = false;
                if let Some(content) = loaded_text {
                    rec.content = Some(content);
                    if matches!(
                        rec.kind,
                        mitsuro_ui::ArtifactKind::Html
                            | mitsuro_ui::ArtifactKind::Svg
                            | mitsuro_ui::ArtifactKind::React
                    ) {
                        let html = mitsuro_ui::build_artifact_html_document(rec, dark);
                        preview_cmd = Some((
                            rec.id.clone(),
                            rec.title.clone(),
                            html,
                            rec.file_path.clone().or_else(|| Some(path_owned.clone())),
                        ));
                    }
                }
            }
        }
        if let Some((id, title, html, workspace_path)) = preview_cmd {
            s.artifact_preview_loading = true;
            s.artifact_preview_has_frame = false;
            s.emit(UiCommand::PreviewArtifactInBrowser {
                artifact_id: id,
                title,
                html,
                workspace_path,
            });
        }
    });
}

async fn promote_artifact_to_memory(
    client: &reqwest::Client,
    base_url: &str,
    report_id: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    match client
        .post(format!("{base_url}/api/reports/{report_id}/promote"))
        .json(&json!({ "memory_type": "project" }))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            handle.update(|s, _| {
                s.settings_notice = Some("Promoted report to Project Memory.".to_string());
            });
            refresh_settings_data(client, base_url, handle).await;
        }
        Ok(resp) => {
            let status = resp.status();
            let err = extract_error_body(resp).await;
            handle.update(move |s, _| {
                s.status_banner = Some(format!("Promote to memory failed ({status}): {err}"));
            });
        }
        Err(err) => {
            let msg = format!("Promote to memory failed: {err}");
            handle.update(move |s, _| s.status_banner = Some(msg));
        }
    }
}

async fn run_terminal_command(
    client: &reqwest::Client,
    base_url: &str,
    working_dir: Option<&str>,
    command: String,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut body = json!({
        "tool_name": "bash",
        "params": { "command": command },
    });
    if let Some(wd) = working_dir {
        body["working_dir"] = json!(wd);
    }

    let (output, is_error) = match client
        .post(format!("{base_url}/api/tools/execute"))
        .json(&body)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            match resp.json::<WireToolExecuteResponse>().await {
                Ok(res) => {
                    let unwrapped = unwrap_tool_result(
                        "bash",
                        &Value::String(res.output.clone()),
                        res.is_error,
                    );
                    let text = unwrapped
                        .output
                        .unwrap_or_else(|| sanitize_terminal_text(&res.output));
                    (text, res.is_error)
                }
                Err(err) => (format!("Failed decoding command output: {err}"), true),
            }
        }
        Ok(resp) => {
            let status = resp.status();
            let err = extract_error_body(resp).await;
            (format!("Command failed ({status}): {err}"), true)
        }
        Err(err) => (format!("Command request failed: {err}"), true),
    };

    handle.update(move |s, _| {
        if let Some(entry) = s
            .terminal_entries
            .iter_mut()
            .rev()
            .find(|e| e.running && e.command == command)
        {
            entry.output = output;
            entry.is_error = is_error;
            entry.running = false;
        }
    });
}

async fn refresh_processes(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client.get(format!("{base_url}/api/processes")).send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireProcess>>().await {
                let items = list
                    .into_iter()
                    .map(|p| ProcessSummaryView {
                        id: p.id,
                        command: p.command,
                        status: if p.status_code.is_empty() {
                            p.status
                        } else {
                            p.status_code
                        },
                        elapsed_secs: p.elapsed_secs,
                        exit_code: p.exit_code,
                    })
                    .collect();
                handle.update(move |s, _| s.processes = items);
            }
        }
    }
}

async fn refresh_preview(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) -> Option<String> {
    let (ports_res, browser_res) = tokio::join!(
        client.get(format!("{base_url}/api/ports")).send(),
        client.get(format!("{base_url}/api/browser")).send(),
    );

    let mut preferred_url: Option<String> = None;

    if let Ok(resp) = ports_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WirePortList>().await {
                let ports: Vec<PreviewPortView> = list
                    .ports
                    .into_iter()
                    .map(|p| PreviewPortView {
                        port: p.port,
                        name: if p.name.is_empty() {
                            format!("Port {}", p.port)
                        } else {
                            p.name
                        },
                        url: format!("http://127.0.0.1:{}", p.port),
                        description: p.description,
                        active: p.active,
                    })
                    .collect();
                preferred_url = ports
                    .iter()
                    .find(|p| p.active && p.port != 4193)
                    .or_else(|| ports.iter().find(|p| p.active))
                    .map(|p| p.url.clone());
                handle.update(move |s, _| s.preview_ports = ports);
            }
        }
    }

    if let Ok(resp) = browser_res {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<Value>().await {
                let arr = val
                    .get("sessions")
                    .or_else(|| val.get("tabs"))
                    .and_then(Value::as_array)
                    .or_else(|| val.as_array());
                if let Some(items) = arr {
                    let tabs = items
                        .iter()
                        .filter_map(|item| {
                            let id = item.get("id").and_then(Value::as_str)?.to_string();
                            let url = item
                                .get("url")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            let title = item
                                .get("title")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            let status = item
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("ready")
                                .to_string();
                            Some(BrowserTabView {
                                id,
                                url,
                                title,
                                status,
                            })
                        })
                        .collect();
                    handle.update(move |s, _| s.browser_tabs = tabs);
                }
            }
        }
    }

    preferred_url
}

async fn refresh_workspace(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) -> Option<String> {
    let (projects_res, sessions_res, schedules_res) = tokio::join!(
        client.get(format!("{base_url}/api/projects")).send(),
        client.get(format!("{base_url}/api/sessions")).send(),
        client.get(format!("{base_url}/api/schedules")).send(),
    );

    let mut fetched_projects = None;
    if let Ok(resp) = projects_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<ProjectListResponse>().await {
                fetched_projects = Some(list.projects);
            }
        }
    }

    let mut fetched_threads = None;
    if let Ok(resp) = sessions_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSession>>().await {
                fetched_threads = Some(map_sessions(list));
            }
        }
    }

    let mut fetched_schedules = None;
    if let Ok(resp) = schedules_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireScheduleList>().await {
                fetched_schedules = Some(map_schedules(list.schedules));
            }
        }
    }

    let default_dir = fetched_threads
        .as_ref()
        .and_then(|threads| {
            threads
                .iter()
                .find_map(|t| t.working_dir.clone().or_else(|| t.project_dir.clone()))
        })
        .or_else(|| {
            fetched_projects
                .as_ref()
                .and_then(|projects| projects.iter().find_map(|p| p.root_path.clone()))
        });

    handle.update(move |s, _| {
        if let Some(projects) = fetched_projects {
            s.projects = projects;
        }
        if let Some(threads) = fetched_threads {
            s.threads = threads;
        }
        if let Some(schedules) = fetched_schedules {
            s.schedules = schedules;
        }
        // Auto-expand the first folder group on initial load so threads are immediately visible.
        let first_folder = s
            .folder_groups()
            .into_iter()
            .next()
            .map(|g| (g.key, g.root_path));
        if let Some((first_key, first_root)) = first_folder {
            if s.expanded_folders.is_empty() {
                s.expanded_folders.insert(first_key);
            }
            if s.active_directory.is_none() {
                s.active_directory = first_root;
            }
        }
    });

    default_dir
}

async fn refresh_sessions(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client.get(format!("{base_url}/api/sessions")).send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSession>>().await {
                let threads = map_sessions(list);
                handle.update(move |s, _| s.threads = threads);
            }
        }
    }
}

async fn refresh_schedules(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client.get(format!("{base_url}/api/schedules")).send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireScheduleList>().await {
                let schedules = map_schedules(list.schedules);
                handle.update(move |s, _| s.schedules = schedules);
            }
        }
    }
}

async fn refresh_queue(
    client: &reqwest::Client,
    base_url: &str,
    session_id: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client
        .get(format!("{base_url}/api/sessions/{session_id}/queue"))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<QueuedInputListResponse>().await {
                handle.update(move |s, _| s.queued_inputs = list.items);
            }
        }
    }
}

async fn lookup_project_root(
    client: &reqwest::Client,
    base_url: &str,
    project_id: Option<&str>,
) -> Option<String> {
    let pid = project_id?;
    let resp = client
        .get(format!("{base_url}/api/projects"))
        .send()
        .await
        .ok()?;
    let list = resp.json::<ProjectListResponse>().await.ok()?;
    list.projects
        .into_iter()
        .find(|p| p.id == pid)
        .and_then(|p| p.root_path)
}

async fn refresh_child_agents(
    client: &reqwest::Client,
    base_url: &str,
    session_id: &str,
    selected: Selected<'_>,
) {
    if let Ok(resp) = client
        .get(format!("{base_url}/api/sessions/{session_id}/children"))
        .timeout(Duration::from_secs(4))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireChildAgent>>().await {
                let sid_owned = session_id.to_string();
                let mapped: Vec<ChildAgentView> = list
                    .into_iter()
                    .filter(|c| c.child_session_id != sid_owned)
                    .map(|c| c.into_view(&sid_owned))
                    .collect();
                selected.update(move |s, _| {
                    if let Some(ref mut open) = s.active_subagent {
                        if let Some(found) = mapped
                            .iter()
                            .find(|c| c.child_session_id == open.child_session_id)
                        {
                            open.status = found.status;
                            open.tool_calls = open.tool_calls.max(found.tool_calls);
                            open.tokens_used = open.tokens_used.max(found.tokens_used);
                        }
                    }
                    s.child_agents = mapped;
                });
            }
        }
    }
}

async fn load_subagent_transcript(
    client: &reqwest::Client,
    base_url: &str,
    child_session_id: &str,
    fallback_title: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let cid = child_session_id.to_string();
    let title_fb = fallback_title.to_string();
    let Ok(resp) = client
        .get(format!("{base_url}/api/sessions/{child_session_id}"))
        .timeout(Duration::from_secs(8))
        .send()
        .await
    else {
        handle.update(move |s, _| {
            if let Some(ref mut open) = s.active_subagent {
                if open.child_session_id == cid {
                    open.loading = false;
                }
            }
        });
        return;
    };
    if !resp.status().is_success() {
        handle.update(move |s, _| {
            if let Some(ref mut open) = s.active_subagent {
                if open.child_session_id == cid {
                    open.loading = false;
                }
            }
        });
        return;
    }
    if let Ok(detail) = resp.json::<WireSessionWithMessages>().await {
        let turns = messages_to_turns(&detail.messages);
        let status = ChildAgentStatus::from_wire(&detail.session.agent_state);
        let session_title = detail
            .session
            .title
            .trim()
            .strip_prefix("Agent:")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                let raw = detail.session.title.trim();
                if raw.is_empty() {
                    title_fb.as_str()
                } else {
                    raw
                }
            })
            .to_string();
        let tokens = detail.session.token_count.unwrap_or(0);
        let tool_calls: usize = turns.iter().map(|t| t.tools.len()).sum();
        handle.update(move |s, _| {
            if let Some(ref mut open) = s.active_subagent {
                if open.child_session_id == cid {
                    open.title = session_title;
                    open.status = status;
                    open.loading = false;
                    open.turns = turns;
                    open.tool_calls = open.tool_calls.max(tool_calls);
                    open.tokens_used = open.tokens_used.max(tokens);
                    s.sync_markdown_images_for_turns();
                }
            }
        });
    }
}

async fn fetch_markdown_image(
    client: &reqwest::Client,
    base_url: &str,
    src: String,
    resolved_path: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let Ok(mut preview_url) = url::Url::parse(&format!("{base_url}/api/files/preview")) else {
        return;
    };
    preview_url
        .query_pairs_mut()
        .append_pair("path", resolved_path);
    let Ok(resp) = client
        .get(preview_url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    else {
        return;
    };
    if !resp.status().is_success() {
        return;
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .to_string();
    let Ok(bytes) = resp.bytes().await else {
        return;
    };
    // Cap inline preview decode at 24 MB for memory safety.
    if bytes.is_empty() || bytes.len() > 24 * 1024 * 1024 {
        return;
    }
    let payload = bytes.to_vec();
    handle.update(move |s, _| {
        s.store_markdown_image_bytes(src, payload, &content_type);
    });
}

async fn hydrate_thread(
    client: &reqwest::Client,
    base_url: &str,
    session_id: &str,
    selected: Selected<'_>,
    thread_cache: Arc<Mutex<ThreadCache>>,
) -> HydratedThread {
    let (session_res, tasks_res, queue_res, state_res, children_res) = tokio::join!(
        client
            .get(format!("{base_url}/api/sessions/{session_id}"))
            .send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/tasks"))
            .send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/queue"))
            .send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/state"))
            .send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/children"))
            .timeout(Duration::from_secs(4))
            .send(),
    );

    let mut out = HydratedThread {
        working_dir: None,
        model: None,
        model_key: None,
        work_mode: None,
        permission_mode: None,
        stream_generation: 0,
        stream_sequence: 0,
        attach: None,
    };
    let mut cached_entry: Option<CachedThread> = None;

    if let Ok(resp) = session_res {
        if resp.status().is_success() {
            if let Ok(detail) = resp.json::<WireSessionWithMessages>().await {
                let turns = messages_to_turns(&detail.messages);
                let model = detail.session.model.clone();
                let model_key = detail.session.model_key.clone();
                let saved_perm = detail.session.permission_mode.clone();
                let sid = detail.session.id;
                let tokens = detail.session.token_count.unwrap_or(0);
                out.working_dir = detail.session.working_dir.or(detail.session.project_dir);
                out.model = model.clone();
                out.model_key = model_key.clone();
                out.permission_mode = saved_perm.as_deref().map(|p| {
                    if p.eq_ignore_ascii_case("autonomous") {
                        PermissionModeUi::Autonomous
                    } else {
                        PermissionModeUi::Supervised
                    }
                });
                cached_entry = Some(CachedThread {
                    working_dir: out.working_dir.clone(),
                    model: model.clone(),
                    model_key: model_key.clone(),
                    saved_perm: saved_perm.clone(),
                    work_mode: None,
                    permission_mode: out.permission_mode,
                    token_count: tokens,
                    turns: turns.clone(),
                    tasks: Vec::new(),
                });
                let wd_ui = out.working_dir.clone();
                selected.update(move |s, _| {
                    s.active_thread_id = Some(sid);
                    if let Some(ref wd) = wd_ui {
                        s.active_directory = Some(wd.clone());
                        s.expanded_folders.insert(wd.clone());
                    }
                    if let Some(m) = model {
                        let synced_key =
                            model_key.filter(|k| model_key_matches(&m, k)).or_else(|| {
                                s.models
                                    .iter()
                                    .find(|opt| opt.id == m)
                                    .and_then(|opt| opt.key.clone())
                            });
                        s.active_model = Some(m);
                        s.active_model_key = synced_key;
                    }
                    s.restore_permission(saved_perm.as_deref());
                    s.token_count = tokens;
                    s.turns = turns;
                    s.is_streaming = false;
                    s.set_pending_interaction(None);
                    s.recovery_notice = None;
                    s.status_banner = None;
                    s.sync_markdown_images_for_turns();
                });
            }
        }
    }

    if let Ok(resp) = children_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireChildAgent>>().await {
                let sid_owned = session_id.to_string();
                let mapped: Vec<ChildAgentView> = list
                    .into_iter()
                    .filter(|c| c.child_session_id != sid_owned)
                    .map(|c| c.into_view(&sid_owned))
                    .collect();
                selected.update(move |s, _| {
                    s.child_agents = mapped;
                });
            }
        }
    }

    if let Ok(resp) = tasks_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<ThreadTaskListResponse>().await {
                if let Some(ref mut cached) = cached_entry {
                    cached.tasks = list.tasks.clone();
                }
                selected.update(move |s, _| s.tasks = list.tasks);
            }
        }
    }

    if let Ok(resp) = queue_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<QueuedInputListResponse>().await {
                selected.update(move |s, _| s.queued_inputs = list.items);
            }
        }
    }

    if let Ok(resp) = state_res {
        if resp.status().is_success() {
            if let Ok(st) = resp.json::<WireSessionState>().await {
                let work_mode = st.mode.as_deref().map(|m| {
                    if m.eq_ignore_ascii_case("plan") {
                        WorkModeUi::Plan
                    } else {
                        WorkModeUi::Build
                    }
                });
                out.work_mode = work_mode;
                let perm_mode = st.permission_mode.clone();
                if let Some(ref pm) = perm_mode {
                    out.permission_mode = Some(if pm.eq_ignore_ascii_case("autonomous") {
                        PermissionModeUi::Autonomous
                    } else {
                        PermissionModeUi::Supervised
                    });
                }
                if let Some(ref mut cached) = cached_entry {
                    cached.work_mode = work_mode;
                    if perm_mode.is_some() {
                        cached.saved_perm = perm_mode.clone();
                        cached.permission_mode = out.permission_mode;
                    }
                }

                let pending_interaction = st
                    .pending_interactions
                    .iter()
                    .find_map(|snap| parse_pending_interaction_snapshot(session_id, snap));
                let recovery_notice = parse_recovery_notice(&st.agent_state, st.recovery.as_ref());
                let is_live = matches!(st.agent_state.as_str(), "streaming" | "tool_executing");
                let live_partial = if is_live {
                    st.live_partial_assistant
                        .as_ref()
                        .map(parse_live_partial_assistant)
                } else {
                    None
                };

                out.stream_generation = st.agent_stream_generation;
                out.stream_sequence = st.agent_stream_sequence;
                if is_live {
                    out.attach = Some(LiveAttachCursor {
                        generation: st.agent_stream_generation,
                        sequence: st.agent_stream_sequence,
                    });
                }

                selected.update(move |s, _| {
                    if let Some(wm) = work_mode {
                        s.work_mode = wm;
                    }
                    if perm_mode.is_some() {
                        s.restore_permission(perm_mode.as_deref());
                    }
                    if pending_interaction.is_some() {
                        s.set_pending_interaction(pending_interaction);
                    }
                    s.recovery_notice = recovery_notice;
                    if let Some((text, thinking, citations, tools)) = live_partial {
                        s.hydrate_live_partial(text, thinking, citations, tools);
                    } else if is_live {
                        s.hydrate_live_partial(
                            String::new(),
                            String::new(),
                            Vec::new(),
                            Vec::new(),
                        );
                    }
                });
            }
        }
    }

    if let Some(entry) = cached_entry {
        thread_cache.lock().await.put(session_id.to_string(), entry);
    }

    out
}

/// Attach to an already-running Code session's live/replay SSE stream (`GET /api/sessions/:id/stream`).
async fn observe_session_stream(
    client: &reqwest::Client,
    base_url: &str,
    session_id: String,
    after_generation: u64,
    after_sequence: u64,
    selected: Selected<'_>,
    thread_cache: Arc<Mutex<ThreadCache>>,
) {
    let url = format!(
        "{base_url}/api/sessions/{session_id}/stream?after_generation={after_generation}&after_sequence={after_sequence}"
    );
    let response = match client
        .get(url)
        .header("accept", "text/event-stream")
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp,
        _ => {
            selected.update(|s, _| s.finish_stream());
            return;
        }
    };

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut ask_user_cache: HashMap<String, Vec<QuestionItemUi>> = HashMap::new();
    let mut need_state_interaction_fallback = false;
    let mut saw_terminal = false;
    let mut batch = SseDeltaBatch::default();
    let mut last_flush = tokio::time::Instant::now()
        .checked_sub(SSE_COALESCE_INTERVAL)
        .unwrap_or_else(tokio::time::Instant::now);

    loop {
        let next_chunk = if batch.is_empty() {
            stream.next().await
        } else {
            let deadline = last_flush + SSE_COALESCE_INTERVAL;
            tokio::select! {
                biased;
                chunk = stream.next() => chunk,
                _ = tokio::time::sleep_until(deadline) => {
                    batch.flush(selected);
                    last_flush = tokio::time::Instant::now();
                    continue;
                }
            }
        };
        let Some(chunk) = next_chunk else { break };
        let Ok(bytes) = chunk else { break };
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').to_string();
            buffer.drain(..=pos);

            let Some((_gen, _seq, event)) = parse_agent_stream_envelope(&line) else {
                continue;
            };
            if batch.push_event(&event) {
                continue;
            }
            if !batch.is_empty() {
                batch.flush(selected);
                last_flush = tokio::time::Instant::now();
            }
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(
                kind,
                "finish" | "done" | "error" | "awaiting_input" | "plan_complete"
            ) {
                saw_terminal = true;
            }
            if apply_sse_event(&event, Some(&session_id), &mut ask_user_cache, selected) {
                need_state_interaction_fallback = true;
            }
            if saw_terminal {
                break;
            }
        }
        if !batch.is_empty() && last_flush.elapsed() >= SSE_COALESCE_INTERVAL {
            batch.flush(selected);
            last_flush = tokio::time::Instant::now();
        }
        if saw_terminal {
            break;
        }
    }
    batch.flush(selected);

    if need_state_interaction_fallback {
        if let Some(interaction) =
            fetch_pending_interaction_from_state(client, base_url, &session_id).await
        {
            selected.update(move |s, _| {
                if s.pending_interaction.is_none() {
                    s.set_pending_interaction(Some(interaction));
                }
            });
        }
    }

    thread_cache.lock().await.remove(&session_id);
    selected.update(|s, _| s.finish_stream());
    refresh_sessions(client, base_url, selected.app()).await;
    refresh_queue(client, base_url, &session_id, selected.app()).await;
}

/// Parse one SSE line from `GET /api/sessions/:id/stream` (`AgentStreamEnvelope`).
pub fn parse_agent_stream_envelope(line: &str) -> Option<(u64, u64, Value)> {
    let val = parse_sse_data_line(line)?;
    let generation = val.get("generation").and_then(Value::as_u64).unwrap_or(0);
    let sequence = val.get("sequence").and_then(Value::as_u64).unwrap_or(0);
    let event = val.get("event")?.clone();
    Some((generation, sequence, event))
}

/// Convert `SessionRecoveryState` JSON into a calm UI notice when an idle turn was interrupted.
pub fn parse_recovery_notice(
    agent_state: &str,
    recovery: Option<&Value>,
) -> Option<RecoveryNoticeView> {
    if matches!(
        agent_state,
        "streaming" | "tool_executing" | "awaiting_input"
    ) {
        return None;
    }
    let rec = recovery?;
    let status = rec.get("status").and_then(Value::as_str).unwrap_or("");
    if status != "interrupted" {
        return None;
    }
    let last_error = rec
        .get("last_error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let decision = rec.get("decision");
    let kind = decision
        .and_then(|d| d.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");

    if kind == "resumable" {
        let objective = decision
            .and_then(|d| d.get("latest_user_objective"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let detail = last_error.map(ToOwned::to_owned).unwrap_or_else(|| {
            "The previous turn stopped before completing. Resume the objective or dismiss."
                .to_string()
        });
        Some(RecoveryNoticeView {
            headline: "Previous turn was interrupted".to_string(),
            detail,
            resumable_objective: objective,
        })
    } else {
        let reason_text = match decision
            .and_then(|d| d.get("reason"))
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "tool_execution_in_progress" => {
                "Stopped while tools may have already run — inspect changes before retrying."
            }
            "pending_tool_call" => "Stopped while a tool call was only partially received.",
            "awaiting_human_input" => "Paused while awaiting human input.",
            "restart_limit_exceeded" => {
                "Automatic recovery paused after repeated restarts without forward progress."
            }
            _ => "The previous turn stopped early before finishing.",
        };
        let detail = last_error
            .map(|e| format!("{reason_text} ({e})"))
            .unwrap_or_else(|| reason_text.to_string());
        Some(RecoveryNoticeView {
            headline: "Previous turn stopped early".to_string(),
            detail,
            resumable_objective: None,
        })
    }
}

/// Extract in-flight partial assistant state from `SessionStateResponse.live_partial_assistant`.
pub fn parse_live_partial_assistant(
    partial: &Value,
) -> (String, String, Vec<CitationView>, Vec<ToolCallView>) {
    let text = partial
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let thinking = partial
        .get("thinking")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let citations = extract_citations_from_value(partial.get("citations"));
    let tools = partial
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|tc| {
                    let id = tc.get("id").and_then(Value::as_str)?.to_string();
                    let name = tc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_string();
                    let args_val = tc
                        .get("arguments")
                        .and_then(|a| a.get("value"))
                        .unwrap_or(&Value::Null);
                    let parsed = parse_tool_arguments(&name, args_val);
                    let mut view = ToolCallView::new(
                        id,
                        name,
                        ToolCallStatus::Running,
                        if parsed.summary.is_empty() {
                            "running…".to_string()
                        } else {
                            parsed.summary
                        },
                    );
                    view.command = parsed.command;
                    view.file_path = parsed.file_path;
                    view.diff = parsed.synthesized_diff;
                    view.args_preview = parsed.args_preview;
                    view.additions = parsed.additions;
                    view.deletions = parsed.deletions;
                    Some(view)
                })
                .collect()
        })
        .unwrap_or_default();
    (text, thinking, citations, tools)
}

async fn search_threads(
    client: &reqwest::Client,
    base_url: &str,
    query: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if query.trim().is_empty() {
        handle.update(|s, _| s.search_hits.clear());
        return;
    }
    let Ok(resp) = client
        .get(format!("{base_url}/api/threads/search"))
        .query(&[("q", query), ("limit", "25")])
        .send()
        .await
    else {
        return;
    };
    if resp.status().is_success() {
        if let Ok(found) = resp.json::<ThreadSearchResponse>().await {
            handle.update(move |s, _| s.search_hits = found.hits);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_chat_turn(
    client: &reqwest::Client,
    base_url: &str,
    params: ChatTurnParams,
    prompt: String,
    shared_session_id: Arc<Mutex<Option<String>>>,
    selected: Selected<'_>,
    thread_cache: Arc<Mutex<ThreadCache>>,
    sse_guard: LocalSseGuard,
    worker_ev_tx: mpsc::UnboundedSender<WorkerEvent>,
) {
    let draft_key =
        draft_key_for_context(params.session_id.as_deref(), params.working_dir.as_deref());
    let mut body = json!({
        "message": prompt,
        "mode": params.work_mode.as_wire_str(),
        "session_type": "code",
        "thinking_enabled": params.thinking.as_wire_str(),
        "fast_mode": params.fast_mode,
        "draft_key": draft_key,
    });
    if let Some(perm) = params.permission_mode {
        body["permission_mode"] = json!(perm.as_wire_str());
    }
    if let Some(ref sid) = params.session_id {
        body["session_id"] = json!(sid);
    }
    if let Some(ref wd) = params.working_dir {
        body["working_dir"] = json!(wd);
        body["project_dir"] = json!(wd);
        body["workspace_mode"] = json!("selected");
    }
    if let Some(ref model) = params.model {
        body["model"] = json!(model);
        if let Some(ref key) = params.model_key {
            if model_key_matches(model, key) {
                body["model_key"] = key.clone();
            }
        }
    }

    let response = match client
        .post(format!("{base_url}/api/chat"))
        .header("accept", "text/event-stream")
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let msg = format!("Chat connection failed: {err}");
            selected.update(move |s, _| {
                s.reject_submit(msg);
            });
            return;
        }
    };

    if !response.status().is_success() {
        let status = response.status();
        let text = extract_error_body(response).await;
        let msg = format!("Server returned {status}: {text}");
        selected.update(move |s, _| {
            s.reject_submit(msg);
        });
        return;
    }

    let accepted_prompt = prompt;
    selected.update(move |s, _| {
        s.accept_submit(accepted_prompt, false);
    });

    let header_sid = response
        .headers()
        .get("x-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let active_sid = header_sid.or(params.session_id);
    if let Some(ref sid) = active_sid {
        sse_guard.set_session(sid.clone());
        let _ = worker_ev_tx.send(WorkerEvent::SessionBound {
            session_id: sid.clone(),
        });
    }
    consume_chat_sse_stream(
        client,
        base_url,
        response,
        active_sid,
        shared_session_id,
        selected,
        thread_cache,
        sse_guard,
        worker_ev_tx,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn stream_tool_result_continuation(
    client: &reqwest::Client,
    base_url: &str,
    session_id: String,
    tool_call_id: String,
    result: String,
    thinking: ThinkingLevelUi,
    fast_mode: bool,
    permission_mode: Option<PermissionModeUi>,
    shared_session_id: Arc<Mutex<Option<String>>>,
    selected: Selected<'_>,
    thread_cache: Arc<Mutex<ThreadCache>>,
    sse_guard: LocalSseGuard,
    worker_ev_tx: mpsc::UnboundedSender<WorkerEvent>,
) {
    let mut body = json!({
        "session_id": session_id,
        "tool_call_id": tool_call_id,
        "result": result,
        "thinking_enabled": thinking.as_wire_str(),
        "fast_mode": fast_mode,
    });
    if let Some(perm) = permission_mode {
        body["permission_mode"] = json!(perm.as_wire_str());
    }

    let response = match client
        .post(format!("{base_url}/api/chat/tool-result"))
        .header("accept", "text/event-stream")
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let msg = format!("Failed submitting response: {err}");
            selected.update(move |s, _| {
                s.finish_stream();
                s.status_banner = Some(msg);
            });
            return;
        }
    };

    if !response.status().is_success() {
        let status = response.status();
        let text = extract_error_body(response).await;
        let msg = format!("Server rejected response ({status}): {text}");
        selected.update(move |s, _| {
            s.finish_stream();
            s.status_banner = Some(msg);
        });
        return;
    }

    consume_chat_sse_stream(
        client,
        base_url,
        response,
        Some(session_id),
        shared_session_id,
        selected,
        thread_cache,
        sse_guard,
        worker_ev_tx,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn consume_chat_sse_stream(
    client: &reqwest::Client,
    base_url: &str,
    response: reqwest::Response,
    mut active_sid: Option<String>,
    shared_session_id: Arc<Mutex<Option<String>>>,
    selected: Selected<'_>,
    thread_cache: Arc<Mutex<ThreadCache>>,
    sse_guard: LocalSseGuard,
    worker_ev_tx: mpsc::UnboundedSender<WorkerEvent>,
) {
    if let Some(ref sid_owned) = active_sid {
        sse_guard.set_session(sid_owned.clone());
        *shared_session_id.lock().await = Some(sid_owned.clone());
        let sid_ui = sid_owned.clone();
        selected.update(move |s, _| {
            s.active_thread_id = Some(sid_ui);
        });
    }

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut ask_user_cache: HashMap<String, Vec<QuestionItemUi>> = HashMap::new();
    let mut need_state_interaction_fallback = false;
    let mut batch = SseDeltaBatch::default();
    let mut last_flush = tokio::time::Instant::now()
        .checked_sub(SSE_COALESCE_INTERVAL)
        .unwrap_or_else(tokio::time::Instant::now);

    loop {
        let next_chunk = if batch.is_empty() {
            stream.next().await
        } else {
            let deadline = last_flush + SSE_COALESCE_INTERVAL;
            tokio::select! {
                biased;
                chunk = stream.next() => chunk,
                _ = tokio::time::sleep_until(deadline) => {
                    batch.flush(selected);
                    last_flush = tokio::time::Instant::now();
                    continue;
                }
            }
        };
        let Some(chunk) = next_chunk else { break };
        let Ok(bytes) = chunk else { break };
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').to_string();
            buffer.drain(..=pos);

            let Some(event) = parse_sse_data_line(&line) else {
                continue;
            };
            if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                let is_new = active_sid.as_deref() != Some(sid);
                let sid_owned = sid.to_string();
                active_sid = Some(sid_owned.clone());
                sse_guard.set_session(sid_owned.clone());
                *shared_session_id.lock().await = Some(sid_owned.clone());
                if is_new {
                    let _ = worker_ev_tx.send(WorkerEvent::SessionBound {
                        session_id: sid_owned.clone(),
                    });
                }
                selected.update(move |s, _| {
                    s.active_thread_id = Some(sid_owned);
                });
            }
            if batch.push_event(&event) {
                continue;
            }
            if !batch.is_empty() {
                batch.flush(selected);
                last_flush = tokio::time::Instant::now();
            }
            if apply_sse_event(&event, active_sid.as_deref(), &mut ask_user_cache, selected) {
                need_state_interaction_fallback = true;
            }
        }
        if !batch.is_empty() && last_flush.elapsed() >= SSE_COALESCE_INTERVAL {
            batch.flush(selected);
            last_flush = tokio::time::Instant::now();
        }
    }
    batch.flush(selected);

    if need_state_interaction_fallback {
        if let Some(ref sid) = active_sid {
            if let Some(interaction) =
                fetch_pending_interaction_from_state(client, base_url, sid).await
            {
                selected.update(move |s, _| {
                    if s.pending_interaction.is_none() {
                        s.set_pending_interaction(Some(interaction));
                    }
                });
            }
        }
    }

    if let Some(ref sid) = active_sid {
        thread_cache.lock().await.remove(sid);
    }
    selected.update(|s, _| s.finish_stream());
    refresh_sessions(client, base_url, selected.app()).await;
    if let Some(ref sid) = active_sid {
        refresh_queue(client, base_url, sid, selected.app()).await;
    }
    let _ = worker_ev_tx.send(WorkerEvent::RefreshGitNow);
}

#[allow(clippy::too_many_arguments)]
async fn handle_sync_server_message(
    msg: SyncServerMessage,
    own_client_id: &str,
    client: &reqwest::Client,
    base_url: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
    current_session_id: &Arc<Mutex<Option<String>>>,
    current_working_dir: &Option<String>,
    current_git_scope: GitDiffScopeUi,
    thread_cache: &Arc<Mutex<ThreadCache>>,
    sync_tx: &mpsc::UnboundedSender<SyncCommand>,
    local_sse: &LocalSseTracker,
    ws_connected: &mut bool,
    has_auto_resumed_continuity: &mut bool,
    sync_ask_user_cache: &mut HashMap<String, Vec<QuestionItemUi>>,
    sync_delta_batch: &mut SseDeltaBatch,
    sync_delta_session: &mut Option<String>,
    sync_last_flush: &mut tokio::time::Instant,
) {
    match msg {
        SyncServerMessage::Welcome { continuity, .. } => {
            *ws_connected = true;
            if !*has_auto_resumed_continuity {
                *has_auto_resumed_continuity = true;
                let has_active = current_session_id.lock().await.is_some();
                if !has_active {
                    if let Some(rec_sid) = continuity.recommended_session_id {
                        handle.update(move |s, _| {
                            if s.active_thread_id.is_none() && s.composer.text.is_empty() {
                                s.select_context(Some(rec_sid.clone()));
                                s.emit(UiCommand::SelectThread {
                                    epoch: s.epoch,
                                    session_id: rec_sid,
                                });
                            }
                        });
                    } else {
                        let dk = draft_key_for_context(None, current_working_dir.as_deref());
                        let _ = sync_tx.send(SyncCommand::SubscribeDraft { draft_key: dk });
                    }
                }
            }
        }
        SyncServerMessage::SessionSynced {
            session_id,
            agent_state,
            mode,
            permission_mode,
            model,
            live_partial_assistant,
            pending_interactions,
            recovery,
            draft,
            queued_inputs,
            tasks,
            presence,
            agent_stream_generation,
            agent_stream_sequence,
        } => {
            let _ = sync_tx.send(SyncCommand::NoteStreamCursor {
                session_id: session_id.clone(),
                generation: agent_stream_generation,
                sequence: agent_stream_sequence,
            });
            let active_match =
                current_session_id.lock().await.as_deref() == Some(session_id.as_str());
            if !active_match {
                return;
            }
            let own_cid = own_client_id.to_string();
            let work_mode = if mode.eq_ignore_ascii_case("plan") {
                WorkModeUi::Plan
            } else {
                WorkModeUi::Build
            };
            let pending_interaction = pending_interactions
                .iter()
                .find_map(|snap| parse_pending_interaction_snapshot(&session_id, snap));
            let recovery_notice = parse_recovery_notice(&agent_state, recovery.as_ref());
            let is_live = matches!(agent_state.as_str(), "streaming" | "tool_executing");
            let live_partial = if is_live && !local_sse.is_active_for(&session_id) {
                live_partial_assistant
                    .as_ref()
                    .map(parse_live_partial_assistant)
            } else {
                None
            };
            let owns_local_sse = local_sse.is_active_for(&session_id);
            Selected::session(handle, &session_id).update(move |s, _| {
                s.work_mode = work_mode;
                s.restore_permission(Some(&permission_mode));
                if let Some(m) = model {
                    if s.active_model.as_deref() != Some(m.as_str()) {
                        s.active_model = Some(m);
                    }
                }
                s.queued_inputs = queued_inputs;
                s.tasks = tasks;
                s.apply_presence_update(presence, &own_cid);
                if let Some(d) = draft {
                    s.apply_remote_draft(&d);
                }
                if pending_interaction.is_some() {
                    s.set_pending_interaction(pending_interaction);
                }
                s.recovery_notice = recovery_notice;
                if !owns_local_sse {
                    if let Some((text, thinking, citations, tools)) = live_partial {
                        if !s.is_streaming {
                            s.hydrate_live_partial(text, thinking, citations, tools);
                        }
                    } else if is_live && !s.is_streaming {
                        s.hydrate_live_partial(
                            String::new(),
                            String::new(),
                            Vec::new(),
                            Vec::new(),
                        );
                    } else if !is_live && s.is_streaming {
                        s.finish_stream();
                    }
                }
            });
        }
        SyncServerMessage::DraftSynced { draft } | SyncServerMessage::DraftUpdated { draft } => {
            handle.update(move |s, _| {
                s.apply_remote_draft(&draft);
            });
        }
        SyncServerMessage::UserMessageAdded {
            session_id,
            content,
            ..
        } => {
            thread_cache.lock().await.remove(&session_id);
            let active_match =
                current_session_id.lock().await.as_deref() == Some(session_id.as_str());
            if !active_match || local_sse.is_active_for(&session_id) {
                return;
            }
            let markdown = extract_message_markdown(&content);
            if markdown.trim().is_empty() {
                return;
            }
            // Suppress internal compaction markers and background wakes over `/ws/sync`
            // so Desktop never projects them live as human user bubbles.
            if let Some(label) = parse_compaction_boundary_text(&markdown) {
                Selected::session(handle, &session_id).update(move |s, _| {
                    s.push_notice(label, NoticeTone::Compaction);
                });
                return;
            }
            if let Some(completion) = parse_child_completion_text(&markdown) {
                let id = completion.child_session_id.clone();
                let success = completion.success;
                let summary = completion.result.clone();
                let tool_calls = completion.tool_calls;
                let tokens_used = completion.tokens_used;
                Selected::session(handle, &session_id).update(move |s, _| {
                    if let Some(existing) =
                        s.child_agents.iter_mut().find(|c| c.child_session_id == id)
                    {
                        existing.status = if success {
                            ChildAgentStatus::Completed
                        } else {
                            ChildAgentStatus::Failed
                        };
                        existing.current_tool = None;
                        existing.tool_calls = existing.tool_calls.max(tool_calls);
                        existing.tokens_used = existing.tokens_used.max(tokens_used);
                        if !summary.is_empty() {
                            existing.summary = Some(summary.clone());
                        }
                    }
                    settle_background_agent_turn(&mut s.turns, &completion);
                    if let Some(pid) = s.active_thread_id.clone() {
                        s.emit(UiCommand::RefreshSubagents { session_id: pid });
                    }
                });
                return;
            }
            if let Some(proc_completion) = parse_process_completion_text(&markdown) {
                Selected::session(handle, &session_id).update(move |s, _| {
                    settle_background_process_turn(&mut s.turns, &proc_completion);
                });
                return;
            }
            Selected::session(handle, &session_id).update(move |s, _| {
                s.push_remote_user_message(markdown);
            });
        }
        SyncServerMessage::AgentEvent {
            session_id,
            generation: _,
            sequence: _,
            event,
        } => {
            let active_match =
                current_session_id.lock().await.as_deref() == Some(session_id.as_str());
            if !active_match || local_sse.is_active_for(&session_id) {
                return;
            }
            let selected = Selected::session(handle, &session_id);
            if sync_delta_session.as_deref() != Some(session_id.as_str()) {
                if let Some(ref prev_sid) = *sync_delta_session {
                    sync_delta_batch.flush(Selected::session(handle, prev_sid));
                }
                *sync_delta_session = Some(session_id.clone());
            }
            if sync_delta_batch.push_event(&event) {
                if sync_last_flush.elapsed() >= SSE_COALESCE_INTERVAL {
                    sync_delta_batch.flush(selected);
                    *sync_last_flush = tokio::time::Instant::now();
                }
                return;
            }
            if !sync_delta_batch.is_empty() {
                sync_delta_batch.flush(selected);
                *sync_last_flush = tokio::time::Instant::now();
            }
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            let needs_fallback =
                apply_sse_event(&event, Some(&session_id), sync_ask_user_cache, selected);
            if matches!(
                kind,
                "finish" | "done" | "error" | "awaiting_input" | "plan_complete"
            ) {
                thread_cache.lock().await.remove(&session_id);
                if needs_fallback {
                    if let Some(url) = base_url {
                        let c = client.clone();
                        let u = url.to_string();
                        let sid = session_id.clone();
                        let h = handle.clone();
                        tokio::spawn(async move {
                            if let Some(interaction) =
                                fetch_pending_interaction_from_state(&c, &u, &sid).await
                            {
                                Selected::session(&h, &sid).update(move |s, _| {
                                    if s.pending_interaction.is_none() {
                                        s.set_pending_interaction(Some(interaction));
                                    }
                                });
                            }
                        });
                    }
                }
            }
        }
        SyncServerMessage::ApprovalResolved {
            session_id,
            tool_call_id,
            ..
        }
        | SyncServerMessage::InteractionResolved {
            session_id,
            tool_call_id,
            ..
        } => {
            Selected::session(handle, &session_id).update(move |s, _| {
                let matches_id = match s.pending_interaction.as_ref() {
                    Some(PendingInteractionUi::ToolApproval(a)) => a.tool_call_id == tool_call_id,
                    Some(PendingInteractionUi::AskUserQuestion {
                        tool_call_id: id, ..
                    })
                    | Some(PendingInteractionUi::PlanConfirm {
                        tool_call_id: id, ..
                    }) => id == &tool_call_id,
                    None => false,
                };
                if matches_id {
                    s.set_pending_interaction(None);
                }
            });
        }
        SyncServerMessage::SessionStateChanged {
            session_id,
            agent_state,
        } => {
            let owns_local_sse = local_sse.is_active_for(&session_id);
            let is_idle = matches!(agent_state.as_str(), "idle" | "error");
            handle.update(move |s, _| {
                if let Some(thread) = s.threads.iter_mut().find(|t| t.id == session_id) {
                    thread.agent_state = agent_state.clone();
                }
                if s.active_thread_id.as_deref() == Some(session_id.as_str())
                    && is_idle
                    && !owns_local_sse
                {
                    s.finish_stream();
                }
            });
            if is_idle {
                if let Some(url) = base_url {
                    let c = client.clone();
                    let u = url.to_string();
                    let wd = current_working_dir.clone();
                    let h = handle.clone();
                    tokio::spawn(async move {
                        refresh_git(&c, &u, wd.as_deref(), current_git_scope, &h).await;
                    });
                }
            }
        }
        SyncServerMessage::QueueUpdated { session_id, items } => {
            Selected::session(handle, &session_id).update(move |s, _| {
                s.queued_inputs = items;
            });
        }
        SyncServerMessage::TasksUpdated { session_id, tasks } => {
            Selected::session(handle, &session_id).update(move |s, _| {
                s.tasks = tasks;
            });
        }
        SyncServerMessage::PresenceUpdated {
            session_id,
            clients,
        } => {
            let own_cid = own_client_id.to_string();
            Selected::session(handle, &session_id).update(move |s, _| {
                s.apply_presence_update(clients, &own_cid);
            });
        }
        SyncServerMessage::SessionCreated { session }
        | SyncServerMessage::SessionUpdated { session } => {
            handle.update(move |s, _| {
                s.upsert_thread_summary(session);
            });
        }
        SyncServerMessage::SessionDeleted { session_id } => {
            thread_cache.lock().await.remove(&session_id);
            handle.update(move |s, _| {
                s.remove_thread_summary(&session_id);
            });
        }
        SyncServerMessage::GitChanged { .. } => {
            if let Some(url) = base_url {
                let c = client.clone();
                let u = url.to_string();
                let wd = current_working_dir.clone();
                let h = handle.clone();
                tokio::spawn(async move {
                    refresh_git(&c, &u, wd.as_deref(), current_git_scope, &h).await;
                });
            }
        }
        SyncServerMessage::DraftAck { .. }
        | SyncServerMessage::ActiveContextChanged { .. }
        | SyncServerMessage::Pong
        | SyncServerMessage::Error { .. } => {}
    }
}

async fn fetch_pending_interaction_from_state(
    client: &reqwest::Client,
    base_url: &str,
    session_id: &str,
) -> Option<PendingInteractionUi> {
    let resp = client
        .get(format!("{base_url}/api/sessions/{session_id}/state"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.json::<Value>().await.ok()?;
    let pending = body.get("pending_interactions").and_then(Value::as_array)?;
    pending
        .iter()
        .find_map(|snap| parse_pending_interaction_snapshot(session_id, snap))
}

/// Parse `AskUserQuestion` arguments (`questions: [{ header, question, options, multiSelect }]`).
pub fn parse_ask_user_questions(args: &Value) -> Vec<QuestionItemUi> {
    let Some(items) = args.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let question = item
                .get("question")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let header = item
                .get("header")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("Question")
                .to_string();
            let multi_select = item
                .get("multiSelect")
                .or_else(|| item.get("multi_select"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let options = item
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|opt| {
                            let label = opt
                                .get("label")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?
                                .to_string();
                            let description = opt
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned);
                            Some(QuestionOptionUi { label, description })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(QuestionItemUi {
                header,
                question,
                options,
                multi_select,
                selected: Vec::new(),
            })
        })
        .collect()
}

/// Map a serialized `PendingInteractionSnapshot` from `GET /api/sessions/:id/state` into UI state.
pub fn parse_pending_interaction_snapshot(
    session_id: &str,
    snap: &Value,
) -> Option<PendingInteractionUi> {
    let kind = snap.get("kind").and_then(Value::as_str)?;
    match kind {
        "tool_approval" => {
            let tc = snap.get("tool_call")?;
            let id = tc.get("id").and_then(Value::as_str)?.to_string();
            let name = tc
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let args_val = tc
                .get("arguments")
                .and_then(|a| a.get("value"))
                .unwrap_or(&Value::Null);
            let parsed = parse_tool_arguments(&name, args_val);
            let summary = if !parsed.summary.is_empty() {
                parsed.summary
            } else {
                "Confirm tool execution".to_string()
            };
            let details = parsed.command.or(parsed.file_path).or(parsed.args_preview);
            Some(PendingInteractionUi::ToolApproval(PendingApprovalView {
                session_id: session_id.to_string(),
                tool_call_id: id,
                tool_name: name,
                summary,
                details,
            }))
        }
        "ask_user_question" => {
            let tool_call_id = snap
                .get("tool_call_id")
                .and_then(Value::as_str)?
                .to_string();
            let questions = parse_ask_user_questions(snap);
            if questions.is_empty() {
                return None;
            }
            Some(PendingInteractionUi::AskUserQuestion {
                session_id: session_id.to_string(),
                tool_call_id,
                questions,
            })
        }
        "plan_confirm" => {
            let tool_call_id = snap
                .get("tool_call_id")
                .and_then(Value::as_str)?
                .to_string();
            let title = snap
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Plan ready for review")
                .to_string();
            let task_count = snap.get("task_count").and_then(Value::as_u64).unwrap_or(0) as usize;
            let tasks = snap
                .get("tasks")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| {
                            let description = t
                                .get("description")
                                .and_then(Value::as_str)?
                                .trim()
                                .to_string();
                            let completed =
                                t.get("completed").and_then(Value::as_bool).unwrap_or(false);
                            Some(PlanTaskPreviewUi {
                                description,
                                completed,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(PendingInteractionUi::PlanConfirm {
                session_id: session_id.to_string(),
                tool_call_id,
                title,
                task_count,
                tasks,
            })
        }
        _ => None,
    }
}

/// Parse one SSE line (`data: { ... }`) into a JSON event value.
pub fn parse_sse_data_line(line: &str) -> Option<Value> {
    let payload = line.strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    serde_json::from_str::<Value>(payload).ok()
}

/// Apply one `AgenticEvent` JSON payload to UI state. Returns `true` if the stream signaled
/// an interactive pause whose structured payload was not cached locally and should be hydrated
/// from `GET /api/sessions/:id/state`.
fn apply_sse_event(
    event: &Value,
    active_session_id: Option<&str>,
    ask_user_cache: &mut HashMap<String, Vec<QuestionItemUi>>,
    selected: Selected<'_>,
) -> bool {
    let mut needs_state_fallback = false;
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "text_delta" => {
            if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                let text = delta.to_string();
                selected.update(move |s, _| s.push_text_delta(&text));
            }
        }
        "text_delta_with_citations" => {
            let delta = event
                .get("delta")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let citations = extract_citations_from_value(event.get("citations"));
            selected.update(move |s, _| {
                if let Some(text) = delta {
                    s.push_text_delta(&text);
                }
                s.push_citations(citations);
            });
        }
        "thinking_delta" => {
            if let Some(delta) = event
                .get("thinking")
                .or_else(|| event.get("delta"))
                .and_then(Value::as_str)
            {
                let text = delta.to_string();
                selected.update(move |s, _| s.push_thinking_delta(&text));
            }
        }
        "thinking_complete" => {
            if let Some(thinking) = event.get("thinking").and_then(Value::as_str) {
                let text = thinking.to_string();
                selected.update(move |s, _| s.complete_thinking(&text));
            }
        }
        "usage" => {
            let prompt = event
                .get("prompt_tokens")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0);
            let input = event
                .get("input_tokens")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0);
            let total = event
                .get("total_tokens")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0);
            if let Some(tokens) = prompt.or(input).or(total) {
                selected.update(move |s, _| s.token_count = tokens as usize);
            }
        }
        "tool_call_start" | "server_tool_start" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            selected.update(move |s, _| {
                s.upsert_tool_call(id, name, ToolCallStatus::Running, "preparing…".to_string());
            });
        }
        "tool_call_preparing" => {
            let id = event
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let bytes = event
                .get("received_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, &name, |tool| {
                    tool.status = ToolCallStatus::Running;
                    if bytes > 0 {
                        tool.meta = Some(if bytes >= 1024 {
                            format!("{:.1} KB", bytes as f32 / 1024.0)
                        } else {
                            format!("{bytes} B")
                        });
                    }
                });
            });
        }
        "tool_call_complete" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let args = event.get("arguments").unwrap_or(&Value::Null);
            if name.eq_ignore_ascii_case("AskUserQuestion")
                || name.eq_ignore_ascii_case("ask_user_question")
            {
                let qs = parse_ask_user_questions(args);
                if !qs.is_empty() {
                    ask_user_cache.insert(id.clone(), qs);
                }
            }
            let parsed = parse_tool_arguments(&name, args);
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, &name, |tool| {
                    tool.name = name.clone();
                    tool.family = ToolFamily::from_name(&name);
                    if !parsed.summary.is_empty() {
                        tool.summary = parsed.summary;
                    }
                    if parsed.command.is_some() {
                        tool.command = parsed.command;
                    }
                    if parsed.file_path.is_some() {
                        tool.file_path = parsed.file_path;
                    }
                    if parsed.synthesized_diff.is_some() {
                        tool.diff = parsed.synthesized_diff;
                    }
                    if parsed.additions.is_some() {
                        tool.additions = parsed.additions;
                    }
                    if parsed.deletions.is_some() {
                        tool.deletions = parsed.deletions;
                    }
                    if let (Some(a), Some(d)) = (tool.additions, tool.deletions) {
                        if a > 0 || d > 0 {
                            tool.meta = Some(format!("+{a} -{d}"));
                        }
                    }
                    if parsed.args_preview.is_some() {
                        tool.args_preview = parsed.args_preview;
                    }
                });
            });
        }
        "tool_executing" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, &name, |tool| {
                    if !name.is_empty() && name != "tool" {
                        tool.name = name.clone();
                        tool.family = ToolFamily::from_name(&name);
                    }
                    tool.status = ToolCallStatus::Running;
                    if tool.summary.is_empty() || tool.summary == "preparing…" {
                        tool.summary = "running…".to_string();
                    }
                });
            });
        }
        "tool_output_delta" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                let clean = sanitize_terminal_text(delta);
                selected.update(move |s, _| {
                    s.append_tool_output_delta(&id, &clean, MAX_TOOL_OUTPUT_BYTES);
                });
            }
        }
        "tool_approved" | "tool_denied" => {
            selected.update(|s, _| {
                if matches!(
                    s.pending_interaction,
                    Some(PendingInteractionUi::ToolApproval(_))
                ) {
                    s.set_pending_interaction(None);
                }
            });
        }
        "awaiting_input" => {
            let tool_call_id = event
                .get("tool_call_id")
                .or_else(|| event.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let sid = active_session_id.unwrap_or("").to_string();
            if let Some(questions) = ask_user_cache.remove(&tool_call_id) {
                selected.update(move |s, _| {
                    s.finish_stream();
                    s.set_pending_interaction(Some(PendingInteractionUi::AskUserQuestion {
                        session_id: sid,
                        tool_call_id,
                        questions,
                    }));
                });
            } else {
                needs_state_fallback = true;
                selected.update(|s, _| s.finish_stream());
            }
        }
        "plan_complete" => {
            let tool_call_id = event
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let title = event
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Plan ready for execution")
                .to_string();
            let task_count = event.get("task_count").and_then(Value::as_u64).unwrap_or(0) as usize;
            let sid = active_session_id.unwrap_or("").to_string();
            selected.update(move |s, _| {
                s.finish_stream();
                let tasks = s
                    .tasks
                    .iter()
                    .map(|t| PlanTaskPreviewUi {
                        description: t.title.clone(),
                        completed: t.status == mitsuro_protocol::ThreadTaskStatusDto::Completed,
                    })
                    .collect();
                s.set_pending_interaction(Some(PendingInteractionUi::PlanConfirm {
                    session_id: sid,
                    tool_call_id,
                    title,
                    task_count,
                    tasks,
                }));
            });
        }
        "tool_result" | "server_tool_complete" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name_hint = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let is_err = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let raw_output = event.get("output").cloned().unwrap_or(Value::Null);
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, &name_hint, |tool| {
                    let effective_name = if !tool.name.is_empty() && tool.name != "tool" {
                        tool.name.clone()
                    } else if !name_hint.is_empty() {
                        name_hint.clone()
                    } else {
                        "tool".to_string()
                    };
                    let unwrapped = unwrap_tool_result(&effective_name, &raw_output, is_err);
                    apply_unwrapped_result_to_tool(tool, unwrapped, is_err);
                });
            });
        }
        "web_search_results" => {
            let id = event
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or("web_search")
                .to_string();
            let results = event
                .get("results")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let count = results.len();
            let formatted = results
                .iter()
                .take(10)
                .map(|r| {
                    let title = r.get("title").and_then(Value::as_str).unwrap_or("Result");
                    let url = r.get("url").and_then(Value::as_str).unwrap_or("");
                    format!("• {title} — {url}")
                })
                .collect::<Vec<_>>()
                .join("\n");
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, "web_search", |tool| {
                    tool.family = ToolFamily::Search;
                    tool.status = ToolCallStatus::Completed;
                    tool.meta = Some(format!("{count} results"));
                    if !formatted.is_empty() {
                        tool.output = Some(formatted);
                    }
                });
            });
        }
        "web_fetch_result" => {
            let id = event
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or("web_fetch")
                .to_string();
            let url = event
                .get("content")
                .and_then(|c| c.get("url"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, "web_fetch", |tool| {
                    tool.family = ToolFamily::Search;
                    tool.status = ToolCallStatus::Completed;
                    if !url.is_empty() && tool.summary.is_empty() {
                        tool.summary = url;
                    }
                });
            });
        }
        "server_tool_error" => {
            let id = event
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let code = event
                .get("error_code")
                .and_then(Value::as_str)
                .unwrap_or("server tool error")
                .to_string();
            selected.update(move |s, _| {
                s.update_tool_call_with(&id, "tool", |tool| {
                    tool.status = ToolCallStatus::Failed;
                    tool.summary = code.clone();
                    tool.output = Some(code);
                });
            });
        }
        "title_update" => {
            if let Some(title) = event.get("title").and_then(Value::as_str) {
                let title = title.to_string();
                let sid = active_session_id.map(ToOwned::to_owned);
                selected.update(move |s, _| {
                    s.update_thread_title(sid.as_deref(), &title);
                });
            }
        }
        "mode_change" => {
            if let Some(mode_str) = event.get("mode").and_then(Value::as_str) {
                let next_mode = if mode_str.eq_ignore_ascii_case("plan") {
                    WorkModeUi::Plan
                } else {
                    WorkModeUi::Build
                };
                let reason = event
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(ToOwned::to_owned);
                let label = match reason {
                    Some(r) => format!("Switched to {} mode · {r}", next_mode.label()),
                    None => format!("Switched to {} mode", next_mode.label()),
                };
                selected.update(move |s, _| {
                    s.work_mode = next_mode;
                    s.push_notice(label, NoticeTone::Info);
                });
            }
        }
        "context_compaction_started" => {
            let reason = event
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("context threshold")
                .to_string();
            selected.update(move |s, _| {
                s.push_notice(
                    format!("Compacting conversation ({reason})…"),
                    NoticeTone::Compaction,
                );
            });
        }
        "context_compacted" => {
            let before = event
                .get("estimated_tokens_before")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let after = event
                .get("estimated_tokens_after")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let replaced = event
                .get("replaced_messages")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let label = if before > 0 && after > 0 {
                format!(
                    "Context compacted · {:.1}k → {:.1}k tokens ({replaced} messages)",
                    before as f32 / 1000.0,
                    after as f32 / 1000.0
                )
            } else {
                format!("Context compacted ({replaced} messages summarized)")
            };
            selected.update(move |s, _| {
                if after > 0 {
                    s.token_count = after;
                }
                s.push_notice(label, NoticeTone::Compaction);
            });
        }
        "agent_background_started" => {
            let id = event
                .get("delegated_run_id")
                .and_then(Value::as_str)
                .unwrap_or("subagent")
                .to_string();
            let agent_type = event
                .get("agent_type")
                .and_then(Value::as_str)
                .unwrap_or("agent")
                .to_string();
            let desc = event
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Running background subagent")
                .to_string();
            let parent_id = active_session_id.unwrap_or("").to_string();
            selected.update(move |s, _| {
                let mode = if agent_type.eq_ignore_ascii_case("read") {
                    "read".to_string()
                } else {
                    "write".to_string()
                };
                s.upsert_child_agent(ChildAgentView {
                    child_session_id: id.clone(),
                    parent_session_id: parent_id.clone(),
                    title: desc.clone(),
                    task: desc.clone(),
                    mode,
                    model: "inherit".to_string(),
                    background: true,
                    worktree: false,
                    status: ChildAgentStatus::Running,
                    current_tool: None,
                    tool_calls: 0,
                    tokens_used: 0,
                    stop_reason: None,
                    summary: None,
                    started_at_ms: None,
                    updated_at: String::new(),
                });
                s.update_tool_call_with(&id, &agent_type, |tool| {
                    tool.family = ToolFamily::Agent;
                    tool.child_session_id = Some(id.clone());
                    tool.status = ToolCallStatus::Running;
                    tool.summary = desc;
                    tool.meta = Some("background".to_string());
                });
                if let Some(pid) = s.active_thread_id.clone() {
                    s.emit(UiCommand::RefreshSubagents { session_id: pid });
                }
            });
        }
        "agent_background_completed" => {
            let id = event
                .get("delegated_run_id")
                .and_then(Value::as_str)
                .unwrap_or("subagent")
                .to_string();
            let agent_type = event
                .get("agent_type")
                .and_then(Value::as_str)
                .unwrap_or("agent")
                .to_string();
            let success = event
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let summary = event
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("completed")
                .to_string();
            let parent_id = active_session_id.unwrap_or("").to_string();
            selected.update(move |s, _| {
                let prev = s
                    .child_agents
                    .iter()
                    .find(|c| c.child_session_id == id)
                    .cloned();
                let next_status = if success {
                    ChildAgentStatus::Completed
                } else {
                    ChildAgentStatus::Failed
                };
                let updated = match prev {
                    Some(mut existing) => {
                        existing.status = next_status;
                        existing.current_tool = None;
                        if !summary.is_empty() {
                            existing.summary = Some(summary.clone());
                        }
                        existing
                    }
                    None => ChildAgentView {
                        child_session_id: id.clone(),
                        parent_session_id: parent_id.clone(),
                        title: format!("{agent_type} subagent"),
                        task: String::new(),
                        mode: agent_type.clone(),
                        model: "inherit".to_string(),
                        background: true,
                        worktree: false,
                        status: next_status,
                        current_tool: None,
                        tool_calls: 0,
                        tokens_used: 0,
                        stop_reason: None,
                        summary: Some(summary.clone()),
                        started_at_ms: None,
                        updated_at: String::new(),
                    },
                };
                s.upsert_child_agent(updated);
                s.update_tool_call_with(&id, &agent_type, |tool| {
                    tool.family = ToolFamily::Agent;
                    tool.child_session_id = Some(id.clone());
                    tool.status = if success {
                        ToolCallStatus::Completed
                    } else {
                        ToolCallStatus::Failed
                    };
                    tool.output = Some(summary.clone());
                    tool.meta = Some(if success { "done" } else { "failed" }.to_string());
                });
                if let Some(pid) = s.active_thread_id.clone() {
                    s.emit(UiCommand::RefreshSubagents { session_id: pid });
                }
            });
        }
        "steering_injected" => {
            if let Some(msg) = event.get("message").and_then(Value::as_str) {
                if let Some(completion) = parse_child_completion_text(msg) {
                    let id = completion.child_session_id.clone();
                    let agent_type = if completion.mode.is_empty() {
                        "agent".to_string()
                    } else {
                        completion.mode.clone()
                    };
                    let success = completion.success;
                    let summary = completion.result.clone();
                    let tool_calls = completion.tool_calls;
                    let tokens_used = completion.tokens_used;
                    let meta = if tool_calls > 0 {
                        format!(
                            "{} · {} tools",
                            if success { "done" } else { "failed" },
                            tool_calls
                        )
                    } else if success {
                        "done".to_string()
                    } else {
                        "failed".to_string()
                    };
                    selected.update(move |s, _| {
                        if let Some(existing) =
                            s.child_agents.iter_mut().find(|c| c.child_session_id == id)
                        {
                            existing.status = if success {
                                ChildAgentStatus::Completed
                            } else {
                                ChildAgentStatus::Failed
                            };
                            existing.current_tool = None;
                            existing.tool_calls = existing.tool_calls.max(tool_calls);
                            existing.tokens_used = existing.tokens_used.max(tokens_used);
                            if !summary.is_empty() {
                                existing.summary = Some(summary.clone());
                            }
                        }
                        s.update_tool_call_with(&id, &agent_type, |tool| {
                            tool.family = ToolFamily::Agent;
                            tool.child_session_id = Some(id.clone());
                            tool.status = if success {
                                ToolCallStatus::Completed
                            } else {
                                ToolCallStatus::Failed
                            };
                            if !summary.is_empty() {
                                tool.output = Some(summary);
                            }
                            tool.meta = Some(meta);
                        });
                    });
                } else if let Some(process_completion) = parse_process_completion_text(msg) {
                    selected.update(move |s, _| {
                        settle_background_process_turn(&mut s.turns, &process_completion);
                    });
                } else {
                    let text = msg.to_string();
                    selected.update(move |s, _| s.push_steered_user_message(&text));
                }
            }
        }
        "user_message" => {
            let title = event
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty());
            let message = event
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !message.is_empty() {
                let text = match title {
                    Some(t) => format!("{t} · {message}"),
                    None => message.to_string(),
                };
                let tone = match event.get("level").and_then(Value::as_str).unwrap_or("") {
                    "warning" => NoticeTone::Warning,
                    "success" => NoticeTone::Success,
                    _ => NoticeTone::Info,
                };
                selected.update(move |s, _| s.push_notice(text, tone));
            }
        }
        "tool_approval_required" => {
            let session_id = event
                .get("session_id")
                .and_then(Value::as_str)
                .or(active_session_id)
                .unwrap_or("")
                .to_string();
            let tool_call_id = event
                .get("tool_call_id")
                .or_else(|| event.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tool_name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let args = event.get("arguments").unwrap_or(&Value::Null);
            let parsed = parse_tool_arguments(&tool_name, args);
            let summary = if !parsed.summary.is_empty() {
                parsed.summary
            } else {
                event
                    .get("arguments")
                    .map(|v| v.to_string().chars().take(120).collect())
                    .unwrap_or_else(|| "Confirm tool execution".to_string())
            };
            let details = parsed.command.or(parsed.file_path).or(parsed.args_preview);
            selected.update(move |s, _| {
                s.set_pending_interaction(Some(PendingInteractionUi::ToolApproval(
                    PendingApprovalView {
                        session_id,
                        tool_call_id,
                        tool_name,
                        summary,
                        details,
                    },
                )));
            });
        }
        "error" => {
            let msg = event
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Unknown streaming error")
                .to_string();
            selected.update(move |s, _| {
                s.finish_stream();
                s.status_banner = Some(msg);
            });
        }
        "finish" | "done" => {
            selected.update(|s, _| s.finish_stream());
        }
        _ => {}
    }
    needs_state_fallback
}

fn map_sessions(list: Vec<WireSession>) -> Vec<ThreadSummary> {
    list.into_iter()
        .filter(|s| {
            // Defensively exclude delegated child subagents from the sidebar while preserving pinch continuations.
            s.parent_session_id.is_none() || s.is_pinch.unwrap_or(false)
        })
        .map(|s| ThreadSummary {
            id: s.id,
            title: s.title,
            project_dir: s.project_dir,
            working_dir: s.working_dir,
            agent_state: s.agent_state,
            updated_at: compact_timestamp(&s.updated_at),
            model: s.model,
            token_count: s.token_count,
        })
        .collect()
}

fn map_schedules(list: Vec<WireSchedule>) -> Vec<ScheduleSummary> {
    list.into_iter()
        .map(|s| ScheduleSummary {
            id: s.id,
            name: s.name,
            prompt: s.prompt,
            status: s.status,
            next_run_at: s.next_run_at,
        })
        .collect()
}

fn compact_timestamp(raw: &str) -> String {
    if raw.len() >= 16 {
        raw[5..16].replace('T', " ")
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projection::extract_message_markdown;

    #[test]
    fn parses_sse_lines_and_extracts_multiblock_messages() {
        let ev = parse_sse_data_line(r#"data: {"type":"text_delta","delta":"hello"}"#)
            .expect("valid SSE JSON");
        assert_eq!(ev["type"], "text_delta");
        assert_eq!(ev["delta"], "hello");
        assert!(parse_sse_data_line("data: [DONE]").is_none());
        assert!(parse_sse_data_line(": keep-alive").is_none());

        let blocks = json!([
            {"type": "thinking", "thinking": "internal"},
            {"type": "text", "text": "Part one"},
            {"type": "text", "text": "Part two"}
        ]);
        assert_eq!(extract_message_markdown(&blocks), "Part one\n\nPart two");
    }

    #[test]
    fn model_key_matching_prevents_mismatched_400_payloads() {
        let key_sonnet = json!({ "provider": "anthropic", "model_id": "claude-sonnet-5-5" });
        let key_opus = json!({ "provider": "anthropic", "model_id": "claude-opus-5-5" });
        assert!(model_key_matches("claude-sonnet-5-5", &key_sonnet));
        assert!(!model_key_matches("claude-sonnet-5-5", &key_opus));

        let catalog = ModelCatalogSnapshot {
            options: vec![ModelOption {
                id: "claude-sonnet-5-5".to_string(),
                display_name: "Claude Sonnet 5.5".to_string(),
                provider: "Anthropic".to_string(),
                provider_id: "anthropic".to_string(),
                key: Some(key_sonnet.clone()),
                context_window: 200_000,
                max_output: 64_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::High),
                reasoning_is_mandatory: true,
                reasoning_output_only: false,
                supports_fast_mode: false,
            }],
            default_model: Some("claude-sonnet-5-5".to_string()),
            default_key: Some(key_sonnet.clone()),
        };

        // Mismatched worker key is corrected to the catalog's matching key, and
        // mandatory reasoning clamps Off -> model default (High).
        let mut cur_m = Some("claude-sonnet-5-5".to_string());
        let mut cur_k = Some(key_opus.clone());
        let mut cur_t = ThinkingLevelUi::Off;
        sync_worker_model(&catalog, &mut cur_m, &mut cur_k, &mut cur_t);
        assert_eq!(cur_m.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(cur_k, Some(key_sonnet.clone()));
        assert_eq!(cur_t, ThinkingLevelUi::High);

        // Stale model not in configured providers falls back cleanly to matched default pair
        // and adopts the fallback model's default thinking level.
        let mut stale_m = Some("gpt-6.2-sol".to_string());
        let mut stale_k = Some(key_opus);
        let mut stale_t = ThinkingLevelUi::Low;
        sync_worker_model(&catalog, &mut stale_m, &mut stale_k, &mut stale_t);
        assert_eq!(stale_m.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(stale_k, Some(key_sonnet));
        assert_eq!(stale_t, ThinkingLevelUi::High);

        assert_eq!(
            folder_name_from_path("/home/burgess/Work/Mitsuro/"),
            "Mitsuro"
        );
        assert_eq!(folder_name_from_path("/"), "/");
    }

    #[test]
    fn parses_ask_user_questions_and_pending_interaction_snapshots() {
        let ask_args = json!({
            "questions": [
                {
                    "header": "Target",
                    "question": "Which surface should we ship first?",
                    "multiSelect": true,
                    "options": [
                        { "label": "Desktop", "description": "Native Rune client" },
                        { "label": "Mobile" }
                    ]
                }
            ]
        });
        let parsed_qs = parse_ask_user_questions(&ask_args);
        assert_eq!(parsed_qs.len(), 1);
        assert!(parsed_qs[0].multi_select);
        assert_eq!(parsed_qs[0].options.len(), 2);

        let snap_plan = json!({
            "kind": "plan_confirm",
            "tool_call_id": "plan-9",
            "title": "Ship Desktop Parity",
            "task_count": 2,
            "tasks": [
                { "description": "Add cards", "completed": true },
                { "description": "Wire attach", "completed": false }
            ]
        });
        match parse_pending_interaction_snapshot("sess-1", &snap_plan) {
            Some(PendingInteractionUi::PlanConfirm {
                session_id,
                tool_call_id,
                title,
                task_count,
                tasks,
            }) => {
                assert_eq!(session_id, "sess-1");
                assert_eq!(tool_call_id, "plan-9");
                assert_eq!(title, "Ship Desktop Parity");
                assert_eq!(task_count, 2);
                assert_eq!(tasks.len(), 2);
            }
            other => panic!("expected PlanConfirm, got {other:?}"),
        }

        let snap_approval = json!({
            "kind": "tool_approval",
            "tool_call": {
                "id": "call-7",
                "name": "bash",
                "arguments": {
                    "value": { "command": "cargo test -p mitsuro-ui" },
                    "redacted_paths": []
                }
            }
        });
        match parse_pending_interaction_snapshot("sess-1", &snap_approval) {
            Some(PendingInteractionUi::ToolApproval(view)) => {
                assert_eq!(view.tool_call_id, "call-7");
                assert_eq!(view.details.as_deref(), Some("cargo test -p mitsuro-ui"));
            }
            other => panic!("expected ToolApproval, got {other:?}"),
        }
    }

    #[test]
    fn parses_live_stream_envelope_recovery_and_partial_assistant() {
        let env_line = r#"data: {"generation":42,"sequence":7,"event":{"type":"text_delta","delta":"streaming"}}"#;
        let (gen, seq, ev) = parse_agent_stream_envelope(env_line).expect("valid envelope");
        assert_eq!(gen, 42);
        assert_eq!(seq, 7);
        assert_eq!(ev["type"], "text_delta");
        assert_eq!(ev["delta"], "streaming");

        let resumable = json!({
            "status": "interrupted",
            "last_error": "upstream socket closed",
            "decision": {
                "kind": "resumable",
                "latest_user_objective": "Finish live attach tests"
            }
        });
        let notice = parse_recovery_notice("idle", Some(&resumable)).expect("resumable notice");
        assert_eq!(
            notice.resumable_objective.as_deref(),
            Some("Finish live attach tests")
        );
        // Active streams should not show interrupted banner.
        assert!(parse_recovery_notice("streaming", Some(&resumable)).is_none());

        let partial = json!({
            "text": "Investigating",
            "thinking": "Checking routes",
            "citations": [{ "title": "Docs", "url": "https://example.com" }],
            "tool_calls": [
                {
                    "id": "tc-1",
                    "name": "bash",
                    "arguments": { "value": { "command": "cargo check" }, "redacted_paths": [] }
                }
            ]
        });
        let (txt, thought, cits, tools) = parse_live_partial_assistant(&partial);
        assert_eq!(txt, "Investigating");
        assert_eq!(thought, "Checking routes");
        assert_eq!(cits.len(), 1);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].command.as_deref(), Some("cargo check"));
    }

    #[test]
    fn sse_delta_batch_coalesces_tokens_and_preserves_non_delta_boundaries() {
        let mut batch = SseDeltaBatch::default();
        assert!(batch.is_empty());

        assert!(batch.push_event(&json!({ "type": "thinking_delta", "thinking": "Step 1. " })));
        assert!(batch.push_event(&json!({ "type": "thinking_delta", "delta": "Step 2." })));
        assert!(batch.push_event(&json!({ "type": "text_delta", "delta": "Hello " })));
        assert!(batch.push_event(&json!({ "type": "text_delta", "delta": "world" })));
        assert!(batch
            .push_event(&json!({ "type": "tool_output_delta", "id": "t1", "delta": "line1\n" })));
        assert!(batch
            .push_event(&json!({ "type": "tool_output_delta", "id": "t1", "delta": "line2\n" })));
        assert!(
            batch.push_event(&json!({ "type": "tool_output_delta", "id": "t2", "delta": "other" }))
        );

        // Non-delta structural events are NOT absorbed so the caller flushes first.
        assert!(
            !batch.push_event(&json!({ "type": "tool_call_start", "id": "t3", "name": "bash" }))
        );
        assert!(!batch.push_event(&json!({ "type": "finish" })));

        assert_eq!(batch.thinking, "Step 1. Step 2.");
        assert_eq!(batch.text, "Hello world");
        assert_eq!(batch.tool_outputs.len(), 2);
        assert_eq!(
            batch.tool_outputs[0],
            ("t1".to_string(), "line1\nline2\n".to_string())
        );
        assert_eq!(
            batch.tool_outputs[1],
            ("t2".to_string(), "other".to_string())
        );
    }

    #[test]
    fn thread_cache_enforces_lru_eviction_and_invalidation() {
        let mut cache = ThreadCache::new(2);
        let mk = |tokens: usize| CachedThread {
            working_dir: None,
            model: None,
            model_key: None,
            saved_perm: None,
            work_mode: None,
            permission_mode: None,
            token_count: tokens,
            turns: Vec::new(),
            tasks: Vec::new(),
        };
        cache.put("s1".into(), mk(10));
        cache.put("s2".into(), mk(20));
        // Touch s1 so s2 becomes LRU.
        assert_eq!(cache.get("s1").map(|c| c.token_count), Some(10));
        // Inserting s3 evicts s2.
        cache.put("s3".into(), mk(30));
        assert!(cache.get("s2").is_none());
        assert_eq!(cache.get("s1").map(|c| c.token_count), Some(10));
        assert_eq!(cache.get("s3").map(|c| c.token_count), Some(30));
        // Invalidation removes target cleanly.
        cache.remove("s1");
        assert!(cache.get("s1").is_none());
    }

    #[test]
    fn formats_canonical_mobile_pairing_deep_link() {
        let link = build_mobile_pairing_link(
            "https://honey-1.tail123.ts.net:8443",
            "mitsuro_remote_abc+123/xyz=",
        );
        assert_eq!(
            link,
            "mitsuro://connect?url=https%3A%2F%2Fhoney-1.tail123.ts.net%3A8443&token=mitsuro_remote_abc%2B123%2Fxyz%3D"
        );
    }
}
