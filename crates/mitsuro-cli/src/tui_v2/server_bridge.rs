//! Server-backed HTTP + `/ws/sync` bridge for the interactive TUI.
//!
//! Connects to a running `mitsuro serve` instance (or auto-starts a detached
//! loopback `mitsuro serve --desktop-managed` daemon unless `--local` is set),
//! keeps a persistent auto-reconnecting `/ws/sync` WebSocket open, and routes
//! session loading, chat/steer/tool-result streaming, approvals, cancellation,
//! and real-time composer draft sync through the server so TUI, Rune Desktop,
//! Mobile, and Web stay live in lockstep.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use futures::{SinkExt, StreamExt};
use mitsuro_core::agent::loop_events::{LoopStopReason, PlanTaskInfo};
use mitsuro_core::agent::LoopEvent;
use mitsuro_core::ai::models::ModelKey;
use mitsuro_core::ai::types::{Content, ModelMessage, Role};
use mitsuro_core::storage::{SessionRecoveryState, WorkMode};
use mitsuro_core::tools::registry::PermissionMode;
use mitsuro_protocol::{
    SessionDraftDto, SyncClientMessage, SyncServerMessage, WorkspaceContinuityResponse,
};
use mitsuro_server::types::AgenticEvent;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio_tungstenite::tungstenite::Message;

use super::services::{LoadedSession, RecentSession};

const DRAFT_DEBOUNCE_MS: u64 = 50;
const RECONNECT_MIN_DELAY: Duration = Duration::from_millis(500);
const RECONNECT_MAX_DELAY: Duration = Duration::from_secs(5);

/// Outbound commands sent to the background `/ws/sync` WebSocket worker.
#[derive(Debug, Clone)]
enum SyncCommand {
    SubscribeSession {
        session_id: String,
        after_generation: u64,
        after_sequence: u64,
        focus: bool,
    },
    SubscribeDraft {
        draft_key: String,
    },
    UpdateDraft {
        draft_key: String,
        session_id: Option<String>,
        text: String,
        cursor_offset: Option<u32>,
    },
    NoteStreamCursor {
        session_id: String,
        generation: u64,
        sequence: u64,
    },
}

#[derive(Clone)]
struct PendingDraft {
    draft_key: String,
    session_id: Option<String>,
    text: String,
    cursor_offset: Option<u32>,
}

#[derive(Clone)]
enum ActiveTarget {
    Session {
        session_id: String,
        generation: u64,
        sequence: u64,
        focus: bool,
    },
    Draft {
        draft_key: String,
    },
}

/// Abort-safe tracker of sessions currently streaming via a local HTTP SSE
/// request initiated by this TUI so `/ws/sync` `AgentEvent` frames for those
/// same turns are not double-applied.
#[derive(Clone, Default)]
struct LocalSseTracker {
    active: Arc<Mutex<HashMap<String, usize>>>,
    aborts: Arc<Mutex<HashMap<String, AbortHandle>>>,
}

impl LocalSseTracker {
    fn begin(&self, session_id: &str) -> LocalSseGuard {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        *map.entry(session_id.to_owned()).or_insert(0) += 1;
        LocalSseGuard {
            session_id: session_id.to_owned(),
            tracker: self.clone(),
        }
    }

    fn register_abort(&self, session_id: &str, handle: AbortHandle) {
        let mut map = self.aborts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = map.insert(session_id.to_owned(), handle) {
            prev.abort();
        }
    }

    fn promote_abort(&self, from_key: &str, to_session_id: &str) {
        let mut map = self.aborts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = map.remove(from_key) {
            if let Some(prev) = map.insert(to_session_id.to_owned(), handle) {
                prev.abort();
            }
        }
    }

    fn abort_session(&self, session_id: &str) {
        if let Some(handle) = self
            .aborts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
        {
            handle.abort();
        }
    }

    fn is_streaming(&self, session_id: &str) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .copied()
            .unwrap_or(0)
            > 0
    }
}

struct LocalSseGuard {
    session_id: String,
    tracker: LocalSseTracker,
}

impl Drop for LocalSseGuard {
    fn drop(&mut self) {
        let mut map = self
            .tracker
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&self.session_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&self.session_id);
            }
        }
    }
}

/// Async events pushed from `TuiServerBridge` into `PreviewApp`'s main loop.
pub enum TuiServerEvent {
    Sync(SyncServerMessage),
    LoadedSession {
        loaded: LoadedSession,
        working_dir: Option<String>,
        work_mode: WorkMode,
        permission_mode: PermissionMode,
        is_live: bool,
        draft: Option<SessionDraftDto>,
        cursor: (u64, u64),
    },
    LoadSessionError {
        session_id: String,
        error: String,
    },
    SessionBound {
        session_id: String,
        title: String,
    },
    LocalStreamEvent {
        session_id: String,
        event: LoopEvent,
    },
    LocalStreamEnded {
        session_id: String,
    },
    LocalStreamError {
        session_id: String,
        error: String,
    },
    SessionsRefreshed(Vec<RecentSession>),
    DevicePairingInvitation {
        invitation: mitsuro_protocol::PairingInvitationDto,
    },
    DevicePairingOverview(mitsuro_protocol::PairingOverviewDto),
    DevicePairingNotice(String),
    DevicePairingError(String),
}

/// Parameters for starting a server-backed chat turn from the TUI.
pub struct ServerChatParams {
    pub session_id: Option<String>,
    pub message: String,
    pub content: Vec<Content>,
    pub working_dir: String,
    pub model: Option<String>,
    pub model_key: Option<ModelKey>,
    pub thinking_level: &'static str,
    pub work_mode: WorkMode,
    pub permission_mode: PermissionMode,
    pub fast_mode: bool,
    pub draft_key: String,
}

/// Handle to the connected `mitsuro serve` instance and live `/ws/sync` worker.
pub struct TuiServerBridge {
    base_url: String,
    client_id: String,
    http: reqwest::Client,
    sync_tx: mpsc::UnboundedSender<SyncCommand>,
    event_tx: mpsc::UnboundedSender<TuiServerEvent>,
    local_sse: LocalSseTracker,
    pairing_poll_abort: Arc<Mutex<Option<AbortHandle>>>,
}

