use mitsuro_core::ai::models::ModelKey;
use mitsuro_core::storage::{
    PartialAssistantState, PendingInteractionSnapshot, RuntimeTraceEvent, RuntimeTraceSummary,
    SessionInfo, SessionRecoveryState, SessionType, WorkMode, WorkspaceMode,
};
use mitsuro_core::tools::registry::PermissionMode;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

// ============================================================================
// Session Types
// ============================================================================

#[derive(Deserialize)]
pub struct CreateSessionRequest {
    pub title: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub model_key: Option<ModelKey>,
    pub project_dir: Option<String>,
    pub working_dir: Option<String>,
    pub workspace_mode: Option<WorkspaceMode>,
    pub target_branch: Option<String>,
    #[serde(default)]
    pub session_type: Option<SessionType>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
}

#[derive(Deserialize)]
pub struct UpdateSessionRequest {
    pub title: Option<String>,
    pub project_dir: Option<String>,
    pub working_dir: Option<String>,
    pub workspace_mode: Option<WorkspaceMode>,
    pub mode: Option<WorkMode>,
    pub model: Option<String>,
    #[serde(default)]
    pub model_key: Option<ModelKey>,
    #[serde(
        default,
        alias = "targetBranch",
        deserialize_with = "deserialize_target_branch_update"
    )]
    pub target_branch: Option<Option<String>>,
    pub permission_mode: Option<PermissionMode>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

fn deserialize_target_branch_update<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use super::SessionTypeResponse;
    use mitsuro_core::storage::SessionType;

    use serde_json::json;

    use super::UpdateSessionRequest;

    #[test]
    fn update_session_request_accepts_null_target_branch_clear() {
        let req: UpdateSessionRequest = serde_json::from_value(json!({
            "target_branch": null,
        }))
        .expect("request should deserialize");

        assert_eq!(req.target_branch, Some(None));
    }

    #[test]
    fn update_session_request_accepts_camel_case_target_branch_alias() {
        let req: UpdateSessionRequest = serde_json::from_value(json!({
            "targetBranch": "feature/mobile-continuation",
        }))
        .expect("request should deserialize");

        assert_eq!(
            req.target_branch
                .as_ref()
                .and_then(|branch| branch.as_deref()),
            Some("feature/mobile-continuation")
        );
    }

    #[test]
    fn update_session_request_accepts_pin_and_archive_changes() {
        let req: UpdateSessionRequest = serde_json::from_value(json!({
            "pinned": true,
            "archived": false,
        }))
        .expect("request should deserialize");

        assert_eq!(req.pinned, Some(true));
        assert_eq!(req.archived, Some(false));
    }

    #[test]
    fn session_type_response_serializes_canonical_names() {
        assert_eq!(
            serde_json::to_value(SessionTypeResponse::new(SessionType::Hive)).expect("hive wire"),
            "hive"
        );
        assert_eq!(
            serde_json::to_value(SessionTypeResponse::new(SessionType::Code)).expect("code wire"),
            "code"
        );
    }
}

#[derive(Deserialize)]
pub struct PinchRequest {
    /// Optional hints about what to preserve
    #[serde(alias = "hints")]
    pub preservation_hints: Option<String>,
    /// Optional direction for the new session
    pub direction: Option<String>,
}

#[derive(Serialize)]
pub struct PinchResponse {
    /// The compacted session (same id as source)
    pub session: SessionResponse,
    /// Summary of what was preserved
    pub summary: String,
    /// Key decisions preserved
    pub key_decisions: Vec<String>,
    /// Pending tasks carried forward
    pub pending_tasks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_tokens_before: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_tokens_after: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_messages: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction_count: Option<u32>,
}

