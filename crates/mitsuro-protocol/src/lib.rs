//! Shared wire protocol DTOs for Mitsuro clients (CLI/TUI, Rune desktop, mobile)
//! and `mitsuro-server`.
//!
//! Keep this crate dependency-light (serde + serde_json only) so every frontend
//! and server surface can share exact request/response shapes without pulling in
//! database or provider runtimes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod qr;
pub use qr::{
    build_pairing_uri, PairedDeviceDto, PairingInvitationDto, PairingOverviewDto, PendingDeviceDto,
    QrMatrix,
};

/// Wire protocol version shared across HTTP/SSE/WebSocket surfaces.
pub const PROTOCOL_VERSION: u16 = 1;

/// Built-in system project ID for machine-wide threads not pinned to one repo.
pub const SYSTEM_PROJECT_ID: &str = "system";

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectDto {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub settings: Value,
    #[serde(default)]
    pub is_system: bool,
    #[serde(default)]
    pub thread_count: usize,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
    #[serde(default)]
    pub root_path: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateProjectRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub root_path: Option<Option<String>>,
    #[serde(default)]
    pub default_branch: Option<Option<String>>,
    #[serde(default)]
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListResponse {
    pub projects: Vec<ProjectDto>,
}

// ---------------------------------------------------------------------------
// Cross-thread FTS5 search
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadSearchHitDto {
    pub message_id: i64,
    pub session_id: String,
    pub session_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    pub role: String,
    pub snippet: String,
    pub created_at: String,
    pub rank: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSearchResponse {
    pub query: String,
    pub hits: Vec<ThreadSearchHitDto>,
}

// ---------------------------------------------------------------------------
// Server-owned follow-up queue (`queued_inputs`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedInputStatusDto {
    Queued,
    Processing,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedInputDto {
    pub id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_turn_id: Option<String>,
    pub content: Value,
    pub status: QueuedInputStatusDto,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnqueueInputRequest {
    pub content: Value,
    #[serde(default)]
    pub client_turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedInputListResponse {
    pub session_id: String,
    pub items: Vec<QueuedInputDto>,
}

// ---------------------------------------------------------------------------
// Per-thread task checklist (`thread_tasks`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadTaskStatusDto {
    Pending,
    InProgress,
    Completed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadTaskDto {
    pub id: String,
    pub session_id: String,
    pub position: i64,
    pub title: String,
    pub status: ThreadTaskStatusDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateThreadTaskRequest {
    pub title: String,
    #[serde(default)]
    pub status: Option<ThreadTaskStatusDto>,
    #[serde(default)]
    pub position: Option<i64>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateThreadTaskRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<ThreadTaskStatusDto>,
    #[serde(default)]
    pub position: Option<i64>,
    #[serde(default)]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceThreadTasksRequest {
    pub tasks: Vec<CreateThreadTaskRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadTaskListResponse {
    pub session_id: String,
    pub tasks: Vec<ThreadTaskDto>,
}

// ---------------------------------------------------------------------------
// Live cross-surface sync, composer drafts, and continuity (`/ws/sync`)
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}

/// Live or persisted composer draft for an existing session (`draft_key == session_id`)
/// or a pre-creation composer (`draft_key == "new:<dir>"` / `"new:default"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDraftDto {
    pub draft_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_offset: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by_surface: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateDraftRequest {
    pub text: String,
    #[serde(default)]
    pub cursor_offset: Option<u32>,
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
}

/// Server-authoritative continuity snapshot used when any interface opens or resumes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceContinuityResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_active_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_active_surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_session_id: Option<String>,
    #[serde(default)]
    pub live_session_ids: Vec<String>,
    #[serde(default)]
    pub active_drafts: Vec<SessionDraftDto>,
}

/// Compact session summary pushed over `/ws/sync` when sessions change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionSummaryDto {
    pub id: String,
    pub title: String,
    pub agent_state: String,
    pub session_type: String,
    pub mode: String,
    pub permission_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    #[serde(default)]
    pub token_count: usize,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub has_draft: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPresenceClientDto {
    pub client_id: String,
    pub surface: String,
    pub capability: String,
    #[serde(default)]
    pub typing: bool,
    pub last_seen_at: String,
}

/// Client -> Server frames over `/ws/sync`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncClientMessage {
    Hello {
        client_id: String,
        surface: String,
        #[serde(default)]
        working_dir: Option<String>,
    },
    SubscribeSession {
        session_id: String,
        #[serde(default)]
        after_generation: u64,
        #[serde(default)]
        after_sequence: u64,
        #[serde(default = "default_true")]
        focus: bool,
    },
    UnsubscribeSession {
        session_id: String,
    },
    SubscribeDraft {
        draft_key: String,
    },
    UnsubscribeDraft {
        draft_key: String,
    },
    UpdateDraft {
        draft_key: String,
        #[serde(default)]
        session_id: Option<String>,
        text: String,
        #[serde(default)]
        cursor_offset: Option<u32>,
        #[serde(default)]
        base_revision: u64,
        #[serde(default)]
        local_seq: u64,
    },
    SetActiveSession {
        session_id: String,
        #[serde(default)]
        working_dir: Option<String>,
    },
    Ping,
}

/// Server -> Client frames over `/ws/sync`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncServerMessage {
    Welcome {
        protocol_version: u16,
        client_id: String,
        continuity: WorkspaceContinuityResponse,
    },
    SessionSynced {
        session_id: String,
        agent_state: String,
        mode: String,
        permission_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        live_partial_assistant: Option<Value>,
        #[serde(default)]
        pending_interactions: Vec<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<SessionDraftDto>,
        #[serde(default)]
        queued_inputs: Vec<QueuedInputDto>,
        #[serde(default)]
        tasks: Vec<ThreadTaskDto>,
        #[serde(default)]
        presence: Vec<SyncPresenceClientDto>,
        agent_stream_generation: u64,
        agent_stream_sequence: u64,
    },
    DraftSynced {
        draft: SessionDraftDto,
    },
    DraftAck {
        draft_key: String,
        revision: u64,
        local_seq: u64,
    },
    DraftUpdated {
        draft: SessionDraftDto,
    },
    UserMessageAdded {
        session_id: String,
        role: String,
        content: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_client_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_surface: Option<String>,
    },
    AgentEvent {
        session_id: String,
        generation: u64,
        sequence: u64,
        event: Value,
    },
    ApprovalResolved {
        session_id: String,
        tool_call_id: String,
        approved: bool,
    },
    InteractionResolved {
        session_id: String,
        tool_call_id: String,
        result: String,
    },
    SessionStateChanged {
        session_id: String,
        agent_state: String,
    },
    QueueUpdated {
        session_id: String,
        items: Vec<QueuedInputDto>,
    },
    TasksUpdated {
        session_id: String,
        tasks: Vec<ThreadTaskDto>,
    },
    PresenceUpdated {
        session_id: String,
        clients: Vec<SyncPresenceClientDto>,
    },
    SessionCreated {
        session: SyncSessionSummaryDto,
    },
    SessionUpdated {
        session: SyncSessionSummaryDto,
    },
    SessionDeleted {
        session_id: String,
    },
    ActiveContextChanged {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        working_dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface: Option<String>,
    },
    /// Broadcast whenever a repository's working tree, branch, worktrees, or remote
    /// sync state changes (via `/api/git/*` mutations or agent turn completion).
    GitChanged {
        repo_root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Pong,
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn protocol_dtos_round_trip_cleanly() {
        let project = ProjectDto {
            id: SYSTEM_PROJECT_ID.to_string(),
            name: "System".to_string(),
            root_path: None,
            default_branch: None,
            settings: json!({}),
            is_system: true,
            thread_count: 3,
            created_at: "2026-11-25T00:00:00Z".to_string(),
            updated_at: "2026-11-25T00:00:00Z".to_string(),
        };
        let encoded = serde_json::to_string(&project).expect("serialize project");
        let decoded: ProjectDto = serde_json::from_str(&encoded).expect("deserialize project");
        assert_eq!(decoded, project);

        let task = ThreadTaskDto {
            id: "task-1".to_string(),
            session_id: "sess-1".to_string(),
            position: 0,
            title: "Run checks".to_string(),
            status: ThreadTaskStatusDto::InProgress,
            notes: Some("using 4 threads".to_string()),
            created_at: "2026-11-25T00:00:00Z".to_string(),
            updated_at: "2026-11-25T00:00:00Z".to_string(),
        };
        let encoded = serde_json::to_string(&task).expect("serialize task");
        assert!(encoded.contains(r#""status":"in_progress""#));
        let decoded: ThreadTaskDto = serde_json::from_str(&encoded).expect("deserialize task");
        assert_eq!(decoded, task);
    }
}