impl TuiServerBridge {
    /// Connect to a running or auto-started `mitsuro serve` instance unless
    /// `local_only` is set. Returns `None` cleanly if offline fallback applies.
    pub async fn connect(
        local_only: bool,
        explicit_server_url: Option<&str>,
        cwd: &Path,
    ) -> Option<(Self, mpsc::UnboundedReceiver<TuiServerEvent>)> {
        if local_only {
            return None;
        }
        let base_url = match crate::oneshot::resolve_or_autostart_server(explicit_server_url).await
        {
            Ok(url) => url,
            Err(error) => {
                tracing::warn!(%error, "TUI server unavailable; falling back to local mode");
                return None;
            }
        };

        let client_id = format!("tui-{}", uuid::Uuid::new_v4());
        let mut headers = HeaderMap::new();
        if let Ok(val) = HeaderValue::from_str(&client_id) {
            headers.insert(HeaderName::from_static("x-mitsuro-client-id"), val);
        }
        headers.insert(
            HeaderName::from_static("x-mitsuro-surface"),
            HeaderValue::from_static("tui"),
        );
        if let Ok(token) = mitsuro_core::identity::env_var("MITSURO_REMOTE_ACCESS_TOKEN")
            .or_else(|_| mitsuro_core::identity::env_var("MITSURO_API_TOKEN"))
        {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                if let Ok(val) = HeaderValue::from_str(&format!("Bearer {trimmed}")) {
                    headers.insert(reqwest::header::AUTHORIZATION, val);
                }
            }
        }

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(10))
            .build()
            .ok()?;

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let working_dir = cwd.to_string_lossy().to_string();
        let sync_tx = spawn_sync_worker(
            base_url.clone(),
            client_id.clone(),
            working_dir,
            event_tx.clone(),
        );

        Some((
            Self {
                base_url,
                client_id,
                http,
                sync_tx,
                event_tx,
                local_sse: LocalSseTracker::default(),
                pairing_poll_abort: Arc::new(Mutex::new(None)),
            },
            event_rx,
        ))
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn is_locally_streaming(&self, session_id: &str) -> bool {
        self.local_sse.is_streaming(session_id)
    }

    pub fn subscribe_session(
        &self,
        session_id: &str,
        after_generation: u64,
        after_sequence: u64,
        focus: bool,
    ) {
        let _ = self.sync_tx.send(SyncCommand::SubscribeSession {
            session_id: session_id.to_owned(),
            after_generation,
            after_sequence,
            focus,
        });
    }

    pub fn subscribe_draft(&self, draft_key: &str) {
        let _ = self.sync_tx.send(SyncCommand::SubscribeDraft {
            draft_key: draft_key.to_owned(),
        });
    }

    pub fn update_draft(
        &self,
        draft_key: &str,
        session_id: Option<&str>,
        text: String,
        cursor_offset: Option<u32>,
    ) {
        let _ = self.sync_tx.send(SyncCommand::UpdateDraft {
            draft_key: draft_key.to_owned(),
            session_id: session_id.map(ToOwned::to_owned),
            text,
            cursor_offset,
        });
    }

    pub fn note_stream_cursor(&self, session_id: &str, generation: u64, sequence: u64) {
        let _ = self.sync_tx.send(SyncCommand::NoteStreamCursor {
            session_id: session_id.to_owned(),
            generation,
            sequence,
        });
    }

    /// Query server continuity recommendation for the TUI's launch directory.
    pub async fn fetch_continuity(&self, working_dir: &str) -> Result<WorkspaceContinuityResponse> {
        let mut url = reqwest::Url::parse(&format!("{}/api/sessions/continuity", self.base_url))
            .context("invalid server URL")?;
        if !working_dir.trim().is_empty() {
            url.query_pairs_mut()
                .append_pair("working_dir", working_dir);
        }
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .context("fetching workspace continuity")?;
        if !resp.status().is_success() {
            return Err(anyhow!("continuity request failed: {}", resp.status()));
        }
        resp.json::<WorkspaceContinuityResponse>()
            .await
            .context("decoding workspace continuity")
    }

    /// Refresh the global session list from the server (all directories/surfaces).
    pub fn refresh_sessions(&self) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let Ok(resp) = http.get(format!("{base_url}/api/sessions")).send().await else {
                return;
            };
            if !resp.status().is_success() {
                return;
            }
            let Ok(items) = resp.json::<Vec<ServerSessionDto>>().await else {
                return;
            };
            let sessions = items
                .into_iter()
                .filter(|s| s.session_type.eq_ignore_ascii_case("code"))
                .take(200)
                .map(|s| RecentSession {
                    session_id: s.id,
                    title: s.title,
                    model: s.model,
                })
                .collect();
            let _ = event_tx.send(TuiServerEvent::SessionsRefreshed(sessions));
        });
    }

    /// Asynchronously hydrate a session's transcript, live execution state, and
    /// active composer draft from the server.
    pub fn load_session(&self, session_id: &str) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        let sid = session_id.to_owned();
        tokio::spawn(async move {
            match fetch_session_bundle(&http, &base_url, &sid).await {
                Ok(event) => {
                    let _ = event_tx.send(event);
                }
                Err(error) => {
                    let _ = event_tx.send(TuiServerEvent::LoadSessionError {
                        session_id: sid,
                        error: error.to_string(),
                    });
                }
            }
        });
    }

    /// Start a chat turn over `POST /api/chat` (creating the session first via
    /// `POST /api/sessions` if `session_id` is `None` so `/ws/sync` can bind
    /// immediately) and register its abort handle for cancellation.
    pub fn send_chat(&self, params: ServerChatParams) {
        let known_sid = params.session_id.clone();
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        let sync_tx = self.sync_tx.clone();
        let local_sse = self.local_sse.clone();

        let task = tokio::spawn(async move {
            let session_id = match params.session_id {
                Some(id) => id,
                None => {
                    let create_body = json!({
                        "working_dir": params.working_dir,
                        "project_dir": params.working_dir,
                        "model": params.model,
                        "model_key": params.model_key,
                        "session_type": "code",
                        "permission_mode": params.permission_mode,
                    });
                    let resp = match http
                        .post(format!("{base_url}/api/sessions"))
                        .json(&create_body)
                        .send()
                        .await
                    {
                        Ok(r) => r,
                        Err(err) => {
                            let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                                session_id: String::new(),
                                error: format!("Failed to create session: {err}"),
                            });
                            return;
                        }
                    };
                    if !resp.status().is_success() {
                        let status = resp.status();
                        let body = resp.text().await.unwrap_or_default();
                        let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                            session_id: String::new(),
                            error: format!("Failed to create session ({status}): {body}"),
                        });
                        return;
                    }
                    let created = match resp.json::<ServerSessionDto>().await {
                        Ok(c) => c,
                        Err(err) => {
                            let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                                session_id: String::new(),
                                error: format!("Invalid session creation response: {err}"),
                            });
                            return;
                        }
                    };
                    let _ = sync_tx.send(SyncCommand::SubscribeSession {
                        session_id: created.id.clone(),
                        after_generation: 0,
                        after_sequence: 0,
                        focus: true,
                    });
                    local_sse.promote_abort("__pending__", &created.id);
                    let _ = event_tx.send(TuiServerEvent::SessionBound {
                        session_id: created.id.clone(),
                        title: created.title,
                    });
                    created.id
                }
            };

            let _guard = local_sse.begin(&session_id);
            let content_blocks = content_to_wire_blocks(&params.content);
            let body = json!({
                "session_id": session_id,
                "message": params.message,
                "content": content_blocks,
                "working_dir": params.working_dir,
                "project_dir": params.working_dir,
                "session_type": "code",
                "model": params.model,
                "model_key": params.model_key,
                "thinking_enabled": params.thinking_level,
                "mode": params.work_mode,
                "permission_mode": params.permission_mode,
                "fast_mode": params.fast_mode,
                "draft_key": params.draft_key,
            });

            stream_sse_request(
                &http,
                format!("{base_url}/api/chat"),
                body,
                &session_id,
                &event_tx,
            )
            .await;
        });

        let abort_key = known_sid.as_deref().unwrap_or("__pending__");
        self.local_sse
            .register_abort(abort_key, task.abort_handle());
    }

    /// Inject live steering into an already running session on the server.
    pub fn send_steer(&self, session_id: &str, message: String, content: Vec<Content>) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        let sid = session_id.to_owned();
        tokio::spawn(async move {
            let body = json!({
                "session_id": sid,
                "message": message,
                "content": content_to_wire_blocks(&content),
            });
            match http
                .post(format!("{base_url}/api/chat/steer"))
                .json(&body)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {}
                Ok(resp) => {
                    let status = resp.status();
                    let detail = resp.text().await.unwrap_or_default();
                    let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                        session_id: sid,
                        error: format!("Steer failed ({status}): {detail}"),
                    });
                }
                Err(err) => {
                    let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                        session_id: sid,
                        error: format!("Steer request failed: {err}"),
                    });
                }
            }
        });
    }

    /// Approve or deny a pending supervised tool call on the server.
    pub fn send_tool_approval(&self, session_id: &str, tool_call_id: String, approved: bool) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        let sid = session_id.to_owned();
        tokio::spawn(async move {
            let body = json!({
                "session_id": sid,
                "tool_call_id": tool_call_id,
                "approved": approved,
            });
            match http
                .post(format!("{base_url}/api/sessions/{sid}/tool-approval"))
                .json(&body)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {}
                Ok(resp) => {
                    let status = resp.status();
                    let detail = resp.text().await.unwrap_or_default();
                    let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                        session_id: sid,
                        error: format!("Tool approval failed ({status}): {detail}"),
                    });
                }
                Err(err) => {
                    let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                        session_id: sid,
                        error: format!("Tool approval request failed: {err}"),
                    });
                }
            }
        });
    }

    /// Answer a pending `AskUserQuestion` or `PlanConfirm` interaction via
    /// `POST /api/chat/tool-result` and stream the resumed turn.
    pub fn send_tool_result(
        &self,
        session_id: &str,
        tool_call_id: String,
        result: String,
        thinking_level: &'static str,
        fast_mode: bool,
        permission_mode: PermissionMode,
    ) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        let local_sse = self.local_sse.clone();
        let sid = session_id.to_owned();
        let sid_for_abort = sid.clone();

        let task = tokio::spawn(async move {
            let _guard = local_sse.begin(&sid);
            let body = json!({
                "session_id": sid,
                "tool_call_id": tool_call_id,
                "result": result,
                "thinking_level": thinking_level,
                "fast_mode": fast_mode,
                "permission_mode": permission_mode,
            });
            stream_sse_request(
                &http,
                format!("{base_url}/api/chat/tool-result"),
                body,
                &sid,
                &event_tx,
            )
            .await;
        });

        self.local_sse
            .register_abort(&sid_for_abort, task.abort_handle());
    }

    /// Cancel an active server-side run and abort any local SSE reader for it.
    pub fn cancel_session(&self, session_id: &str) {
        self.local_sse.abort_session(session_id);
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let sid = session_id.to_owned();
        tokio::spawn(async move {
            let _ = http
                .post(format!("{base_url}/api/sessions/{sid}/cancel"))
                .send()
                .await;
        });
    }

    /// Rename a session on the server so all connected surfaces receive `SessionUpdated`.
    pub fn update_session_title(&self, session_id: &str, title: String) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let sid = session_id.to_owned();
        tokio::spawn(async move {
            let _ = http
                .patch(format!("{base_url}/api/sessions/{sid}"))
                .json(&json!({ "title": title }))
                .send()
                .await;
        });
    }

    pub fn stop_device_pairing_poll(&self) {
        if let Ok(mut guard) = self.pairing_poll_abort.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }

    pub fn refresh_device_pairing(&self) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            if let Ok(resp) = http
                .get(format!("{base_url}/api/device-pairing"))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(overview) = resp.json::<mitsuro_protocol::PairingOverviewDto>().await
                    {
                        let _ = event_tx.send(TuiServerEvent::DevicePairingOverview(overview));
                    }
                }
            }
        });
    }

    /// Create a fresh 2-minute one-use pairing QR invitation and poll for phone claims.
    pub fn create_device_pairing_invitation(&self) {
        self.stop_device_pairing_poll();
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        let poll_slot = Arc::clone(&self.pairing_poll_abort);
        tokio::spawn(async move {
            #[derive(Deserialize)]
            struct AccessTailscale {
                #[serde(default)]
                url: Option<String>,
            }
            #[derive(Deserialize)]
            struct AccessPayload {
                #[serde(default)]
                remote_access_enabled: bool,
                #[serde(default)]
                remote_launch_url: Option<String>,
                tailscale: AccessTailscale,
            }

            let mut access = match http
                .get(format!("{base_url}/api/server/access"))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => resp.json::<AccessPayload>().await.ok(),
                _ => None,
            };
            if access.as_ref().is_some_and(|a| !a.remote_access_enabled) {
                if let Ok(resp) = http
                    .patch(format!("{base_url}/api/server/access"))
                    .json(&json!({ "enabled": true }))
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(updated) = resp.json::<AccessPayload>().await {
                            access = Some(updated);
                        }
                    }
                }
            }
            let origin = access
                .and_then(|a| a.remote_launch_url.or(a.tailscale.url))
                .unwrap_or_else(|| base_url.clone());

            match http
                .post(format!("{base_url}/api/device-pairing/invitations"))
                .json(&json!({ "origin": origin }))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    match resp.json::<mitsuro_protocol::PairingInvitationDto>().await {
                        Ok(invitation) => {
                            let expires_at = invitation.expires_at;
                            let _ = event_tx
                                .send(TuiServerEvent::DevicePairingInvitation { invitation });
                            let poll_http = http.clone();
                            let poll_base = base_url.clone();
                            let poll_tx = event_tx.clone();
                            let handle = tokio::spawn(async move {
                                let mut interval =
                                    tokio::time::interval(Duration::from_millis(1500));
                                for _ in 0..90 {
                                    interval.tick().await;
                                    if let Ok(resp) = poll_http
                                        .get(format!("{poll_base}/api/device-pairing"))
                                        .send()
                                        .await
                                    {
                                        if resp.status().is_success() {
                                            if let Ok(overview) = resp
                                                .json::<mitsuro_protocol::PairingOverviewDto>()
                                                .await
                                            {
                                                let _ = poll_tx.send(
                                                    TuiServerEvent::DevicePairingOverview(overview),
                                                );
                                            }
                                        }
                                    }
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .map_or(0, |d| d.as_secs() as i64);
                                    if now >= expires_at {
                                        break;
                                    }
                                }
                            });
                            if let Ok(mut guard) = poll_slot.lock() {
                                if let Some(prev) = guard.replace(handle.abort_handle()) {
                                    prev.abort();
                                }
                            }
                        }
                        Err(err) => {
                            let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                                "Invalid pairing response: {err}"
                            )));
                        }
                    }
                }
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await.unwrap_or_default();
                    let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                        "Could not create QR ({status}): {}",
                        body.trim()
                    )));
                }
                Err(err) => {
                    let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                        "Could not reach server: {err}"
                    )));
                }
            }
        });
    }

    pub fn approve_device_pairing(&self, invitation_id: String) {
        self.stop_device_pairing_poll();
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            match http
                .post(format!(
                    "{base_url}/api/device-pairing/invitations/{invitation_id}/approve"
                ))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let name = resp
                        .json::<mitsuro_protocol::PairedDeviceDto>()
                        .await
                        .map(|d| d.name)
                        .unwrap_or_else(|_| "device".to_owned());
                    let _ = event_tx.send(TuiServerEvent::DevicePairingNotice(format!(
                        "Approved {name} — device paired."
                    )));
                }
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await.unwrap_or_default();
                    let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                        "Approve failed ({status}): {}",
                        body.trim()
                    )));
                }
                Err(err) => {
                    let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                        "Approve request failed: {err}"
                    )));
                }
            }
            if let Ok(resp) = http
                .get(format!("{base_url}/api/device-pairing"))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(overview) = resp.json::<mitsuro_protocol::PairingOverviewDto>().await
                    {
                        let _ = event_tx.send(TuiServerEvent::DevicePairingOverview(overview));
                    }
                }
            }
        });
    }

    pub fn cancel_device_pairing(&self, invitation_id: String) {
        self.stop_device_pairing_poll();
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let _ = http
                .delete(format!(
                    "{base_url}/api/device-pairing/invitations/{invitation_id}"
                ))
                .send()
                .await;
            if let Ok(resp) = http
                .get(format!("{base_url}/api/device-pairing"))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(overview) = resp.json::<mitsuro_protocol::PairingOverviewDto>().await
                    {
                        let _ = event_tx.send(TuiServerEvent::DevicePairingOverview(overview));
                    }
                }
            }
        });
    }

    pub fn revoke_paired_device(&self, device_id: String) {
        let http = self.http.clone();
        let base_url = self.base_url.clone();
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            match http
                .delete(format!("{base_url}/api/device-pairing/devices/{device_id}"))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let _ = event_tx.send(TuiServerEvent::DevicePairingNotice(
                        "Paired device access revoked.".to_owned(),
                    ));
                }
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.text().await.unwrap_or_default();
                    let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                        "Revoke failed ({status}): {}",
                        body.trim()
                    )));
                }
                Err(err) => {
                    let _ = event_tx.send(TuiServerEvent::DevicePairingError(format!(
                        "Revoke request failed: {err}"
                    )));
                }
            }
            if let Ok(resp) = http
                .get(format!("{base_url}/api/device-pairing"))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(overview) = resp.json::<mitsuro_protocol::PairingOverviewDto>().await
                    {
                        let _ = event_tx.send(TuiServerEvent::DevicePairingOverview(overview));
                    }
                }
            }
        });
    }
}

