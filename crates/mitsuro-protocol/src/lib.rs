//! Shared wire protocol DTOs for Mitsuro clients (CLI/TUI, Rune desktop, mobile)
//! and `mitsuro-server`.
//!
//! Keep this crate dependency-light (serde + serde_json only) so every frontend
//! and server surface can share exact request/response shapes without pulling in
//! database or provider runtimes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