#[derive(Serialize)]
pub struct SessionResponse {
    pub id: String,
    pub title: String,
    pub agent_state: String,
    pub updated_at: String,
    pub token_count: Option<usize>,
    pub parent_session_id: Option<String>,
    pub working_dir: Option<String>,
    pub project_dir: Option<String>,
    pub workspace_mode: WorkspaceMode,
    pub session_type: SessionTypeResponse,
    pub mode: WorkMode,
    pub model: Option<String>,
    pub model_key: Option<ModelKey>,
    pub model_catalog_revision: Option<String>,
    pub target_branch: Option<String>,
    pub permission_mode: PermissionMode,
    pub pinned_at: Option<String>,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct SessionTypeResponse {
    value: SessionType,
}

impl SessionTypeResponse {
    fn new(value: SessionType) -> Self {
        Self { value }
    }
}

impl Serialize for SessionTypeResponse {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let value = match self.value {
            SessionType::Hive => "hive",
            SessionType::Chat => "chat",
            SessionType::Code => "code",
        };
        serializer.serialize_str(value)
    }
}

impl PartialEq<SessionType> for SessionTypeResponse {
    fn eq(&self, other: &SessionType) -> bool {
        self.value == *other
    }
}

impl From<SessionInfo> for SessionResponse {
    fn from(s: SessionInfo) -> Self {
        Self {
            id: s.id,
            title: s.title,
            agent_state: s.agent_state,
            updated_at: s.updated_at.to_rfc3339(),
            token_count: s.token_count,
            parent_session_id: s.parent_session_id,
            working_dir: s.working_dir,
            project_dir: s.project_dir,
            workspace_mode: s.workspace_mode,
            session_type: SessionTypeResponse::new(s.session_type),
            mode: s.work_mode,
            model: s.model,
            model_key: s.model_key,
            model_catalog_revision: s.model_catalog_revision,
            target_branch: s.target_branch,
            permission_mode: s.permission_mode,
            pinned_at: s.pinned_at.map(|value| value.to_rfc3339()),
            archived_at: s.archived_at.map(|value| value.to_rfc3339()),
        }
    }
}

#[derive(Serialize)]
pub struct SessionWithMessagesResponse {
    pub session: SessionResponse,
    pub messages: Vec<MessageResponse>,
}

/// Parent-scoped summary of a contained delegated child agent session.
#[derive(Debug, Clone, Serialize)]
pub struct SessionChildAgentResponse {
    pub child_session_id: String,
    pub parent_session_id: String,
    pub title: String,
    pub task: String,
    pub mode: String,
    pub model: String,
    pub background: bool,
    pub worktree: bool,
    /// Lifecycle status: "running" | "completed" | "failed" | "cancelled"
    pub status: String,
    pub current_tool: Option<String>,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
    pub stop_reason: Option<String>,
    pub summary: Option<String>,
    #[serde(default)]
    pub recent_activity: Vec<String>,
    pub updated_at: String,
}

/// Agent execution state for a session
#[derive(Serialize)]
pub struct SessionStateResponse {
    /// Session ID
    pub id: String,
    /// Agent state: "idle", "streaming", "tool_executing", "awaiting_input", "error"
    pub agent_state: String,
    /// When the agent started (if not idle)
    pub started_at: Option<String>,
    /// Last event timestamp (for activity tracking)
    pub last_event_at: Option<String>,
    /// Current persisted work mode
    pub mode: WorkMode,
    /// Current persisted permission mode.
    pub permission_mode: PermissionMode,
    /// Canonical durable Goal and plan aggregate, if the session has one.
    pub workflow: Option<mitsuro_core::workflow::WorkflowSnapshot>,
    /// Interrupted-turn recovery state, if any.
    pub recovery: Option<SessionRecoveryState>,
    /// Reload-safe pending tool approvals, user questions, and plan confirmations.
    pub pending_interactions: Vec<PendingInteractionSnapshot>,
    /// Authoritative in-flight partial assistant state for active sessions.
    pub live_partial_assistant: Option<PartialAssistantState>,
    /// Latest persisted runtime trace sequence observed for this session.
    pub last_event_sequence: Option<i64>,
    /// Cursor for the process-local canonical Code Agent live/replay stream.
    pub agent_stream_generation: u64,
    pub agent_stream_sequence: u64,
}