/// Convert a surface slug (`ios`, `desktop`, `web`, `tui`, ...) to a concise label.
pub fn friendly_surface_label(surface: &str) -> String {
    match surface.trim().to_ascii_lowercase().as_str() {
        "ios" => "iPhone".to_owned(),
        "android" => "Android".to_owned(),
        "desktop" | "rune" => "Desktop".to_owned(),
        "web" => "Web".to_owned(),
        "tui" | "cli" => "TUI".to_owned(),
        "" => "Another device".to_owned(),
        other => other.to_owned(),
    }
}

/// Extract plain display text from a `SyncServerMessage::UserMessageAdded` `content` payload.
pub fn extract_user_message_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    if let Some(arr) = content.as_array() {
        let parts: Vec<&str> = arr
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    String::new()
}

/// Parse a `/ws/sync` `AgentEvent` JSON payload into TUI's canonical `LoopEvent`.
pub fn agentic_event_json_to_loop_event(value: &Value) -> Option<LoopEvent> {
    let agentic: AgenticEvent = serde_json::from_value(value.clone()).ok()?;
    agentic_event_to_loop_event(agentic)
}

pub fn agentic_event_to_loop_event(event: AgenticEvent) -> Option<LoopEvent> {
    match event {
        AgenticEvent::TextDelta { delta } => Some(LoopEvent::TextDelta { delta }),
        AgenticEvent::TextDeltaWithCitations { delta, citations } => {
            Some(LoopEvent::TextDeltaWithCitations { delta, citations })
        }
        AgenticEvent::ThinkingDelta { thinking } => Some(LoopEvent::ThinkingDelta { thinking }),
        AgenticEvent::ThinkingComplete {
            thinking,
            signature,
        } => Some(LoopEvent::ThinkingComplete {
            thinking,
            signature,
        }),
        AgenticEvent::ToolCallStart { id, name } => Some(LoopEvent::ToolCallStart { id, name }),
        AgenticEvent::ToolCallPreparing {
            id,
            name,
            received_bytes,
        } => Some(LoopEvent::ToolCallPreparing {
            id,
            name,
            received_bytes,
        }),
        AgenticEvent::ToolCallComplete {
            id,
            name,
            arguments,
        } => Some(LoopEvent::ToolCallComplete {
            id,
            name,
            arguments,
        }),
        AgenticEvent::ToolExecuting { id, name } => Some(LoopEvent::ToolExecuting { id, name }),
        AgenticEvent::ToolOutputDelta { id, delta } => {
            Some(LoopEvent::ToolOutputDelta { id, delta })
        }
        AgenticEvent::ToolResult {
            id,
            output,
            is_error,
        } => Some(LoopEvent::ToolResult {
            id,
            output,
            is_error,
        }),
        AgenticEvent::ServerToolStart { id, name } => Some(LoopEvent::ServerToolStart { id, name }),
        AgenticEvent::ServerToolComplete { id, name } => {
            Some(LoopEvent::ServerToolComplete { id, name })
        }
        AgenticEvent::WebSearchResults {
            tool_use_id,
            results,
        } => Some(LoopEvent::WebSearchResults {
            tool_use_id,
            results,
        }),
        AgenticEvent::WebFetchResult {
            tool_use_id,
            content,
        } => Some(LoopEvent::WebFetchResult {
            tool_use_id,
            content,
        }),
        AgenticEvent::ServerToolError {
            tool_use_id,
            error_code,
        } => Some(LoopEvent::ServerToolError {
            tool_use_id,
            error_code,
        }),
        AgenticEvent::AwaitingInput {
            tool_call_id,
            tool_name,
        } => Some(LoopEvent::AwaitingInput {
            tool_call_id,
            tool_name,
        }),
        AgenticEvent::ModeChange { mode, reason } => Some(LoopEvent::ModeChange { mode, reason }),
        AgenticEvent::PlanUpdate { items } => Some(LoopEvent::PlanUpdate {
            tasks: items
                .into_iter()
                .map(|item| PlanTaskInfo {
                    description: item.content,
                    completed: item.completed,
                })
                .collect(),
        }),
        AgenticEvent::WorkflowUpdated {
            goal_id,
            aggregate_revision,
            operation_id,
        } => Some(LoopEvent::WorkflowUpdated {
            goal_id,
            aggregate_revision,
            operation_id,
        }),
        AgenticEvent::PlanComplete {
            tool_call_id,
            title,
            task_count,
        } => Some(LoopEvent::PlanComplete {
            tool_call_id,
            title,
            task_count,
        }),
        AgenticEvent::AgentSleeping {
            duration_secs,
            reason,
        } => Some(LoopEvent::AgentSleeping {
            duration_secs,
            reason,
        }),
        AgenticEvent::TurnComplete { turn, has_more } => {
            Some(LoopEvent::TurnComplete { turn, has_more })
        }
        AgenticEvent::RunBudgetResolved { max_turns, source } => {
            Some(LoopEvent::RunBudgetResolved { max_turns, source })
        }
        AgenticEvent::ProviderRequestPrepared { turn, diagnostics } => {
            Some(LoopEvent::ProviderRequestPrepared { turn, diagnostics })
        }
        AgenticEvent::MicrocompactionApplied {
            turn,
            generation,
            message_count,
            history_rewritten,
            tool_inputs_rewritten,
        } => Some(LoopEvent::MicrocompactionApplied {
            turn,
            generation,
            message_count,
            history_rewritten,
            tool_inputs_rewritten,
        }),
        AgenticEvent::ProgressGuard { telemetry } => Some(LoopEvent::ProgressGuard { telemetry }),
        AgenticEvent::TickInjected { tick_number } => Some(LoopEvent::TickInjected { tick_number }),
        AgenticEvent::Usage {
            prompt_tokens,
            input_tokens,
            completion_tokens,
            reasoning_tokens,
            cache_creation_input_tokens,
            cache_read_input_tokens,
            total_tokens,
        } => Some(LoopEvent::Usage {
            prompt_tokens,
            input_tokens,
            completion_tokens,
            reasoning_tokens,
            cache_creation_input_tokens,
            cache_read_input_tokens,
            total_tokens,
        }),
        AgenticEvent::SessionPinched {
            reason,
            source_session_id,
            new_session_id,
            estimated_tokens_before,
        } => Some(LoopEvent::SessionPinched {
            reason,
            source_session_id,
            new_session_id,
            estimated_tokens_before,
        }),
        AgenticEvent::ContextCompactionStarted { reason } => {
            Some(LoopEvent::ContextCompactionStarted { reason })
        }
        AgenticEvent::ContextCompacted {
            reason,
            estimated_tokens_before,
            estimated_tokens_after,
            replaced_messages,
            checkpoint_id,
            compaction_count,
        } => Some(LoopEvent::ContextCompacted {
            reason,
            estimated_tokens_before,
            estimated_tokens_after,
            replaced_messages,
            checkpoint_id,
            compaction_count,
        }),
        AgenticEvent::Finish {
            session_id,
            stop_reason,
        } => Some(LoopEvent::Finished {
            session_id,
            stop_reason: parse_stop_reason(&stop_reason),
        }),
        AgenticEvent::TitleUpdate { title } => Some(LoopEvent::TitleGenerated { title }),
        AgenticEvent::ToolApprovalRequired {
            id,
            name,
            arguments,
        } => Some(LoopEvent::ToolApprovalRequired {
            id,
            name,
            arguments,
        }),
        AgenticEvent::ToolApproved { id } => Some(LoopEvent::ToolApproved { id }),
        AgenticEvent::ToolDenied { id } => Some(LoopEvent::ToolDenied { id }),
        AgenticEvent::SteeringInjected {
            pending_id,
            message,
        } => Some(LoopEvent::SteeringInjected {
            pending_id,
            message,
        }),
        AgenticEvent::Error { error } => Some(LoopEvent::Error { error }),
        AgenticEvent::AgentBackgroundStarted {
            delegated_run_id,
            agent_type,
            description,
        } => Some(LoopEvent::AgentBackgroundStarted {
            delegated_run_id,
            agent_type,
            description,
        }),
        AgenticEvent::AgentBackgroundCompleted {
            delegated_run_id,
            agent_type,
            success,
            summary,
        } => Some(LoopEvent::AgentBackgroundCompleted {
            delegated_run_id,
            agent_type,
            success,
            summary,
        }),
        AgenticEvent::UserMessage {
            title,
            message,
            level,
        } => Some(LoopEvent::UserMessage {
            title,
            message,
            level,
        }),
        AgenticEvent::ClassifierDecision {
            tool_name,
            decision,
            reason,
            stage,
        } => Some(LoopEvent::ClassifierDecision {
            tool_name,
            decision,
            reason,
            stage,
        }),
        AgenticEvent::Lagged { .. }
        | AgenticEvent::WorkerInputStaged { .. }
        | AgenticEvent::WorkerResponsePending { .. }
        | AgenticEvent::WorkerResponseCommitted { .. } => None,
    }
}

