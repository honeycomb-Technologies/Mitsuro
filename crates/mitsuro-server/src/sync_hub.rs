//! Real-time cross-surface synchronization hub (`SyncHub`).
//!
//! Coordinates:
//! - Live composer drafts across all surfaces viewing the same conversation (or
//!   pre-creation scratchpad key), with zero-latency in-memory fan-out and
//!   debounced durable persistence to SQLite `session_drafts`.
//! - Multiplexed session events (`UserMessageAdded`, `AgentEvent`,
//!   `ApprovalResolved`, `InteractionResolved`, `SessionStateChanged`,
//!   `QueueUpdated`, `TasksUpdated`, `PresenceUpdated`).
//! - Workspace-level session list & continuity updates (`SessionCreated`,
//!   `SessionUpdated`, `SessionDeleted`, `ActiveContextChanged`).
//! - Live WebSocket viewer & typing presence per session.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use mitsuro_core::storage::{
    normalize_continuity_dir, DatabasePool, SessionDraft, SessionDraftStore, SessionInfo,
    MAX_DRAFT_BYTES,
};
use mitsuro_protocol::{
    QueuedInputDto, SessionDraftDto, SyncPresenceClientDto, SyncServerMessage,
    SyncSessionSummaryDto, ThreadTaskDto, WorkspaceContinuityResponse,
};
use serde_json::Value;
use tokio::sync::{broadcast, RwLock};

use crate::error::AppError;

const WORKSPACE_CHANNEL_CAPACITY: usize = 512;
const TARGET_CHANNEL_CAPACITY: usize = 512;
const MAX_TARGET_CHANNELS: usize = 4_096;
const MAX_CACHED_DRAFTS: usize = 2_048;
const DRAFT_FLUSH_INTERVAL: Duration = Duration::from_millis(1_200);
const TYPING_INDICATOR_TTL: Duration = Duration::from_secs(3);

/// Request headers optional clients may send to identify the originating surface
/// on HTTP mutations so `/ws/sync` subscribers can attribute or deduplicate them.
pub const CLIENT_ID_HEADER: &str = "x-mitsuro-client-id";
pub const CLIENT_SURFACE_HEADER: &str = "x-mitsuro-surface";

#[derive(Clone, Debug)]
pub struct WorkspaceSyncEnvelope {
    pub owner_user_id: Option<String>,
    pub origin_client_id: Option<String>,
    pub message: SyncServerMessage,
}

#[derive(Clone, Debug)]
pub struct TargetedSyncEnvelope {
    pub owner_user_id: Option<String>,
    pub origin_client_id: Option<String>,
    pub message: SyncServerMessage,
}

struct TargetChannel {
    sender: broadcast::Sender<TargetedSyncEnvelope>,
    last_activity: Instant,
}

impl TargetChannel {
    fn new() -> Self {
        let (sender, _) = broadcast::channel(TARGET_CHANNEL_CAPACITY);
        Self {
            sender,
            last_activity: Instant::now(),
        }
    }
}

#[derive(Clone, Debug)]
struct LiveDraftEntry {
    draft: SessionDraft,
    dirty: bool,
    last_activity: Instant,
}

#[derive(Clone, Debug)]
struct LiveViewer {
    client_id: String,
    surface: String,
    last_seen_at: DateTime<Utc>,
    last_typed_at: Option<Instant>,
}

pub struct SyncHub {
    workspace_tx: broadcast::Sender<WorkspaceSyncEnvelope>,
    targets: RwLock<HashMap<String, TargetChannel>>,
    drafts: RwLock<HashMap<String, LiveDraftEntry>>,
    viewers: RwLock<HashMap<String, HashMap<String, LiveViewer>>>,
}

impl Default for SyncHub {
    fn default() -> Self {
        let (workspace_tx, _) = broadcast::channel(WORKSPACE_CHANNEL_CAPACITY);
        Self {
            workspace_tx,
            targets: RwLock::new(HashMap::new()),
            drafts: RwLock::new(HashMap::new()),
            viewers: RwLock::new(HashMap::new()),
        }
    }
}