#[derive(Serialize)]
pub struct SessionTraceResponse {
    pub id: String,
    pub summary: RuntimeTraceSummary,
    pub events: Vec<RuntimeTraceEvent>,
    pub latest_sequence: Option<i64>,
}

#[derive(Deserialize)]
pub struct SessionPresenceHeartbeatRequest {
    pub client_id: String,
    pub surface: String,
    pub capability: crate::presence::PresenceCapability,
    pub last_event_sequence: Option<i64>,
}

#[derive(Serialize)]
pub struct SessionPresenceClientResponse {
    pub client_id: String,
    pub surface: String,
    pub capability: crate::presence::PresenceCapability,
    pub user_id: Option<String>,
    pub last_seen_at: String,
    pub last_event_sequence: Option<i64>,
    pub stale: bool,
}

#[derive(Serialize)]
pub struct SessionPresenceResponse {
    pub session_id: String,
    pub active_viewers: usize,
    pub active_controllers: usize,
    pub stale_clients: usize,
    pub clients: Vec<SessionPresenceClientResponse>,
}

/// Public identity for the client currently controlling a Code Agent. The
/// bearer-like lease token is intentionally excluded.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionControlLeaseSummary {
    pub client_id: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionControlStateResponse {
    pub session_id: String,
    pub controller: Option<SessionControlLeaseSummary>,
    pub ttl_seconds: u64,
}

/// Private mutation authority returned only to the client that takes control.
/// Route code must never include this structure in public summaries or logs.
#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct SessionControlLease {
    pub resource_id: String,
    pub client_id: String,
    pub lease_token: String,
    pub expires_at: String,
}

#[derive(Deserialize)]
pub struct TakeSessionControlRequest {
    pub client_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Serialize)]
pub struct TakeSessionControlResponse {
    pub lease: SessionControlLease,
}

#[derive(Deserialize)]
pub struct HeartbeatSessionControlRequest {
    pub client_id: String,
    pub lease_token: String,
}

#[derive(Serialize)]
pub struct ServerAccessResponse {
    pub local_url: String,
    pub remote_access_enabled: bool,
    pub remote_access_token_available: bool,
    pub revealed_remote_access_token: Option<String>,
    pub remote_launch_url: Option<String>,
    pub tailscale: TailscaleAccessResponse,
}

#[derive(Deserialize)]
pub struct UpdateServerAccessRequest {
    pub enabled: Option<bool>,
    pub rotate_token: Option<bool>,
    pub reveal_token: Option<bool>,
}

#[derive(Serialize)]
pub struct TailscaleAccessResponse {
    pub status: String,
    pub url: Option<String>,
    pub detail: Option<String>,
}

#[derive(Serialize)]
pub struct ActiveSessionStatusResponse {
    pub id: String,
    pub title: String,
    pub agent_state: String,
    pub started_at: Option<String>,
    pub last_event_at: Option<String>,
    pub working_dir: Option<String>,
    pub project_dir: Option<String>,
    pub workspace_mode: WorkspaceMode,
    pub active_viewers: usize,
    pub active_controllers: usize,
    pub stale_clients: usize,
}

#[derive(Serialize)]
pub struct ServerStatusResponse {
    pub active_agent_streams: usize,
    pub active_sessions: Vec<ActiveSessionStatusResponse>,
    pub memory: ServerMemoryStatusResponse,
    pub tailscale: TailscaleAccessResponse,
}

#[derive(Serialize)]
pub struct ServerMemoryStatusResponse {
    pub rss_bytes: Option<u64>,
    pub virtual_bytes: Option<u64>,
    pub peak_rss_bytes: Option<u64>,
    pub peak_virtual_bytes: Option<u64>,
}

#[derive(Serialize)]
pub struct MessageResponse {
    pub role: String,
    pub content: serde_json::Value,
}