fn parse_stop_reason(raw: &str) -> LoopStopReason {
    match raw.trim().to_ascii_lowercase().as_str() {
        "completed" => LoopStopReason::Completed,
        "awaiting_input" => LoopStopReason::AwaitingInput,
        "sleeping" => LoopStopReason::Sleeping,
        "budget_exhausted" => LoopStopReason::BudgetExhausted,
        "provider_error" => LoopStopReason::ProviderError,
        "loop_guard_triggered" => LoopStopReason::LoopGuardTriggered,
        "stream_idle_timeout" => LoopStopReason::StreamIdleTimeout,
        "user_abort" => LoopStopReason::UserAbort,
        "pinched" => LoopStopReason::Pinched,
        "pinch_failed" => LoopStopReason::PinchFailed,
        _ => LoopStopReason::Completed,
    }
}

fn content_to_wire_blocks(content: &[Content]) -> Vec<Value> {
    let mut blocks = Vec::new();
    for item in content {
        match item {
            Content::Text { text, .. } => {
                blocks.push(json!({ "type": "text", "text": text }));
            }
            Content::Image { image, .. } => {
                if let Some(base64) = image.base64.as_deref() {
                    blocks.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": image.media_type.as_deref().unwrap_or("image/png"),
                            "data": base64,
                        }
                    }));
                } else if let Some(url) = image.url.as_deref() {
                    blocks.push(json!({
                        "type": "image",
                        "source": {
                            "type": "url",
                            "url": url,
                        }
                    }));
                }
            }
            _ => {}
        }
    }
    blocks
}