/// Background worker handle that periodically persists dirty live drafts to SQLite.
pub(crate) struct DraftFlushWorker(tokio::task::JoinHandle<()>);

impl Drop for DraftFlushWorker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl SyncHub {
    /// Start the periodic background flusher that writes debounced live drafts to SQLite.
    pub(crate) fn start_flush_worker(self: &Arc<Self>, db_pool: DatabasePool) -> DraftFlushWorker {
        let hub = Arc::clone(self);
        DraftFlushWorker(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(DRAFT_FLUSH_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                hub.flush_dirty_drafts(&db_pool).await;
            }
        }))
    }

    /// Persist all dirty in-memory drafts to SQLite. Called periodically and on shutdown.
    pub async fn flush_dirty_drafts(&self, db_pool: &DatabasePool) {
        let pending: Vec<SessionDraft> = {
            let drafts = self.drafts.read().await;
            drafts
                .values()
                .filter(|entry| entry.dirty)
                .map(|entry| entry.draft.clone())
                .collect()
        };
        if pending.is_empty() {
            return;
        }

        let flushed_revisions: Vec<(String, u64)> = {
            let Ok(db) = db_pool.get() else {
                return;
            };
            let store = SessionDraftStore::new(&db);
            let mut flushed = Vec::with_capacity(pending.len());
            for draft in pending {
                match store.save_draft(&draft) {
                    Ok(_) => flushed.push((draft.draft_key, draft.revision)),
                    Err(error) => {
                        tracing::warn!(
                            draft_key = %draft.draft_key,
                            %error,
                            "Failed to flush live composer draft to SQLite"
                        );
                    }
                }
            }
            flushed
        };

        if !flushed_revisions.is_empty() {
            let mut drafts = self.drafts.write().await;
            for (key, rev) in flushed_revisions {
                if let Some(entry) = drafts.get_mut(&key) {
                    if entry.draft.revision <= rev {
                        entry.dirty = false;
                    }
                }
            }
        }
    }

    pub fn subscribe_workspace(&self) -> broadcast::Receiver<WorkspaceSyncEnvelope> {
        self.workspace_tx.subscribe()
    }

    pub async fn subscribe_target(
        &self,
        target_key: &str,
    ) -> broadcast::Receiver<TargetedSyncEnvelope> {
        let mut targets = self.targets.write().await;
        if !targets.contains_key(target_key) && targets.len() >= MAX_TARGET_CHANNELS {
            let eviction = targets
                .iter()
                .filter(|(_, ch)| ch.sender.receiver_count() == 0)
                .min_by_key(|(_, ch)| ch.last_activity)
                .map(|(k, _)| k.clone())
                .or_else(|| {
                    targets
                        .iter()
                        .min_by_key(|(_, ch)| ch.last_activity)
                        .map(|(k, _)| k.clone())
                });
            if let Some(eviction) = eviction {
                targets.remove(&eviction);
            }
        }
        let channel = targets
            .entry(target_key.to_owned())
            .or_insert_with(TargetChannel::new);
        channel.last_activity = Instant::now();
        channel.sender.subscribe()
    }

    pub fn publish_workspace(
        &self,
        owner_user_id: Option<String>,
        origin_client_id: Option<String>,
        message: SyncServerMessage,
    ) {
        let _ = self.workspace_tx.send(WorkspaceSyncEnvelope {
            owner_user_id,
            origin_client_id,
            message,
        });
    }

    pub async fn publish_target(
        &self,
        target_key: &str,
        owner_user_id: Option<String>,
        origin_client_id: Option<String>,
        message: SyncServerMessage,
    ) {
        let sender = {
            let mut targets = self.targets.write().await;
            let Some(channel) = targets.get_mut(target_key) else {
                return;
            };
            channel.last_activity = Instant::now();
            channel.sender.clone()
        };
        let _ = sender.send(TargetedSyncEnvelope {
            owner_user_id,
            origin_client_id,
            message,
        });
    }

    // -----------------------------------------------------------------------
    // Live composer drafts
    // -----------------------------------------------------------------------

    /// Read the freshest draft (in-memory hot state first, falling back to SQLite).
    pub async fn get_draft(
        &self,
        db_pool: &DatabasePool,
        draft_key: &str,
        owner_user_id: Option<&str>,
    ) -> Result<Option<SessionDraftDto>, AppError> {
        {
            let drafts = self.drafts.read().await;
            if let Some(entry) = drafts.get(draft_key) {
                if entry.draft.user_id.as_deref() == owner_user_id {
                    return Ok(Some(draft_to_dto(&entry.draft)));
                }
                return Ok(None);
            }
        }

        let stored = {
            let db = db_pool.get()?;
            SessionDraftStore::new(&db).get_draft(draft_key, owner_user_id)?
        };
        if let Some(draft) = stored {
            let dto = draft_to_dto(&draft);
            self.cache_loaded_draft(draft).await;
            return Ok(Some(dto));
        }
        Ok(None)
    }

    /// Update a live composer draft in memory, fan out immediately to every other
    /// subscriber on `draft_key`, and persist immediately when cleared or requested.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_draft(
        &self,
        db_pool: &DatabasePool,
        draft_key: &str,
        session_id: Option<&str>,
        owner_user_id: Option<&str>,
        text: String,
        cursor_offset: Option<u32>,
        client_id: Option<&str>,
        surface: Option<&str>,
        immediate_persist: bool,
    ) -> Result<SessionDraftDto, AppError> {
        if draft_key.trim().is_empty() {
            return Err(AppError::BadRequest("draft_key cannot be empty".into()));
        }
        if text.len() > MAX_DRAFT_BYTES {
            return Err(AppError::BadRequest(format!(
                "Draft exceeds maximum size of {} bytes",
                MAX_DRAFT_BYTES
            )));
        }

        // Hydrate from SQLite once if not yet in hot memory so revisions remain
        // monotonic across restarts.
        let needs_hydrate = { !self.drafts.read().await.contains_key(draft_key) };
        if needs_hydrate {
            let existing = db_pool.get().ok().and_then(|db| {
                SessionDraftStore::new(&db)
                    .get_draft(draft_key, owner_user_id)
                    .ok()
                    .flatten()
            });
            if let Some(existing) = existing {
                self.cache_loaded_draft(existing).await;
            }
        }

        let now = Utc::now().to_rfc3339();
        let should_persist_now = immediate_persist || text.is_empty();
        let updated_draft = {
            let mut drafts = self.drafts.write().await;
            if let Some(existing) = drafts.get(draft_key) {
                if existing.draft.user_id.as_deref() != owner_user_id {
                    return Err(AppError::NotFound(format!("Draft {draft_key} not found")));
                }
            }
            if !drafts.contains_key(draft_key) && drafts.len() >= MAX_CACHED_DRAFTS {
                if let Some(evict_key) = drafts
                    .iter()
                    .filter(|(_, e)| !e.dirty)
                    .min_by_key(|(_, e)| e.last_activity)
                    .map(|(k, _)| k.clone())
                {
                    drafts.remove(&evict_key);
                }
            }

            let next_revision = drafts
                .get(draft_key)
                .map(|e| e.draft.revision.saturating_add(1))
                .unwrap_or(1);
            let effective_session_id = session_id.map(ToOwned::to_owned).or_else(|| {
                drafts
                    .get(draft_key)
                    .and_then(|e| e.draft.session_id.clone())
            });
            let draft = SessionDraft {
                draft_key: draft_key.to_owned(),
                session_id: effective_session_id,
                user_id: owner_user_id.map(ToOwned::to_owned),
                text,
                revision: next_revision,
                cursor_offset,
                updated_by_client_id: client_id.map(ToOwned::to_owned),
                updated_by_surface: surface.map(ToOwned::to_owned),
                updated_at: now,
            };
            drafts.insert(
                draft_key.to_owned(),
                LiveDraftEntry {
                    draft: draft.clone(),
                    dirty: !should_persist_now,
                    last_activity: Instant::now(),
                },
            );
            draft
        };

        if should_persist_now {
            if let Ok(db) = db_pool.get() {
                if let Err(error) = SessionDraftStore::new(&db).save_draft(&updated_draft) {
                    tracing::warn!(draft_key, %error, "Immediate draft save failed");
                }
            }
        }

        // Mark typing presence if this draft belongs to an existing session.
        if let (Some(sid), Some(cid)) = (updated_draft.session_id.as_deref(), client_id) {
            self.note_typing(
                sid,
                owner_user_id.map(ToOwned::to_owned),
                cid,
                surface.unwrap_or("client"),
                !updated_draft.text.is_empty(),
            )
            .await;
        }

        let dto = draft_to_dto(&updated_draft);
        self.publish_target(
            draft_key,
            owner_user_id.map(ToOwned::to_owned),
            client_id.map(ToOwned::to_owned),
            SyncServerMessage::DraftUpdated { draft: dto.clone() },
        )
        .await;

        Ok(dto)
    }

    /// Clear a draft atomically (e.g. when a prompt is submitted or deleted)
    /// and broadcast the cleared state to all subscribers.
    pub async fn clear_draft(
        &self,
        db_pool: &DatabasePool,
        draft_key: &str,
        session_id: Option<&str>,
        owner_user_id: Option<&str>,
        origin_client_id: Option<&str>,
        origin_surface: Option<&str>,
    ) -> Option<SessionDraftDto> {
        let persisted = db_pool.get().ok().and_then(|db| {
            SessionDraftStore::new(&db)
                .clear_draft(
                    draft_key,
                    session_id,
                    owner_user_id,
                    origin_client_id,
                    origin_surface,
                )
                .ok()
        });

        let cleared = {
            let mut drafts = self.drafts.write().await;
            let mem_rev = drafts
                .get(draft_key)
                .map(|e| e.draft.revision.saturating_add(1))
                .unwrap_or(1);
            let mut draft = persisted.unwrap_or_else(|| SessionDraft {
                draft_key: draft_key.to_owned(),
                session_id: session_id.map(ToOwned::to_owned),
                user_id: owner_user_id.map(ToOwned::to_owned),
                text: String::new(),
                revision: mem_rev,
                cursor_offset: Some(0),
                updated_by_client_id: origin_client_id.map(ToOwned::to_owned),
                updated_by_surface: origin_surface.map(ToOwned::to_owned),
                updated_at: Utc::now().to_rfc3339(),
            });
            if draft.revision < mem_rev {
                draft.revision = mem_rev;
            }
            drafts.insert(
                draft_key.to_owned(),
                LiveDraftEntry {
                    draft: draft.clone(),
                    dirty: false,
                    last_activity: Instant::now(),
                },
            );
            draft
        };

        let dto = draft_to_dto(&cleared);
        self.publish_target(
            draft_key,
            owner_user_id.map(ToOwned::to_owned),
            None, // deliver clear to every viewer so composers always stay in sync on send
            SyncServerMessage::DraftUpdated { draft: dto.clone() },
        )
        .await;
        Some(dto)
    }

    /// Return merged non-empty drafts (hot memory + SQLite) for `owner_user_id`.
    pub async fn list_non_empty_drafts(
        &self,
        db_pool: &DatabasePool,
        owner_user_id: Option<&str>,
    ) -> Vec<SessionDraftDto> {
        let mut by_key: HashMap<String, SessionDraft> = HashMap::new();
        if let Ok(db) = db_pool.get() {
            if let Ok(stored) = SessionDraftStore::new(&db).list_non_empty_drafts(owner_user_id) {
                for draft in stored {
                    by_key.insert(draft.draft_key.clone(), draft);
                }
            }
        }
        {
            let drafts = self.drafts.read().await;
            for (key, entry) in drafts.iter() {
                if entry.draft.user_id.as_deref() != owner_user_id {
                    continue;
                }
                if entry.draft.text.is_empty() {
                    by_key.remove(key);
                } else {
                    let replace = by_key
                        .get(key)
                        .is_none_or(|stored| entry.draft.revision >= stored.revision);
                    if replace {
                        by_key.insert(key.clone(), entry.draft.clone());
                    }
                }
            }
        }
        let mut list: Vec<SessionDraftDto> = by_key.values().map(draft_to_dto).collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        list
    }

    pub async fn has_non_empty_draft(
        &self,
        db_pool: &DatabasePool,
        session_id: &str,
        owner_user_id: Option<&str>,
    ) -> bool {
        self.get_draft(db_pool, session_id, owner_user_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|d| !d.text.is_empty())
    }

    pub async fn remove_cached_draft(&self, draft_key: &str) {
        self.drafts.write().await.remove(draft_key);
    }

    async fn cache_loaded_draft(&self, draft: SessionDraft) {
        let mut drafts = self.drafts.write().await;
        if let Some(existing) = drafts.get(&draft.draft_key) {
            if existing.draft.revision >= draft.revision {
                return;
            }
        }
        drafts.insert(
            draft.draft_key.clone(),
            LiveDraftEntry {
                draft,
                dirty: false,
                last_activity: Instant::now(),
            },
        );
    }

    // -----------------------------------------------------------------------
    // Live WS viewer & typing presence
    // -----------------------------------------------------------------------

    pub async fn add_viewer(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        client_id: String,
        surface: String,
    ) -> Vec<SyncPresenceClientDto> {
        let snapshot = {
            let mut viewers = self.viewers.write().await;
            let entry = viewers.entry(session_id.to_owned()).or_default();
            entry.insert(
                client_id.clone(),
                LiveViewer {
                    client_id,
                    surface,
                    last_seen_at: Utc::now(),
                    last_typed_at: None,
                },
            );
            build_presence_list(entry)
        };
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::PresenceUpdated {
                session_id: session_id.to_owned(),
                clients: snapshot.clone(),
            },
        )
        .await;
        snapshot
    }

    pub async fn remove_viewer(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        client_id: &str,
    ) {
        let snapshot = {
            let mut viewers = self.viewers.write().await;
            let Some(entry) = viewers.get_mut(session_id) else {
                return;
            };
            if entry.remove(client_id).is_none() {
                return;
            }
            let list = build_presence_list(entry);
            if entry.is_empty() {
                viewers.remove(session_id);
            }
            list
        };
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::PresenceUpdated {
                session_id: session_id.to_owned(),
                clients: snapshot,
            },
        )
        .await;
    }

    pub async fn note_typing(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        client_id: &str,
        surface: &str,
        typing: bool,
    ) {
        let snapshot = {
            let mut viewers = self.viewers.write().await;
            let entry = viewers.entry(session_id.to_owned()).or_default();
            let viewer = entry
                .entry(client_id.to_owned())
                .or_insert_with(|| LiveViewer {
                    client_id: client_id.to_owned(),
                    surface: surface.to_owned(),
                    last_seen_at: Utc::now(),
                    last_typed_at: None,
                });
            viewer.last_seen_at = Utc::now();
            viewer.last_typed_at = typing.then(Instant::now);
            build_presence_list(entry)
        };
        self.publish_target(
            session_id,
            owner_user_id,
            Some(client_id.to_owned()),
            SyncServerMessage::PresenceUpdated {
                session_id: session_id.to_owned(),
                clients: snapshot,
            },
        )
        .await;
    }

    pub async fn presence_snapshot(&self, session_id: &str) -> Vec<SyncPresenceClientDto> {
        let viewers = self.viewers.read().await;
        viewers
            .get(session_id)
            .map(build_presence_list)
            .unwrap_or_default()
    }

    // -----------------------------------------------------------------------
    // High-level event emitters used by HTTP routes & orchestrator bridge
    // -----------------------------------------------------------------------

    pub async fn emit_user_message_added(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        origin_client_id: Option<String>,
        origin_surface: Option<String>,
        content: Value,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            origin_client_id.clone(),
            SyncServerMessage::UserMessageAdded {
                session_id: session_id.to_owned(),
                role: "user".to_string(),
                content,
                origin_client_id,
                origin_surface,
            },
        )
        .await;
    }

    pub async fn emit_agent_event(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        generation: u64,
        sequence: u64,
        event: Value,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::AgentEvent {
                session_id: session_id.to_owned(),
                generation,
                sequence,
                event,
            },
        )
        .await;
    }

    pub async fn emit_session_state_changed(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        agent_state: &str,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::SessionStateChanged {
                session_id: session_id.to_owned(),
                agent_state: agent_state.to_owned(),
            },
        )
        .await;
    }

    pub async fn emit_approval_resolved(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        tool_call_id: &str,
        approved: bool,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::ApprovalResolved {
                session_id: session_id.to_owned(),
                tool_call_id: tool_call_id.to_owned(),
                approved,
            },
        )
        .await;
    }

    pub async fn emit_interaction_resolved(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        tool_call_id: &str,
        result: &str,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::InteractionResolved {
                session_id: session_id.to_owned(),
                tool_call_id: tool_call_id.to_owned(),
                result: result.to_owned(),
            },
        )
        .await;
    }

    pub async fn emit_queue_updated(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        items: Vec<QueuedInputDto>,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::QueueUpdated {
                session_id: session_id.to_owned(),
                items,
            },
        )
        .await;
    }

    pub async fn emit_tasks_updated(
        &self,
        session_id: &str,
        owner_user_id: Option<String>,
        tasks: Vec<ThreadTaskDto>,
    ) {
        self.publish_target(
            session_id,
            owner_user_id,
            None,
            SyncServerMessage::TasksUpdated {
                session_id: session_id.to_owned(),
                tasks,
            },
        )
        .await;
    }

    pub fn emit_session_created(
        &self,
        owner_user_id: Option<String>,
        session: SyncSessionSummaryDto,
    ) {
        self.publish_workspace(
            owner_user_id,
            None,
            SyncServerMessage::SessionCreated { session },
        );
    }

    pub fn emit_session_updated(
        &self,
        owner_user_id: Option<String>,
        session: SyncSessionSummaryDto,
    ) {
        self.publish_workspace(
            owner_user_id,
            None,
            SyncServerMessage::SessionUpdated { session },
        );
    }

    pub fn emit_session_deleted(&self, owner_user_id: Option<String>, session_id: String) {
        self.publish_workspace(
            owner_user_id,
            None,
            SyncServerMessage::SessionDeleted { session_id },
        );
    }

    pub fn emit_active_context_changed(
        &self,
        owner_user_id: Option<String>,
        origin_client_id: Option<String>,
        session_id: String,
        working_dir: Option<String>,
        surface: Option<String>,
    ) {
        self.publish_workspace(
            owner_user_id,
            origin_client_id,
            SyncServerMessage::ActiveContextChanged {
                session_id,
                working_dir,
                surface,
            },
        );
    }

    pub fn emit_git_changed(
        &self,
        owner_user_id: Option<String>,
        repo_root: String,
        branch: Option<String>,
        reason: Option<String>,
    ) {
        self.publish_workspace(
            owner_user_id,
            None,
            SyncServerMessage::GitChanged {
                repo_root,
                branch,
                reason,
            },
        );
    }
}

