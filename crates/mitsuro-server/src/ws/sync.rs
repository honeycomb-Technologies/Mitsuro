//! Multiplexed real-time WebSocket sync handler (`GET /ws/sync`).
//!
//! One persistent connection per interface (TUI, Rune Desktop, Mobile, Web)
//! carries:
//! - Workspace continuity & session list updates
//! - Per-session live stream replay + real-time `AgenticEvent` deltas
//! - Live composer draft synchronization (real-time typing across surfaces)
//! - Presence & typing indicators

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::{
    extract::{
        ws::{Message, WebSocket},
        State, WebSocketUpgrade,
    },
    response::IntoResponse,
};
use futures::{SinkExt, StreamExt};
use mitsuro_core::storage::{
    QueuedInputStore, SessionDraftStore, SessionManager, ThreadTaskStatus, ThreadTaskStore,
};
use mitsuro_protocol::{
    QueuedInputDto, QueuedInputStatusDto, SyncClientMessage, SyncServerMessage, ThreadTaskDto,
    ThreadTaskStatusDto, PROTOCOL_VERSION,
};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::agent_streams::AgentStreamEnvelope;
use crate::auth::CurrentUser;
use crate::routes::session_access::{load_agent_state_or_idle, load_owned_session};
use crate::routes::sessions::live_partial_assistant_for_state;
use crate::sync_hub::{resolve_workspace_continuity, TargetedSyncEnvelope};
use crate::AppState;

const OUTBOUND_QUEUE_CAPACITY: usize = 512;
const WS_PING_INTERVAL: Duration = Duration::from_secs(25);

pub(crate) async fn handler(
    identity: Option<axum::Extension<crate::device_access::DeviceIdentity>>,
    ws: WebSocketUpgrade,
    user: Option<CurrentUser>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let guard = crate::device_access::DeviceConnectionGuard::new(&state, identity.map(|i| i.0));
    ws.on_upgrade(move |socket| guard.run(handle_socket(socket, state, user)))
}