#[derive(Debug, Deserialize)]
struct ServerSessionDto {
    id: String,
    title: String,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    token_count: Option<usize>,
    #[serde(default)]
    session_type: String,
    #[serde(default)]
    mode: WorkMode,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    permission_mode: PermissionMode,
}

#[derive(Debug, Deserialize)]
struct ServerMessageDto {
    role: String,
    content: Value,
}

#[derive(Debug, Deserialize)]
struct ServerSessionWithMessagesDto {
    session: ServerSessionDto,
    #[serde(default)]
    messages: Vec<ServerMessageDto>,
}

#[derive(Debug, Deserialize)]
struct ServerSessionStateDto {
    #[serde(default)]
    agent_state: String,
    #[serde(default)]
    mode: WorkMode,
    #[serde(default)]
    permission_mode: PermissionMode,
    #[serde(default)]
    recovery: Option<SessionRecoveryState>,
    #[serde(default)]
    agent_stream_generation: u64,
    #[serde(default)]
    agent_stream_sequence: u64,
}

async fn fetch_session_bundle(
    http: &reqwest::Client,
    base_url: &str,
    session_id: &str,
) -> Result<TuiServerEvent> {
    let session_fut = http
        .get(format!("{base_url}/api/sessions/{session_id}"))
        .send();
    let state_fut = http
        .get(format!("{base_url}/api/sessions/{session_id}/state"))
        .send();
    let draft_fut = http
        .get(format!("{base_url}/api/sessions/{session_id}/draft"))
        .send();

    let (session_res, state_res, draft_res) = tokio::join!(session_fut, state_fut, draft_fut);
    let session_resp = session_res.context("fetching session transcript")?;
    if !session_resp.status().is_success() {
        return Err(anyhow!(
            "session fetch failed with status {}",
            session_resp.status()
        ));
    }
    let payload: ServerSessionWithMessagesDto = session_resp
        .json()
        .await
        .context("decoding session transcript")?;

    let state: Option<ServerSessionStateDto> = match state_res {
        Ok(resp) if resp.status().is_success() => resp.json().await.ok(),
        _ => None,
    };
    let draft: Option<SessionDraftDto> = match draft_res {
        Ok(resp) if resp.status().is_success() => resp.json().await.ok(),
        _ => None,
    };

    let messages: Vec<ModelMessage> = payload
        .messages
        .into_iter()
        .filter_map(decode_model_message)
        .collect();

    let (is_live, work_mode, permission_mode, recovery, cursor) = match state {
        Some(st) => {
            let live = matches!(st.agent_state.as_str(), "streaming" | "tool_executing");
            (
                live,
                st.mode,
                st.permission_mode,
                st.recovery,
                (st.agent_stream_generation, st.agent_stream_sequence),
            )
        }
        None => (
            false,
            payload.session.mode,
            payload.session.permission_mode,
            None,
            (0, 0),
        ),
    };

    Ok(TuiServerEvent::LoadedSession {
        loaded: LoadedSession {
            session_id: payload.session.id,
            title: payload.session.title,
            messages,
            recovery,
            token_count: payload.session.token_count,
        },
        working_dir: payload.session.working_dir,
        work_mode,
        permission_mode,
        is_live,
        draft,
        cursor,
    })
}

