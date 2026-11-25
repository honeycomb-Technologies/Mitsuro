//! Server-owned follow-up input queue endpoints (`/api/sessions/:id/queue`).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};

use mitsuro_core::storage::{QueuedInput, QueuedInputStatus, QueuedInputStore};
use mitsuro_protocol::{
    EnqueueInputRequest, QueuedInputDto, QueuedInputListResponse, QueuedInputStatusDto,
};

use super::{ensure_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::AppState;

fn to_status_dto(status: QueuedInputStatus) -> QueuedInputStatusDto {
    match status {
        QueuedInputStatus::Queued => QueuedInputStatusDto::Queued,
        QueuedInputStatus::Processing => QueuedInputStatusDto::Processing,
        QueuedInputStatus::Completed => QueuedInputStatusDto::Completed,
        QueuedInputStatus::Cancelled => QueuedInputStatusDto::Cancelled,
    }
}

fn to_dto(item: QueuedInput) -> QueuedInputDto {
    QueuedInputDto {
        id: item.id,
        session_id: item.session_id,
        client_turn_id: item.client_turn_id,
        content: item.content,
        status: to_status_dto(item.status),
        created_at: item.created_at,
        updated_at: item.updated_at,
    }
}

pub(super) async fn list_queued_inputs(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
) -> Result<Json<QueuedInputListResponse>, AppError> {
    let session_manager = open_session_manager(&state)?;
    ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
    let items = QueuedInputStore::new(session_manager.db())
        .list_active(&session_id)?
        .into_iter()
        .map(to_dto)
        .collect();
    Ok(Json(QueuedInputListResponse { session_id, items }))
}

pub(super) async fn enqueue_session_input(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
    Json(req): Json<EnqueueInputRequest>,
) -> Result<(StatusCode, Json<QueuedInputDto>), AppError> {
    let session_manager = open_session_manager(&state)?;
    ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
    let item = QueuedInputStore::new(session_manager.db())
        .enqueue(&session_id, &req.content, req.client_turn_id.as_deref())
        .map_err(|err| AppError::BadRequest(err.to_string()))?;
    Ok((StatusCode::CREATED, Json(to_dto(item))))
}

pub(super) async fn cancel_queued_input(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path((session_id, input_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let session_manager = open_session_manager(&state)?;
    ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
    let cancelled = QueuedInputStore::new(session_manager.db()).cancel(&session_id, &input_id)?;
    if !cancelled {
        return Err(AppError::NotFound(format!(
            "Queued input {input_id} not found or already processing"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}
