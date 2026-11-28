//! Server-owned follow-up input queue endpoints (`/api/sessions/:id/queue`).

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use mitsuro_core::storage::{QueuedInput, QueuedInputStatus, QueuedInputStore};
use mitsuro_protocol::{
    EnqueueInputRequest, QueuedInputDto, QueuedInputListResponse, QueuedInputStatusDto,
};

use super::{ensure_owned_session, load_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::routes::chat::queue_dispatch::FollowUp;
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
    headers: HeaderMap,
    Json(req): Json<EnqueueInputRequest>,
) -> Result<(StatusCode, Json<QueuedInputDto>), AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &session_id, user.as_ref())?;
    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &session_id,
        session.session_type,
        &headers,
    )
    .await?;
    let payload = FollowUp::capture(&state, user.as_ref(), &session, &req.content)?;
    let item = QueuedInputStore::new(session_manager.db()).enqueue_scoped(
        &session_id,
        &serde_json::to_value(payload)?,
        req.client_turn_id.as_deref(),
    )?;
    let owner_user_id = user.as_ref().and_then(|u| u.0.user_id.clone());
    let (origin_cid, origin_surf) = crate::sync_hub::extract_client_origin(&headers);
    state
        .sync_hub
        .clear_draft(
            &state.db_pool,
            &session_id,
            Some(&session_id),
            owner_user_id.as_deref(),
            origin_cid.as_deref(),
            origin_surf.as_deref(),
        )
        .await;
    let active_items: Vec<QueuedInputDto> = QueuedInputStore::new(session_manager.db())
        .list_active(&session_id)?
        .into_iter()
        .map(to_dto)
        .collect();
    state
        .sync_hub
        .emit_queue_updated(&session_id, owner_user_id, active_items)
        .await;
    Ok((StatusCode::CREATED, Json(to_dto(item))))
}

pub(super) async fn cancel_queued_input(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((session_id, input_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &session_id, user.as_ref())?;
    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &session_id,
        session.session_type,
        &headers,
    )
    .await?;
    if QueuedInputStore::new(session_manager.db()).cancel(&session_id, &input_id)? {
        let owner_user_id = user.as_ref().and_then(|u| u.0.user_id.clone());
        let active_items: Vec<QueuedInputDto> = QueuedInputStore::new(session_manager.db())
            .list_active(&session_id)?
            .into_iter()
            .map(to_dto)
            .collect();
        state
            .sync_hub
            .emit_queue_updated(&session_id, owner_user_id, active_items)
            .await;
        return Ok(StatusCode::NO_CONTENT);
    }
    let Some(item) = QueuedInputStore::new(session_manager.db()).get(&input_id)? else {
        return Err(AppError::NotFound("Queued input not found".into()));
    };
    if item.session_id != session_id || item.status != QueuedInputStatus::Processing {
        return Err(AppError::NotFound("No active queued input".into()));
    }
    let _guard = state
        .try_lock_session(&session_id)
        .await
        .ok_or_else(|| AppError::Conflict("Follow-up run is still active".into()))?;
    if !QueuedInputStore::new(session_manager.db()).finish_dispatch(
        &session_id,
        &input_id,
        false,
    )? {
        return Err(AppError::Conflict(
            "Follow-up is no longer processing".into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}