fn decode_model_message(msg: ServerMessageDto) -> Option<ModelMessage> {
    let role = match msg.role.trim().to_ascii_lowercase().as_str() {
        "user" => Role::User,
        "assistant" => Role::Assistant,
        "system" => Role::System,
        "tool" => Role::Tool,
        _ => Role::User,
    };
    let content = if let Some(text) = msg.content.as_str() {
        vec![Content::text(text.to_string())]
    } else {
        serde_json::from_value::<Vec<Content>>(msg.content).ok()?
    };
    Some(ModelMessage { role, content })
}

async fn stream_sse_request(
    http: &reqwest::Client,
    url: String,
    body: Value,
    session_id: &str,
    event_tx: &mpsc::UnboundedSender<TuiServerEvent>,
) {
    let resp = match http.post(&url).json(&body).send().await {
        Ok(r) => r,
        Err(err) => {
            let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                session_id: session_id.to_owned(),
                error: format!("Request failed: {err}"),
            });
            let _ = event_tx.send(TuiServerEvent::LocalStreamEnded {
                session_id: session_id.to_owned(),
            });
            return;
        }
    };

    if !resp.status().is_success() {
        let status = resp.status();
        let detail = resp.text().await.unwrap_or_default();
        let _ = event_tx.send(TuiServerEvent::LocalStreamError {
            session_id: session_id.to_owned(),
            error: format!("Server error ({status}): {detail}"),
        });
        let _ = event_tx.send(TuiServerEvent::LocalStreamEnded {
            session_id: session_id.to_owned(),
        });
        return;
    }

    let mut byte_stream = resp.bytes_stream();
    let mut line_buf = String::new();
    while let Some(chunk_res) = byte_stream.next().await {
        let chunk = match chunk_res {
            Ok(bytes) => bytes,
            Err(err) => {
                let _ = event_tx.send(TuiServerEvent::LocalStreamError {
                    session_id: session_id.to_owned(),
                    error: format!("Stream interrupted: {err}"),
                });
                break;
            }
        };
        line_buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(newline_idx) = line_buf.find('\n') {
            let line = line_buf[..newline_idx].trim_end_matches('\r').to_owned();
            line_buf.drain(..=newline_idx);
            let Some(raw_data) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = raw_data.trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            if let Ok(agentic) = serde_json::from_str::<AgenticEvent>(payload) {
                if let Some(loop_event) = agentic_event_to_loop_event(agentic) {
                    let _ = event_tx.send(TuiServerEvent::LocalStreamEvent {
                        session_id: session_id.to_owned(),
                        event: loop_event,
                    });
                }
            }
        }
    }

    let _ = event_tx.send(TuiServerEvent::LocalStreamEnded {
        session_id: session_id.to_owned(),
    });
}