pub fn draft_to_dto(draft: &SessionDraft) -> SessionDraftDto {
    SessionDraftDto {
        draft_key: draft.draft_key.clone(),
        session_id: draft.session_id.clone(),
        text: draft.text.clone(),
        revision: draft.revision,
        cursor_offset: draft.cursor_offset,
        updated_by_client_id: draft.updated_by_client_id.clone(),
        updated_by_surface: draft.updated_by_surface.clone(),
        updated_at: draft.updated_at.clone(),
    }
}

pub fn session_info_to_sync_summary(
    session: &SessionInfo,
    has_draft: bool,
) -> SyncSessionSummaryDto {
    SyncSessionSummaryDto {
        id: session.id.clone(),
        title: session.title.clone(),
        agent_state: session.agent_state.clone(),
        session_type: session.session_type.to_string(),
        mode: session.work_mode.to_string(),
        permission_mode: session.permission_mode.as_str().to_string(),
        model: session.model.clone(),
        working_dir: session.working_dir.clone(),
        project_dir: session.project_dir.clone(),
        token_count: session.token_count.unwrap_or(0),
        pinned: session.pinned_at.is_some(),
        archived: session.archived_at.is_some(),
        has_draft,
        updated_at: session.updated_at.to_rfc3339(),
    }
}