async fn handle_socket(socket: WebSocket, state: AppState, user: Option<CurrentUser>) {
    let owner_user_id = user.as_ref().and_then(|u| u.0.user_id.clone());
    let (mut ws_sink, mut ws_stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<SyncServerMessage>(OUTBOUND_QUEUE_CAPACITY);

    let writer_task = tokio::spawn(async move {
        let mut ping_tick = tokio::time::interval(WS_PING_INTERVAL);
        ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ping_tick.tick().await;
        loop {
            tokio::select! {
                biased;
                maybe_msg = out_rx.recv() => {
                    let Some(msg) = maybe_msg else { break };
                    let Ok(text) = serde_json::to_string(&msg) else { continue };
                    if ws_sink.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                _ = ping_tick.tick() => {
                    if ws_sink.send(Message::Ping(Vec::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut client_id = format!("sync-{}", Uuid::new_v4());
    let mut surface = "client".to_string();
    let mut workspace_rx = state.sync_hub.subscribe_workspace();
    let mut target_forwarders: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut viewed_sessions: HashSet<String> = HashSet::new();

    // Forward workspace-scoped broadcasts to this client.
    let ws_out_tx = out_tx.clone();
    let ws_owner = owner_user_id.clone();
    let ws_client_id_shared = std::sync::Arc::new(tokio::sync::RwLock::new(client_id.clone()));
    let ws_cid_reader = std::sync::Arc::clone(&ws_client_id_shared);
    let workspace_task = tokio::spawn(async move {
        loop {
            match workspace_rx.recv().await {
                Ok(env) => {
                    if env.owner_user_id != ws_owner {
                        continue;
                    }
                    let cur_cid = ws_cid_reader.read().await.clone();
                    if env.origin_client_id.as_deref() == Some(cur_cid.as_str()) {
                        continue;
                    }
                    if ws_out_tx.try_send(env.message).is_err() {
                        // Drop non-critical workspace churn rather than stalling the socket.
                        tracing::debug!("Sync WS outbound queue full; dropping workspace frame");
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    while let Some(Ok(frame)) = ws_stream.next().await {
        match frame {
            Message::Text(raw) => {
                let parsed = match serde_json::from_str::<SyncClientMessage>(&raw) {
                    Ok(msg) => msg,
                    Err(err) => {
                        let _ = out_tx
                            .send(SyncServerMessage::Error {
                                message: format!("Invalid sync frame: {err}"),
                            })
                            .await;
                        continue;
                    }
                };

                match parsed {
                    SyncClientMessage::Hello {
                        client_id: cid,
                        surface: surf,
                        working_dir,
                    } => {
                        let clean_cid = cid.trim();
                        if !clean_cid.is_empty() && clean_cid.len() <= 128 {
                            client_id = clean_cid.to_string();
                            *ws_client_id_shared.write().await = client_id.clone();
                        }
                        let clean_surf = surf.trim();
                        if !clean_surf.is_empty() && clean_surf.len() <= 64 {
                            surface = clean_surf.to_string();
                        }
                        let continuity = resolve_workspace_continuity(
                            &state,
                            owner_user_id.as_deref(),
                            working_dir.as_deref(),
                        )
                        .await
                        .unwrap_or_default();
                        let _ = out_tx
                            .send(SyncServerMessage::Welcome {
                                protocol_version: PROTOCOL_VERSION,
                                client_id: client_id.clone(),
                                continuity,
                            })
                            .await;
                    }

                    SyncClientMessage::SubscribeSession {
                        session_id,
                        after_generation,
                        after_sequence,
                        focus,
                    } => {
                        if let Err(err) = handle_subscribe_session(
                            &state,
                            user.as_ref(),
                            owner_user_id.as_deref(),
                            &client_id,
                            &surface,
                            &session_id,
                            after_generation,
                            after_sequence,
                            focus,
                            &out_tx,
                            &mut target_forwarders,
                            &mut viewed_sessions,
                            &ws_client_id_shared,
                        )
                        .await
                        {
                            let _ = out_tx.send(SyncServerMessage::Error { message: err }).await;
                        }
                    }

                    SyncClientMessage::UnsubscribeSession { session_id } => {
                        if let Some(handle) = target_forwarders.remove(&session_id) {
                            handle.abort();
                        }
                        if viewed_sessions.remove(&session_id) {
                            state
                                .sync_hub
                                .remove_viewer(&session_id, owner_user_id.clone(), &client_id)
                                .await;
                        }
                    }

                    SyncClientMessage::SubscribeDraft { draft_key } => {
                        if draft_key.trim().is_empty() {
                            continue;
                        }
                        let rx = state.sync_hub.subscribe_target(&draft_key).await;
                        spawn_target_forwarder(
                            &draft_key,
                            rx,
                            owner_user_id.clone(),
                            std::sync::Arc::clone(&ws_client_id_shared),
                            out_tx.clone(),
                            &mut target_forwarders,
                        );
                        let draft = state
                            .sync_hub
                            .get_draft(&state.db_pool, &draft_key, owner_user_id.as_deref())
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| mitsuro_protocol::SessionDraftDto {
                                draft_key: draft_key.clone(),
                                ..Default::default()
                            });
                        let _ = out_tx.send(SyncServerMessage::DraftSynced { draft }).await;
                    }

                    SyncClientMessage::UnsubscribeDraft { draft_key } => {
                        if !viewed_sessions.contains(&draft_key) {
                            if let Some(handle) = target_forwarders.remove(&draft_key) {
                                handle.abort();
                            }
                        }
                    }

                    SyncClientMessage::UpdateDraft {
                        draft_key,
                        session_id,
                        text,
                        cursor_offset,
                        base_revision: _,
                        local_seq,
                    } => {
                        // Verify ownership if targeting an existing session.
                        if let Some(ref sid) = session_id {
                            let ok = state.db_pool.get().ok().is_some_and(|db| {
                                let mgr = SessionManager::new(db.into_inner());
                                load_owned_session(&mgr, sid, user.as_ref()).is_ok()
                            });
                            if !ok {
                                let _ = out_tx
                                    .send(SyncServerMessage::Error {
                                        message: format!("Session {sid} not found"),
                                    })
                                    .await;
                                continue;
                            }
                        }

                        match state
                            .sync_hub
                            .update_draft(
                                &state.db_pool,
                                &draft_key,
                                session_id.as_deref(),
                                owner_user_id.as_deref(),
                                text,
                                cursor_offset,
                                Some(&client_id),
                                Some(&surface),
                                false,
                            )
                            .await
                        {
                            Ok(dto) => {
                                let _ = out_tx
                                    .send(SyncServerMessage::DraftAck {
                                        draft_key: dto.draft_key,
                                        revision: dto.revision,
                                        local_seq,
                                    })
                                    .await;
                            }
                            Err(err) => {
                                let _ = out_tx
                                    .send(SyncServerMessage::Error {
                                        message: format!("Draft update failed: {err:?}"),
                                    })
                                    .await;
                            }
                        }
                    }

                    SyncClientMessage::SetActiveSession {
                        session_id,
                        working_dir,
                    } => {
                        if let Ok(db) = state.db_pool.get() {
                            let mgr = SessionManager::new(db.into_inner());
                            if let Ok(session) =
                                load_owned_session(&mgr, &session_id, user.as_ref())
                            {
                                let effective_dir =
                                    working_dir.or(session.working_dir).or(session.project_dir);
                                let _ = SessionDraftStore::new(mgr.db()).record_active_session(
                                    owner_user_id.as_deref(),
                                    &session_id,
                                    effective_dir.as_deref(),
                                    Some(&surface),
                                );
                                state.sync_hub.emit_active_context_changed(
                                    owner_user_id.clone(),
                                    Some(client_id.clone()),
                                    session_id,
                                    effective_dir,
                                    Some(surface.clone()),
                                );
                            }
                        }
                    }

                    SyncClientMessage::Ping => {
                        let _ = out_tx.send(SyncServerMessage::Pong).await;
                    }
                }
            }
            Message::Ping(_) => {}
            Message::Close(_) => break,
            _ => {}
        }
    }

    // Cleanup on disconnect.
    workspace_task.abort();
    for (_, handle) in target_forwarders {
        handle.abort();
    }
    for sid in viewed_sessions {
        state
            .sync_hub
            .remove_viewer(&sid, owner_user_id.clone(), &client_id)
            .await;
    }
    state.sync_hub.flush_dirty_drafts(&state.db_pool).await;
    drop(out_tx);
    let _ = writer_task.await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_subscribe_session(
    state: &AppState,
    user: Option<&CurrentUser>,
    owner_user_id: Option<&str>,
    client_id: &str,
    surface: &str,
    session_id: &str,
    after_generation: u64,
    after_sequence: u64,
    focus: bool,
    out_tx: &mpsc::Sender<SyncServerMessage>,
    target_forwarders: &mut HashMap<String, tokio::task::JoinHandle<()>>,
    viewed_sessions: &mut HashSet<String>,
    client_id_shared: &std::sync::Arc<tokio::sync::RwLock<String>>,
) -> Result<(), String> {
    // Verify ownership first without holding a SQLite handle across `.await`.
    {
        let db = state.db_pool.get().map_err(|e| e.to_string())?;
        let mgr = SessionManager::new(db.into_inner());
        load_owned_session(&mgr, session_id, user)
            .map_err(|_| format!("Session {session_id} not found"))?;
    }

    // Subscribe to SyncHub BEFORE taking the snapshot so no event falls in the gap.
    let target_rx = state.sync_hub.subscribe_target(session_id).await;
    let replay: Vec<AgentStreamEnvelope> = {
        let mut streams = state.agent_streams.write().await;
        let sub = streams.subscribe(session_id, after_generation, after_sequence);
        sub.replay
    };
    let (agent_stream_generation, agent_stream_sequence) =
        state.agent_streams.read().await.cursor(session_id);
    let has_active_input = state.session_inputs.read().await.contains_key(session_id);

    // Load the durable session snapshot synchronously so no `!Sync` handle crosses `.await`.
    let (
        session,
        agent_state_str,
        live_partial_assistant,
        pending_interactions,
        recovery_json,
        queued_inputs,
        tasks,
        focus_dir,
    ) = {
        let db = state.db_pool.get().map_err(|e| e.to_string())?;
        let mgr = SessionManager::new(db.into_inner());
        let session = load_owned_session(&mgr, session_id, user)
            .map_err(|_| format!("Session {session_id} not found"))?;
        let mut agent_state = load_agent_state_or_idle(&mgr, session_id)
            .map_err(|e| format!("Failed to load agent state: {e:?}"))?;
        if agent_state.state == "idle" && has_active_input {
            agent_state.state = "streaming".to_string();
        }
        let recovery = mgr
            .load_recovery_state(session_id)
            .map_err(|e| e.to_string())?;
        let pending_interactions = recovery
            .as_ref()
            .map(|r| {
                r.pending_interactions
                    .iter()
                    .filter_map(|p| serde_json::to_value(p).ok())
                    .collect()
            })
            .unwrap_or_default();
        let live_partial_assistant =
            live_partial_assistant_for_state(&agent_state.state, recovery.as_ref())
                .and_then(|p| serde_json::to_value(p).ok());
        let recovery_json = recovery.and_then(|r| serde_json::to_value(r).ok());

        let queued_inputs: Vec<QueuedInputDto> = QueuedInputStore::new(mgr.db())
            .list_active(session_id)
            .unwrap_or_default()
            .into_iter()
            .map(|item| {
                let content = if item.id.starts_with("scoped-v1:") {
                    item.content.get("content").cloned().unwrap_or_default()
                } else {
                    item.content
                };
                QueuedInputDto {
                    id: item.id,
                    session_id: item.session_id,
                    client_turn_id: item.client_turn_id,
                    content,
                    status: match item.status {
                        mitsuro_core::storage::QueuedInputStatus::Queued => {
                            QueuedInputStatusDto::Queued
                        }
                        mitsuro_core::storage::QueuedInputStatus::Processing => {
                            QueuedInputStatusDto::Processing
                        }
                        mitsuro_core::storage::QueuedInputStatus::Completed => {
                            QueuedInputStatusDto::Completed
                        }
                        mitsuro_core::storage::QueuedInputStatus::Cancelled => {
                            QueuedInputStatusDto::Cancelled
                        }
                    },
                    created_at: item.created_at,
                    updated_at: item.updated_at,
                }
            })
            .collect();

        let tasks: Vec<ThreadTaskDto> = ThreadTaskStore::new(mgr.db())
            .list(session_id)
            .unwrap_or_default()
            .into_iter()
            .map(|t| ThreadTaskDto {
                id: t.id,
                session_id: t.session_id,
                position: t.position,
                title: t.title,
                status: match t.status {
                    ThreadTaskStatus::Pending => ThreadTaskStatusDto::Pending,
                    ThreadTaskStatus::InProgress => ThreadTaskStatusDto::InProgress,
                    ThreadTaskStatus::Completed => ThreadTaskStatusDto::Completed,
                    ThreadTaskStatus::Skipped => ThreadTaskStatusDto::Skipped,
                },
                notes: t.notes,
                created_at: t.created_at,
                updated_at: t.updated_at,
            })
            .collect();

        let focus_dir = if focus {
            let effective_dir = session.working_dir.clone().or(session.project_dir.clone());
            let _ = SessionDraftStore::new(mgr.db()).record_active_session(
                owner_user_id,
                session_id,
                effective_dir.as_deref(),
                Some(surface),
            );
            Some(effective_dir)
        } else {
            None
        };

        (
            session,
            agent_state.state,
            live_partial_assistant,
            pending_interactions,
            recovery_json,
            queued_inputs,
            tasks,
            focus_dir,
        )
    };

    if let Some(effective_dir) = focus_dir {
        state.sync_hub.emit_active_context_changed(
            owner_user_id.map(ToOwned::to_owned),
            Some(client_id.to_owned()),
            session_id.to_owned(),
            effective_dir,
            Some(surface.to_owned()),
        );
    }

    let draft = state
        .sync_hub
        .get_draft(&state.db_pool, session_id, owner_user_id)
        .await
        .ok()
        .flatten();
    let presence = state
        .sync_hub
        .add_viewer(
            session_id,
            owner_user_id.map(ToOwned::to_owned),
            client_id.to_owned(),
            surface.to_owned(),
        )
        .await;
    viewed_sessions.insert(session_id.to_owned());

    let _ = out_tx
        .send(SyncServerMessage::SessionSynced {
            session_id: session_id.to_owned(),
            agent_state: agent_state_str,
            mode: session.work_mode.to_string(),
            permission_mode: session.permission_mode.as_str().to_string(),
            model: session.model,
            live_partial_assistant,
            pending_interactions,
            recovery: recovery_json,
            draft,
            queued_inputs,
            tasks,
            presence,
            agent_stream_generation,
            agent_stream_sequence,
        })
        .await;

    // Replay any missed stream envelopes strictly in order before attaching live forwarding.
    for env in replay {
        if let Ok(event_json) = serde_json::to_value(env.event) {
            let _ = out_tx
                .send(SyncServerMessage::AgentEvent {
                    session_id: session_id.to_owned(),
                    generation: env.generation,
                    sequence: env.sequence,
                    event: event_json,
                })
                .await;
        }
    }

    spawn_target_forwarder(
        session_id,
        target_rx,
        owner_user_id.map(ToOwned::to_owned),
        std::sync::Arc::clone(client_id_shared),
        out_tx.clone(),
        target_forwarders,
    );

    Ok(())
}

fn spawn_target_forwarder(
    target_key: &str,
    mut rx: broadcast::Receiver<TargetedSyncEnvelope>,
    owner_user_id: Option<String>,
    client_id_shared: std::sync::Arc<tokio::sync::RwLock<String>>,
    out_tx: mpsc::Sender<SyncServerMessage>,
    target_forwarders: &mut HashMap<String, tokio::task::JoinHandle<()>>,
) {
    if let Some(old) = target_forwarders.remove(target_key) {
        old.abort();
    }
    let handle = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(env) => {
                    if env.owner_user_id != owner_user_id {
                        continue;
                    }
                    let cur_cid = client_id_shared.read().await.clone();
                    if env.origin_client_id.as_deref() == Some(cur_cid.as_str()) {
                        continue;
                    }
                    if out_tx.send(env.message).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    let _ = out_tx
                        .send(SyncServerMessage::Error {
                            message: format!(
                                "Sync stream lagged by {skipped} events; resubscribe to resync"
                            ),
                        })
                        .await;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    target_forwarders.insert(target_key.to_owned(), handle);
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use axum::routing::get;
    use axum::Router;
    use futures::{SinkExt, StreamExt};
    use mitsuro_core::agent::{AgentCancellation, UserHookManager};
    use mitsuro_core::ai::models::create_model_registry;
    use mitsuro_core::mcp::McpManager;
    use mitsuro_core::process::ProcessRegistry;
    use mitsuro_core::skills::SkillsManager;
    use mitsuro_core::storage::credentials::CredentialStore;
    use mitsuro_core::storage::{Database, SessionManager, SessionType, WorkspaceMode};
    use mitsuro_core::tools::registry::ToolRegistry;
    use mitsuro_protocol::{SyncClientMessage, SyncServerMessage};
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio::sync::{Mutex, RwLock};
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    use super::handler;
    use crate::AppState;

    fn test_sync_state() -> (AppState, PathBuf, String) {
        let temp_dir =
            std::env::temp_dir().join(format!("mitsuro-ws-sync-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir");
        let db_path = temp_dir.join("mitsuro.db");
        let db = Database::new(&db_path).expect("db init");
        let working_dir = temp_dir.join("workspace");
        std::fs::create_dir_all(&working_dir).expect("workspace dir");
        let wd_str = working_dir.to_string_lossy().to_string();

        let mgr = SessionManager::new(db);
        let session_id = mgr
            .create_session_for_user_with_config_and_permission(
                "Live Sync Session",
                Some("claude-sonnet-4"),
                Some(&wd_str),
                Some(&wd_str),
                WorkspaceMode::Selected,
                None,
                None,
                SessionType::Code,
                Default::default(),
            )
            .expect("create session");

        let state = AppState {
            server_port: 0,
            db_pool: mitsuro_core::storage::DatabasePool::new(&db_path).expect("db pool"),
            db_path: Arc::new(db_path),
            working_dir: Arc::new(working_dir.clone()),
            ai_client: None,
            tool_registry: Arc::new(ToolRegistry::new()),
            process_registry: Arc::new(ProcessRegistry::new()),
            model_registry: create_model_registry(),
            credential_store: Arc::new(RwLock::new(CredentialStore::default())),
            mcp_manager: Arc::new(McpManager::new(working_dir.clone())),
            hook_manager: Arc::new(RwLock::new(UserHookManager::new())),
            skills_manager: Arc::new(RwLock::new(SkillsManager::with_defaults(&working_dir))),
            cancellation: AgentCancellation::new(),
            session_locks: Arc::new(RwLock::new(HashMap::new())),
            session_inputs: Arc::new(RwLock::new(HashMap::new())),
            session_presence: Arc::new(RwLock::new(HashMap::new())),
            session_control_leases: Arc::new(RwLock::new(
                crate::control_leases::SessionControlLeaseRegistry::default(),
            )),
            agent_streams: Arc::new(RwLock::new(crate::agent_streams::AgentStreamHub::default())),
            sync_hub: Arc::new(crate::sync_hub::SyncHub::default()),
            remote_access: Arc::new(RwLock::new(crate::remote_access::RemoteAccessConfig {
                enabled: false,
                token: String::new(),
            })),
            device_access: Default::default(),
            active_agent_streams: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            peak_rss_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            peak_virtual_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            push_service: None,
            oauth_flows: Arc::new(Mutex::new(HashMap::new())),
            scheduler: crate::scheduler::SchedulerService::new(),
            terminal_manager: Arc::new(crate::routes::terminals::TerminalManager::production()),
            browser_runtime: Arc::new(crate::routes::browser::AtlasRuntime::default()),
            file_preview_grants: Arc::new(crate::routes::files::FilePreviewGrantStore::default()),
        };

        (state, temp_dir, session_id)
    }

    async fn send_client<S>(sink: &mut S, msg: &SyncClientMessage)
    where
        S: futures::Sink<WsMessage> + Unpin,
        S::Error: std::fmt::Debug,
    {
        sink.send(WsMessage::Text(
            serde_json::to_string(msg).expect("serialize").into(),
        ))
        .await
        .expect("send ws message");
    }

    async fn recv_until<S, F>(stream: &mut S, mut pred: F) -> SyncServerMessage
    where
        S: futures::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin,
        F: FnMut(&SyncServerMessage) -> bool,
    {
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(frame)) = stream.next().await {
                if let WsMessage::Text(txt) = frame {
                    if let Ok(parsed) = serde_json::from_str::<SyncServerMessage>(&txt) {
                        if pred(&parsed) {
                            return parsed;
                        }
                    }
                }
            }
            panic!("websocket closed before expected sync message arrived");
        })
        .await
        .expect("timed out waiting for expected sync message")
    }

    #[tokio::test]
    async fn live_drafts_presence_and_agent_events_sync_across_ios_and_tui_websockets() {
        let (state, temp_dir, session_id) = test_sync_state();
        let app = Router::new()
            .route("/ws/sync", get(handler))
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let server_task = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve ws");
        });

        let ws_url = format!("ws://{addr}/ws/sync");
        let (ios_ws, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .expect("connect ios");
        let (tui_ws, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .expect("connect tui");

        let (mut ios_tx, mut ios_rx) = ios_ws.split();
        let (mut tui_tx, mut tui_rx) = tui_ws.split();

        // Both clients say Hello and subscribe to the same conversation.
        send_client(
            &mut ios_tx,
            &SyncClientMessage::Hello {
                client_id: "ios-phone-1".into(),
                surface: "ios".into(),
                working_dir: None,
            },
        )
        .await;
        send_client(
            &mut tui_tx,
            &SyncClientMessage::Hello {
                client_id: "tui-laptop-1".into(),
                surface: "tui".into(),
                working_dir: Some(state.working_dir.to_string_lossy().to_string()),
            },
        )
        .await;

        let tui_welcome = recv_until(&mut tui_rx, |m| {
            matches!(m, SyncServerMessage::Welcome { .. })
        })
        .await;
        if let SyncServerMessage::Welcome { continuity, .. } = tui_welcome {
            assert_eq!(
                continuity.directory_session_id.as_deref(),
                Some(session_id.as_str())
            );
        }

        let _ = recv_until(&mut ios_rx, |m| {
            matches!(m, SyncServerMessage::Welcome { .. })
        })
        .await;

        send_client(
            &mut tui_tx,
            &SyncClientMessage::SubscribeSession {
                session_id: session_id.clone(),
                after_generation: 0,
                after_sequence: 0,
                focus: true,
            },
        )
        .await;
        send_client(
            &mut ios_tx,
            &SyncClientMessage::SubscribeSession {
                session_id: session_id.clone(),
                after_generation: 0,
                after_sequence: 0,
                focus: true,
            },
        )
        .await;

        let _ = recv_until(&mut tui_rx, |m| {
            matches!(m, SyncServerMessage::SessionSynced { .. })
        })
        .await;
        let _ = recv_until(&mut ios_rx, |m| {
            matches!(m, SyncServerMessage::SessionSynced { .. })
        })
        .await;

        // 1. iPhone types live -> TUI sees DraftUpdated in real time while iPhone receives DraftAck.
        send_client(
            &mut ios_tx,
            &SyncClientMessage::UpdateDraft {
                draft_key: session_id.clone(),
                session_id: Some(session_id.clone()),
                text: "Fix the auth middleware".into(),
                cursor_offset: Some(23),
                base_revision: 0,
                local_seq: 1,
            },
        )
        .await;

        let ack = recv_until(&mut ios_rx, |m| {
            matches!(m, SyncServerMessage::DraftAck { .. })
        })
        .await;
        assert!(matches!(
            ack,
            SyncServerMessage::DraftAck {
                revision: 1,
                local_seq: 1,
                ..
            }
        ));

        let tui_draft = recv_until(&mut tui_rx, |m| {
            matches!(
                m,
                SyncServerMessage::DraftUpdated { draft } if draft.text == "Fix the auth middleware"
            )
        })
        .await;
        if let SyncServerMessage::DraftUpdated { draft } = tui_draft {
            assert_eq!(draft.updated_by_surface.as_deref(), Some("ios"));
            assert_eq!(draft.cursor_offset, Some(23));
        }

        // 2. User sends from iPhone -> draft clears and UserMessageAdded + AgentEvent reach TUI live.
        state
            .sync_hub
            .clear_draft(
                &state.db_pool,
                &session_id,
                Some(&session_id),
                None,
                Some("ios-phone-1"),
                Some("ios"),
            )
            .await;
        state
            .sync_hub
            .emit_user_message_added(
                &session_id,
                None,
                Some("ios-phone-1".into()),
                Some("ios".into()),
                json!([{ "type": "text", "text": "Fix the auth middleware" }]),
            )
            .await;
        state
            .sync_hub
            .emit_agent_event(
                &session_id,
                None,
                1,
                1,
                json!({ "type": "text_delta", "delta": "Checking middleware..." }),
            )
            .await;

        let _cleared = recv_until(
            &mut tui_rx,
            |m| matches!(m, SyncServerMessage::DraftUpdated { draft } if draft.text.is_empty()),
        )
        .await;
        let _user_msg = recv_until(&mut tui_rx, |m| {
            matches!(m, SyncServerMessage::UserMessageAdded { .. })
        })
        .await;
        let agent_ev = recv_until(&mut tui_rx, |m| {
            matches!(
                m,
                SyncServerMessage::AgentEvent {
                    generation: 1,
                    sequence: 1,
                    ..
                }
            )
        })
        .await;
        assert!(matches!(
            agent_ev,
            SyncServerMessage::AgentEvent {
                generation: 1,
                sequence: 1,
                ..
            }
        ));

        server_task.abort();
        let _ = std::fs::remove_dir_all(temp_dir);
    }
}