fn spawn_sync_worker(
    base_url: String,
    client_id: String,
    working_dir: String,
    event_tx: mpsc::UnboundedSender<TuiServerEvent>,
) -> mpsc::UnboundedSender<SyncCommand> {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SyncCommand>();

    tokio::spawn(async move {
        let mut active_target: Option<ActiveTarget> = None;
        let mut pending_draft: Option<PendingDraft> = None;
        let mut local_seq: u64 = 0;
        let mut backoff = RECONNECT_MIN_DELAY;
        let ws_url = http_to_ws_sync_url(&base_url);

        loop {
            let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
                let sleep = tokio::time::sleep(backoff);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        biased;
                        maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                            None => return,
                            Some(cmd) => apply_offline_command(&mut active_target, &mut pending_draft, cmd),
                        },
                        _ = &mut sleep => break,
                    }
                }
                backoff = (backoff * 2).min(RECONNECT_MAX_DELAY);
                continue;
            };

            backoff = RECONNECT_MIN_DELAY;
            let (mut ws_sink, mut ws_read) = ws_stream.split();

            let hello = SyncClientMessage::Hello {
                client_id: client_id.clone(),
                surface: "tui".to_owned(),
                working_dir: Some(working_dir.clone()),
            };
            if !send_ws_msg(&mut ws_sink, &hello).await {
                continue;
            }

            if let Some(ref target) = active_target {
                let sub = target_to_subscribe_msg(target);
                if !send_ws_msg(&mut ws_sink, &sub).await {
                    continue;
                }
            }

            if let Some(draft) = pending_draft.take() {
                local_seq = local_seq.wrapping_add(1);
                let msg = SyncClientMessage::UpdateDraft {
                    draft_key: draft.draft_key,
                    session_id: draft.session_id,
                    text: draft.text,
                    cursor_offset: draft.cursor_offset,
                    base_revision: 0,
                    local_seq,
                };
                if !send_ws_msg(&mut ws_sink, &msg).await {
                    continue;
                }
            }

            let mut draft_deadline: Option<tokio::time::Instant> = None;

            loop {
                tokio::select! {
                    biased;
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else {
                            let _ = ws_sink.close().await;
                            return;
                        };
                        match cmd {
                            SyncCommand::SubscribeSession {
                                session_id,
                                after_generation,
                                after_sequence,
                                focus,
                            } => {
                                if let Some(draft) = pending_draft.take() {
                                    draft_deadline = None;
                                    local_seq = local_seq.wrapping_add(1);
                                    let _ = send_ws_msg(
                                        &mut ws_sink,
                                        &SyncClientMessage::UpdateDraft {
                                            draft_key: draft.draft_key,
                                            session_id: draft.session_id,
                                            text: draft.text,
                                            cursor_offset: draft.cursor_offset,
                                            base_revision: 0,
                                            local_seq,
                                        },
                                    )
                                    .await;
                                }
                                if let Some(prev) = active_target.take() {
                                    if let Some(unsub) = target_to_unsubscribe_msg(&prev, Some(&session_id)) {
                                        let _ = send_ws_msg(&mut ws_sink, &unsub).await;
                                    }
                                }
                                let next = ActiveTarget::Session {
                                    session_id,
                                    generation: after_generation,
                                    sequence: after_sequence,
                                    focus,
                                };
                                let sub = target_to_subscribe_msg(&next);
                                active_target = Some(next);
                                if !send_ws_msg(&mut ws_sink, &sub).await {
                                    break;
                                }
                            }
                            SyncCommand::SubscribeDraft { draft_key } => {
                                if let Some(draft) = pending_draft.take() {
                                    draft_deadline = None;
                                    local_seq = local_seq.wrapping_add(1);
                                    let _ = send_ws_msg(
                                        &mut ws_sink,
                                        &SyncClientMessage::UpdateDraft {
                                            draft_key: draft.draft_key,
                                            session_id: draft.session_id,
                                            text: draft.text,
                                            cursor_offset: draft.cursor_offset,
                                            base_revision: 0,
                                            local_seq,
                                        },
                                    )
                                    .await;
                                }
                                if let Some(prev) = active_target.take() {
                                    if let Some(unsub) = target_to_unsubscribe_msg(&prev, None) {
                                        let _ = send_ws_msg(&mut ws_sink, &unsub).await;
                                    }
                                }
                                let next = ActiveTarget::Draft { draft_key };
                                let sub = target_to_subscribe_msg(&next);
                                active_target = Some(next);
                                if !send_ws_msg(&mut ws_sink, &sub).await {
                                    break;
                                }
                            }
                            SyncCommand::UpdateDraft {
                                draft_key,
                                session_id,
                                text,
                                cursor_offset,
                            } => {
                                let flush_now = text.is_empty();
                                pending_draft = Some(PendingDraft {
                                    draft_key,
                                    session_id,
                                    text,
                                    cursor_offset,
                                });
                                if flush_now {
                                    if let Some(draft) = pending_draft.take() {
                                        draft_deadline = None;
                                        local_seq = local_seq.wrapping_add(1);
                                        if !send_ws_msg(
                                            &mut ws_sink,
                                            &SyncClientMessage::UpdateDraft {
                                                draft_key: draft.draft_key,
                                                session_id: draft.session_id,
                                                text: draft.text,
                                                cursor_offset: draft.cursor_offset,
                                                base_revision: 0,
                                                local_seq,
                                            },
                                        )
                                        .await
                                        {
                                            break;
                                        }
                                    }
                                } else if draft_deadline.is_none() {
                                    draft_deadline = Some(
                                        tokio::time::Instant::now()
                                            + Duration::from_millis(DRAFT_DEBOUNCE_MS),
                                    );
                                }
                            }
                            SyncCommand::NoteStreamCursor {
                                session_id,
                                generation,
                                sequence,
                            } => {
                                if let Some(ActiveTarget::Session {
                                    session_id: ref sid,
                                    generation: ref mut g,
                                    sequence: ref mut s,
                                    ..
                                }) = active_target
                                {
                                    if sid == &session_id {
                                        *g = generation;
                                        *s = sequence;
                                    }
                                }
                            }
                        }
                    }
                    _ = async {
                        match draft_deadline {
                            Some(deadline) => tokio::time::sleep_until(deadline).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        draft_deadline = None;
                        if let Some(draft) = pending_draft.take() {
                            local_seq = local_seq.wrapping_add(1);
                            if !send_ws_msg(
                                &mut ws_sink,
                                &SyncClientMessage::UpdateDraft {
                                    draft_key: draft.draft_key,
                                    session_id: draft.session_id,
                                    text: draft.text,
                                    cursor_offset: draft.cursor_offset,
                                    base_revision: 0,
                                    local_seq,
                                },
                            )
                            .await
                            {
                                break;
                            }
                        }
                    }
                    maybe_frame = ws_read.next() => {
                        match maybe_frame {
                            Some(Ok(Message::Text(text))) => {
                                if let Ok(server_msg) = serde_json::from_str::<SyncServerMessage>(&text) {
                                    if let SyncServerMessage::AgentEvent {
                                        ref session_id,
                                        generation,
                                        sequence,
                                        ..
                                    } = server_msg
                                    {
                                        if let Some(ActiveTarget::Session {
                                            session_id: ref sid,
                                            generation: ref mut g,
                                            sequence: ref mut s,
                                            ..
                                        }) = active_target
                                        {
                                            if sid == session_id {
                                                *g = generation;
                                                *s = sequence;
                                            }
                                        }
                                    }
                                    let _ = event_tx.send(TuiServerEvent::Sync(server_msg));
                                }
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                let _ = ws_sink.send(Message::Pong(payload)).await;
                            }
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    });

    cmd_tx
}

fn apply_offline_command(
    active_target: &mut Option<ActiveTarget>,
    pending_draft: &mut Option<PendingDraft>,
    cmd: SyncCommand,
) {
    match cmd {
        SyncCommand::SubscribeSession {
            session_id,
            after_generation,
            after_sequence,
            focus,
        } => {
            *active_target = Some(ActiveTarget::Session {
                session_id,
                generation: after_generation,
                sequence: after_sequence,
                focus,
            });
        }
        SyncCommand::SubscribeDraft { draft_key } => {
            *active_target = Some(ActiveTarget::Draft { draft_key });
        }
        SyncCommand::UpdateDraft {
            draft_key,
            session_id,
            text,
            cursor_offset,
        } => {
            *pending_draft = Some(PendingDraft {
                draft_key,
                session_id,
                text,
                cursor_offset,
            });
        }
        SyncCommand::NoteStreamCursor {
            session_id,
            generation,
            sequence,
        } => {
            if let Some(ActiveTarget::Session {
                session_id: ref sid,
                generation: ref mut g,
                sequence: ref mut s,
                ..
            }) = active_target
            {
                if sid == &session_id {
                    *g = generation;
                    *s = sequence;
                }
            }
        }
    }
}

fn target_to_subscribe_msg(target: &ActiveTarget) -> SyncClientMessage {
    match target {
        ActiveTarget::Session {
            session_id,
            generation,
            sequence,
            focus,
        } => SyncClientMessage::SubscribeSession {
            session_id: session_id.clone(),
            after_generation: *generation,
            after_sequence: *sequence,
            focus: *focus,
        },
        ActiveTarget::Draft { draft_key } => SyncClientMessage::SubscribeDraft {
            draft_key: draft_key.clone(),
        },
    }
}

fn target_to_unsubscribe_msg(
    prev: &ActiveTarget,
    next_session_id: Option<&str>,
) -> Option<SyncClientMessage> {
    match prev {
        ActiveTarget::Session { session_id, .. }
            if next_session_id != Some(session_id.as_str()) =>
        {
            Some(SyncClientMessage::UnsubscribeSession {
                session_id: session_id.clone(),
            })
        }
        ActiveTarget::Draft { draft_key } => Some(SyncClientMessage::UnsubscribeDraft {
            draft_key: draft_key.clone(),
        }),
        _ => None,
    }
}

async fn send_ws_msg<S>(ws_sink: &mut S, msg: &SyncClientMessage) -> bool
where
    S: futures::Sink<Message> + Unpin,
{
    let Ok(payload) = serde_json::to_string(msg) else {
        return true;
    };
    ws_sink.send(Message::Text(payload)).await.is_ok()
}

/// Convert an HTTP(S) base URL to the corresponding `/ws/sync` WebSocket URL.
pub fn http_to_ws_sync_url(http_url: &str) -> String {
    let trimmed = http_url.trim().trim_end_matches('/');
    let ws_base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        trimmed.to_owned()
    };
    let mut url = format!("{ws_base}/ws/sync");
    if let Ok(token) = mitsuro_core::identity::env_var("MITSURO_REMOTE_ACCESS_TOKEN")
        .or_else(|_| mitsuro_core::identity::env_var("MITSURO_API_TOKEN"))
    {
        let trimmed_tok = token.trim();
        if !trimmed_tok.is_empty() {
            url.push_str("?token=");
            url.push_str(trimmed_tok);
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_to_ws_sync_url_handles_http_and_https() {
        assert_eq!(
            http_to_ws_sync_url("http://127.0.0.1:4193/"),
            "ws://127.0.0.1:4193/ws/sync"
        );
        assert_eq!(
            http_to_ws_sync_url("https://honey.example.com"),
            "wss://honey.example.com/ws/sync"
        );
    }

    #[test]
    fn converts_agentic_event_json_to_loop_event() {
        let delta = agentic_event_json_to_loop_event(&json!({
            "type": "text_delta",
            "delta": "hello"
        }));
        assert!(matches!(delta, Some(LoopEvent::TextDelta { delta }) if delta == "hello"));

        let finish = agentic_event_json_to_loop_event(&json!({
            "type": "finish",
            "session_id": "sess-1",
            "stop_reason": "awaiting_input"
        }));
        assert!(matches!(
            finish,
            Some(LoopEvent::Finished { session_id, stop_reason })
            if session_id == "sess-1" && matches!(stop_reason, LoopStopReason::AwaitingInput)
        ));
    }

    #[test]
    fn friendly_surface_labels_format_cleanly() {
        assert_eq!(friendly_surface_label("ios"), "iPhone");
        assert_eq!(friendly_surface_label("desktop"), "Desktop");
        assert_eq!(friendly_surface_label("web"), "Web");
        assert_eq!(friendly_surface_label("tui"), "TUI");
    }

    #[test]
    fn extracts_user_message_text_from_blocks_and_strings() {
        assert_eq!(extract_user_message_text(&json!("hi")), "hi");
        assert_eq!(
            extract_user_message_text(&json!([
                {"type": "text", "text": "line 1"},
                {"type": "text", "text": "line 2"}
            ])),
            "line 1\nline 2"
        );
    }
}