/// Extract optional originating client ID and surface from HTTP request headers.
pub fn extract_client_origin(headers: &axum::http::HeaderMap) -> (Option<String>, Option<String>) {
    let client_id = headers
        .get(CLIENT_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(ToOwned::to_owned);
    let surface = headers
        .get(CLIENT_SURFACE_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(ToOwned::to_owned);
    (client_id, surface)
}

/// Resolve workspace continuity for a surface opening or resuming.
pub async fn resolve_workspace_continuity(
    state: &crate::AppState,
    user_id: Option<&str>,
    working_dir: Option<&str>,
) -> Result<WorkspaceContinuityResponse, AppError> {
    let norm_requested_dir = working_dir.and_then(normalize_continuity_dir);
    let (sessions, global_record, dir_record) = {
        let db = state.db_pool.get()?;
        let session_manager = mitsuro_core::SessionManager::new(db.into_inner());
        let sessions = session_manager.list_sessions_for_user(None, user_id)?;
        let draft_store = SessionDraftStore::new(session_manager.db());
        let global_record = draft_store.get_global_continuity(user_id)?;
        let dir_record = match norm_requested_dir.as_deref() {
            Some(target_dir) => draft_store.get_dir_continuity(user_id, target_dir)?,
            None => None,
        };
        (sessions, global_record, dir_record)
    };
    let active_drafts = state
        .sync_hub
        .list_non_empty_drafts(&state.db_pool, user_id)
        .await;
    let draft_session_ids: HashSet<&str> = active_drafts
        .iter()
        .filter_map(|d| d.session_id.as_deref())
        .collect();

    let live_inputs: HashSet<String> =
        { state.session_inputs.read().await.keys().cloned().collect() };

    let is_live = |s: &SessionInfo| {
        matches!(
            s.agent_state.as_str(),
            "streaming" | "tool_executing" | "awaiting_input"
        ) || live_inputs.contains(&s.id)
    };

    let live_session_ids: Vec<String> = sessions
        .iter()
        .filter(|s| is_live(s))
        .map(|s| s.id.clone())
        .collect();

    let global_active_surface = global_record
        .as_ref()
        .and_then(|r| r.active_surface.clone());
    let global_recorded_id = global_record
        .as_ref()
        .and_then(|r| r.active_session_id.as_deref())
        .filter(|id| sessions.iter().any(|s| s.id == *id))
        .map(ToOwned::to_owned);

    let (global_recommended, global_reason) =
        if let Some(live) = sessions.iter().find(|s| is_live(s)) {
            // Prefer the recorded active session if it is itself live; otherwise the freshest live session.
            if let Some(ref rec) = global_recorded_id {
                if sessions.iter().any(|s| s.id == *rec && is_live(s)) {
                    (Some(rec.clone()), Some("global_live".to_string()))
                } else {
                    (Some(live.id.clone()), Some("global_live".to_string()))
                }
            } else {
                (Some(live.id.clone()), Some("global_live".to_string()))
            }
        } else if let Some(ref rec) = global_recorded_id {
            (Some(rec.clone()), Some("global_active".to_string()))
        } else if let Some(drafted) = sessions
            .iter()
            .find(|s| draft_session_ids.contains(s.id.as_str()))
        {
            (Some(drafted.id.clone()), Some("global_draft".to_string()))
        } else if let Some(latest) = sessions.first() {
            (Some(latest.id.clone()), Some("global_recent".to_string()))
        } else {
            (None, None)
        };

    let (directory_session_id, directory_reason) = if let Some(ref target_dir) = norm_requested_dir
    {
        let dir_sessions: Vec<&SessionInfo> = sessions
            .iter()
            .filter(|s| {
                s.working_dir
                    .as_deref()
                    .and_then(normalize_continuity_dir)
                    .as_deref()
                    == Some(target_dir.as_str())
                    || s.project_dir
                        .as_deref()
                        .and_then(normalize_continuity_dir)
                        .as_deref()
                        == Some(target_dir.as_str())
            })
            .collect();

        if let Some(live) = dir_sessions.iter().find(|s| is_live(s)) {
            (Some(live.id.clone()), Some("directory_live".to_string()))
        } else if let Some(drafted) = dir_sessions
            .iter()
            .find(|s| draft_session_ids.contains(s.id.as_str()))
        {
            (
                Some(drafted.id.clone()),
                Some("directory_draft".to_string()),
            )
        } else {
            let dir_recorded = dir_record
                .and_then(|r| r.active_session_id)
                .filter(|id| dir_sessions.iter().any(|s| s.id == *id));
            if let Some(rec) = dir_recorded {
                (Some(rec), Some("directory_active".to_string()))
            } else if let Some(latest) = dir_sessions.first() {
                (
                    Some(latest.id.clone()),
                    Some("directory_recent".to_string()),
                )
            } else {
                (None, None)
            }
        }
    } else {
        (None, None)
    };

    let (recommended_session_id, recommendation_reason) = if directory_session_id.is_some() {
        (directory_session_id.clone(), directory_reason)
    } else {
        (global_recommended.clone(), global_reason)
    };

    Ok(WorkspaceContinuityResponse {
        recommended_session_id,
        recommendation_reason,
        global_active_session_id: global_recorded_id.or(global_recommended),
        global_active_surface,
        directory_session_id,
        live_session_ids,
        active_drafts,
    })
}

fn build_presence_list(viewers: &HashMap<String, LiveViewer>) -> Vec<SyncPresenceClientDto> {
    let now = Instant::now();
    let mut clients: Vec<SyncPresenceClientDto> = viewers
        .values()
        .map(|v| SyncPresenceClientDto {
            client_id: v.client_id.clone(),
            surface: v.surface.clone(),
            capability: "co_controller".to_string(),
            typing: v
                .last_typed_at
                .is_some_and(|ts| now.saturating_duration_since(ts) <= TYPING_INDICATOR_TTL),
            last_seen_at: v.last_seen_at.to_rfc3339(),
        })
        .collect();
    clients.sort_by(|a, b| a.client_id.cmp(&b.client_id));
    clients
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitsuro_core::storage::{Database, SessionManager};

    #[tokio::test]
    async fn draft_updates_fan_out_in_real_time_and_flush_durably() {
        let temp = tempfile::tempdir().expect("temp dir");
        let db_path = temp.path().join("sync-hub.db");
        let pool = DatabasePool::new(&db_path).expect("pool");
        let session_id = {
            let db = pool.get().expect("db");
            SessionManager::new(db.into_inner())
                .create_session("Live Typing", None, Some("/repo"))
                .expect("session")
        };

        let hub = Arc::new(SyncHub::default());
        let mut rx = hub.subscribe_target(&session_id).await;

        let dto = hub
            .update_draft(
                &pool,
                &session_id,
                Some(&session_id),
                None,
                "typing on phone".to_string(),
                Some(15),
                Some("ios-1"),
                Some("ios"),
                false,
            )
            .await
            .expect("update draft");
        assert_eq!(dto.revision, 1);
        assert_eq!(dto.text, "typing on phone");

        // `update_draft` emits both typing presence and the live `DraftUpdated` frame.
        let mut saw_draft = false;
        while let Ok(env) = rx.try_recv() {
            if let SyncServerMessage::DraftUpdated { ref draft } = env.message {
                assert_eq!(env.origin_client_id.as_deref(), Some("ios-1"));
                assert_eq!(draft.text, "typing on phone");
                assert_eq!(draft.revision, 1);
                saw_draft = true;
            }
        }
        assert!(saw_draft, "expected live DraftUpdated fan-out frame");

        hub.flush_dirty_drafts(&pool).await;
        let reloaded = {
            let db = Database::new(&db_path).expect("reopen");
            SessionDraftStore::new(&db)
                .get_draft(&session_id, None)
                .expect("load draft")
                .expect("persisted draft")
        };
        assert_eq!(reloaded.text, "typing on phone");
        assert_eq!(reloaded.revision, 1);

        let cleared = hub
            .clear_draft(
                &pool,
                &session_id,
                Some(&session_id),
                None,
                Some("tui-1"),
                Some("tui"),
            )
            .await
            .expect("clear draft");
        assert_eq!(cleared.revision, 2);
        assert!(cleared.text.is_empty());
    }
}
