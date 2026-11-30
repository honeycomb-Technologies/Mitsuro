//! Scheduled background thread API (`/api/schedules`).
//!
//! Lightweight replacement for the retired Hive daemon schedule/worker/group API.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use mitsuro_core::storage::{
    CreateScheduleInput, Database, Schedule, ScheduleStatus, ScheduleStore, UpdateScheduleInput,
};

use super::session_access::{current_user_id, request_workspace_scope};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::utils::workspace::resolve_optional_workspace_path;
use crate::AppState;

const DEFAULT_SCHEDULE_LIMIT: usize = 200;
const MAX_SCHEDULE_LIMIT: usize = 500;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_schedules).post(create_schedule))
        .route(
            "/:id",
            get(get_schedule)
                .patch(update_schedule)
                .delete(delete_schedule),
        )
        .route("/:id/pause", post(pause_schedule))
        .route("/:id/resume", post(resume_schedule))
        .route("/:id/run", post(run_schedule_now))
}

#[derive(Debug, Deserialize)]
struct ListSchedulesQuery {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
struct ScheduleListResponse {
    schedules: Vec<Schedule>,
}

#[derive(Debug, Serialize)]
struct RunScheduleResponse {
    schedule: Schedule,
    session_id: String,
}

async fn list_schedules(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<ListSchedulesQuery>,
) -> Result<Json<ScheduleListResponse>, AppError> {
    let limit = query
        .limit
        .unwrap_or(DEFAULT_SCHEDULE_LIMIT)
        .min(MAX_SCHEDULE_LIMIT);
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedules = store.list(current_user_id(user.as_ref()), limit)?;
    Ok(Json(ScheduleListResponse { schedules }))
}

async fn create_schedule(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(mut input): Json<CreateScheduleInput>,
) -> Result<(StatusCode, Json<Schedule>), AppError> {
    input.project_dir = resolve_schedule_project_dir(&state, user.as_ref(), input.project_dir)?;
    let scope = request_workspace_scope(&state, user.as_ref());
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedule = store
        .create(
            current_user_id(user.as_ref()),
            input,
            &scope.allowed_root,
            &scope.base_dir,
        )
        .map_err(|err| AppError::BadRequest(err.to_string()))?;
    state.scheduler.notify_changed();
    Ok((StatusCode::CREATED, Json(schedule)))
}

async fn get_schedule(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<Schedule>, AppError> {
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedule = store
        .get(&id, current_user_id(user.as_ref()))?
        .ok_or_else(|| AppError::NotFound(format!("Schedule {id} not found")))?;
    Ok(Json(schedule))
}

async fn update_schedule(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
    Json(mut input): Json<UpdateScheduleInput>,
) -> Result<Json<Schedule>, AppError> {
    if let Some(project_dir) = input.project_dir.take() {
        input.project_dir = Some(resolve_schedule_project_dir(
            &state,
            user.as_ref(),
            project_dir,
        )?);
    }
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedule = store
        .update(&id, current_user_id(user.as_ref()), input)
        .map_err(|err| AppError::BadRequest(err.to_string()))?
        .ok_or_else(|| AppError::NotFound(format!("Schedule {id} not found")))?;
    state.scheduler.notify_changed();
    Ok(Json(schedule))
}

async fn pause_schedule(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<Schedule>, AppError> {
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedule = store
        .set_status(&id, current_user_id(user.as_ref()), ScheduleStatus::Paused)?
        .ok_or_else(|| AppError::NotFound(format!("Schedule {id} not found")))?;
    Ok(Json(schedule))
}

async fn resume_schedule(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<Schedule>, AppError> {
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedule = store
        .set_status(&id, current_user_id(user.as_ref()), ScheduleStatus::Enabled)?
        .ok_or_else(|| AppError::NotFound(format!("Schedule {id} not found")))?;
    state.scheduler.notify_changed();
    Ok(Json(schedule))
}

async fn run_schedule_now(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<RunScheduleResponse>, AppError> {
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let schedule = store
        .get(&id, current_user_id(user.as_ref()))?
        .ok_or_else(|| AppError::NotFound(format!("Schedule {id} not found")))?;
    let session_id = state
        .scheduler
        .trigger_now(&state, schedule.clone())
        .await?;
    let refreshed = ScheduleStore::new(Database::new(&state.db_path)?)
        .get(&id, current_user_id(user.as_ref()))?
        .unwrap_or(schedule);
    Ok(Json(RunScheduleResponse {
        schedule: refreshed,
        session_id,
    }))
}

async fn delete_schedule(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let store = ScheduleStore::new(Database::new(&state.db_path)?);
    let deleted = store.delete(&id, current_user_id(user.as_ref()))?;
    if !deleted {
        return Err(AppError::NotFound(format!("Schedule {id} not found")));
    }
    state.scheduler.notify_changed();
    Ok(StatusCode::NO_CONTENT)
}

fn resolve_schedule_project_dir(
    state: &AppState,
    user: Option<&CurrentUser>,
    project_dir: Option<String>,
) -> Result<Option<String>, AppError> {
    let Some(raw) = project_dir.filter(|value| !value.trim().is_empty()) else {
        return Ok(None);
    };
    let scope = request_workspace_scope(state, user);
    resolve_optional_workspace_path(Some(&raw), &scope.base_dir, &scope.allowed_root)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    use axum::extract::{Path, Query, State};
    use axum::http::StatusCode;
    use axum::Json;
    use tokio::sync::{Mutex, RwLock};

    use mitsuro_core::agent::{AgentCancellation, UserHookManager};
    use mitsuro_core::ai::models::create_model_registry;
    use mitsuro_core::mcp::McpManager;
    use mitsuro_core::process::ProcessRegistry;
    use mitsuro_core::scheduler::RecurrenceV1;
    use mitsuro_core::skills::SkillsManager;
    use mitsuro_core::storage::credentials::CredentialStore;
    use mitsuro_core::storage::{CreateScheduleInput, Database, ScheduleStatus};
    use mitsuro_core::tools::registry::ToolRegistry;

    use super::*;
    use crate::routes::test_support::current_user;
    use crate::AppState;

    fn test_state() -> (AppState, PathBuf) {
        let temp_dir =
            std::env::temp_dir().join(format!("mitsuro-schedules-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir");
        let db_path = temp_dir.join("mitsuro.db");
        Database::new(&db_path).expect("db");
        let working_dir = temp_dir.join("workspace");
        std::fs::create_dir_all(&working_dir).expect("workspace");

        let state = AppState {
            server_port: 3000,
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
        (state, temp_dir)
    }

    #[tokio::test]
    async fn schedule_crud_and_owner_isolation() {
        let (state, temp_dir) = test_state();
        let alice = || Some(current_user("alice", &temp_dir));
        let bob = || Some(current_user("bob", &temp_dir));

        let (status, Json(created)) = create_schedule(
            State(state.clone()),
            alice(),
            Json(CreateScheduleInput {
                title: "Morning digest".to_string(),
                prompt: "Summarize git changes".to_string(),
                project_dir: None,
                recurrence: RecurrenceV1::Daily {
                    start_date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                    time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
                },
                timezone: "UTC".to_string(),
                dst_policy: Default::default(),
                model: None,
            }),
        )
        .await
        .expect("create schedule");
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created.status, ScheduleStatus::Enabled);
        assert!(created.next_fire_at.is_some());

        // Bob cannot see Alice's schedule
        let bob_get = get_schedule(State(state.clone()), bob(), Path(created.id.clone())).await;
        assert!(matches!(bob_get, Err(AppError::NotFound(_))));
        let Json(bob_list) = list_schedules(
            State(state.clone()),
            bob(),
            Query(ListSchedulesQuery { limit: None }),
        )
        .await
        .expect("bob list");
        assert!(bob_list.schedules.is_empty());

        // Pause and resume
        let Json(paused) = pause_schedule(State(state.clone()), alice(), Path(created.id.clone()))
            .await
            .expect("pause");
        assert_eq!(paused.status, ScheduleStatus::Paused);
        assert!(paused.next_fire_at.is_none());

        let Json(resumed) =
            resume_schedule(State(state.clone()), alice(), Path(created.id.clone()))
                .await
                .expect("resume");
        assert_eq!(resumed.status, ScheduleStatus::Enabled);
        assert!(resumed.next_fire_at.is_some());

        // Delete
        let delete_status =
            delete_schedule(State(state.clone()), alice(), Path(created.id.clone()))
                .await
                .expect("delete");
        assert_eq!(delete_status, StatusCode::NO_CONTENT);

        let Json(alice_list) = list_schedules(
            State(state),
            alice(),
            Query(ListSchedulesQuery { limit: None }),
        )
        .await
        .expect("alice list");
        assert!(alice_list.schedules.is_empty());
    }
}
