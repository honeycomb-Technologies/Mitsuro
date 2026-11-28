//! Per-thread task checklist endpoints (`/api/sessions/:id/tasks`).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};

use mitsuro_core::storage::{
    CreateThreadTaskInput, ThreadTask, ThreadTaskStatus, ThreadTaskStore, UpdateThreadTaskInput,
};
use mitsuro_protocol::{
    CreateThreadTaskRequest, ReplaceThreadTasksRequest, ThreadTaskDto, ThreadTaskListResponse,
    ThreadTaskStatusDto, UpdateThreadTaskRequest,
};

use super::{ensure_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::AppState;

fn from_status_dto(status: ThreadTaskStatusDto) -> ThreadTaskStatus {
    match status {
        ThreadTaskStatusDto::Pending => ThreadTaskStatus::Pending,
        ThreadTaskStatusDto::InProgress => ThreadTaskStatus::InProgress,
        ThreadTaskStatusDto::Completed => ThreadTaskStatus::Completed,
        ThreadTaskStatusDto::Skipped => ThreadTaskStatus::Skipped,
    }
}

fn to_status_dto(status: ThreadTaskStatus) -> ThreadTaskStatusDto {
    match status {
        ThreadTaskStatus::Pending => ThreadTaskStatusDto::Pending,
        ThreadTaskStatus::InProgress => ThreadTaskStatusDto::InProgress,
        ThreadTaskStatus::Completed => ThreadTaskStatusDto::Completed,
        ThreadTaskStatus::Skipped => ThreadTaskStatusDto::Skipped,
    }
}

fn to_dto(task: ThreadTask) -> ThreadTaskDto {
    ThreadTaskDto {
        id: task.id,
        session_id: task.session_id,
        position: task.position,
        title: task.title,
        status: to_status_dto(task.status),
        notes: task.notes,
        created_at: task.created_at,
        updated_at: task.updated_at,
    }
}

pub(super) async fn list_thread_tasks(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
) -> Result<Json<ThreadTaskListResponse>, AppError> {
    let session_manager = open_session_manager(&state)?;
    ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
    let tasks = ThreadTaskStore::new(session_manager.db())
        .list(&session_id)?
        .into_iter()
        .map(to_dto)
        .collect();
    Ok(Json(ThreadTaskListResponse { session_id, tasks }))
}

pub(super) async fn create_thread_task(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
    Json(req): Json<CreateThreadTaskRequest>,
) -> Result<(StatusCode, Json<ThreadTaskDto>), AppError> {
    let (task, snapshot) = {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
        let store = ThreadTaskStore::new(session_manager.db());
        let task = store
            .create(
                &session_id,
                CreateThreadTaskInput {
                    title: req.title,
                    status: req.status.map(from_status_dto).unwrap_or_default(),
                    position: req.position,
                    notes: req.notes,
                },
            )
            .map_err(|err| AppError::BadRequest(err.to_string()))?;
        let snapshot = store
            .list(&session_id)
            .ok()
            .map(|list| list.into_iter().map(to_dto).collect::<Vec<_>>());
        (task, snapshot)
    };
    if let Some(tasks) = snapshot {
        state
            .sync_hub
            .emit_tasks_updated(
                &session_id,
                user.as_ref().and_then(|u| u.0.user_id.clone()),
                tasks,
            )
            .await;
    }
    Ok((StatusCode::CREATED, Json(to_dto(task))))
}

pub(super) async fn replace_thread_tasks(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
    Json(req): Json<ReplaceThreadTasksRequest>,
) -> Result<Json<ThreadTaskListResponse>, AppError> {
    let tasks: Vec<ThreadTaskDto> = {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
        let inputs = req
            .tasks
            .into_iter()
            .map(|item| CreateThreadTaskInput {
                title: item.title,
                status: item.status.map(from_status_dto).unwrap_or_default(),
                position: item.position,
                notes: item.notes,
            })
            .collect();
        ThreadTaskStore::new(session_manager.db())
            .replace_all(&session_id, inputs)
            .map_err(|err| AppError::BadRequest(err.to_string()))?
            .into_iter()
            .map(to_dto)
            .collect()
    };
    state
        .sync_hub
        .emit_tasks_updated(
            &session_id,
            user.as_ref().and_then(|u| u.0.user_id.clone()),
            tasks.clone(),
        )
        .await;
    Ok(Json(ThreadTaskListResponse { session_id, tasks }))
}

pub(super) async fn update_thread_task(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path((session_id, task_id)): Path<(String, String)>,
    Json(req): Json<UpdateThreadTaskRequest>,
) -> Result<Json<ThreadTaskDto>, AppError> {
    let (task, snapshot) = {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
        let store = ThreadTaskStore::new(session_manager.db());
        let task = store
            .update(
                &session_id,
                &task_id,
                UpdateThreadTaskInput {
                    title: req.title,
                    status: req.status.map(from_status_dto),
                    position: req.position,
                    notes: req.notes,
                },
            )
            .map_err(|err| AppError::BadRequest(err.to_string()))?
            .ok_or_else(|| AppError::NotFound(format!("Thread task {task_id} not found")))?;
        let snapshot = store
            .list(&session_id)
            .ok()
            .map(|list| list.into_iter().map(to_dto).collect::<Vec<_>>());
        (task, snapshot)
    };
    if let Some(tasks) = snapshot {
        state
            .sync_hub
            .emit_tasks_updated(
                &session_id,
                user.as_ref().and_then(|u| u.0.user_id.clone()),
                tasks,
            )
            .await;
    }
    Ok(Json(to_dto(task)))
}

pub(super) async fn delete_thread_task(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path((session_id, task_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let snapshot = {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
        let store = ThreadTaskStore::new(session_manager.db());
        let deleted = store.delete(&session_id, &task_id)?;
        if !deleted {
            return Err(AppError::NotFound(format!(
                "Thread task {task_id} not found"
            )));
        }
        store
            .list(&session_id)
            .ok()
            .map(|list| list.into_iter().map(to_dto).collect::<Vec<_>>())
    };
    if let Some(tasks) = snapshot {
        state
            .sync_hub
            .emit_tasks_updated(
                &session_id,
                user.as_ref().and_then(|u| u.0.user_id.clone()),
                tasks,
            )
            .await;
    }
    Ok(StatusCode::NO_CONTENT)
}
