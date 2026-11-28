//! Unified durable session waits / alarms endpoints (`/api/sessions/:id/waits`).

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use mitsuro_core::storage::{
    CreateSessionWaitInput, SessionWait, SessionWaitKind, SessionWaitStore,
};

use super::{ensure_owned_session, load_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::AppState;

#[derive(Debug, Default, Deserialize)]
pub(super) struct ListWaitsQuery {
    #[serde(default)]
    pending_only: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct SessionWaitListResponse {
    pub(super) session_id: String,
    pub(super) waits: Vec<SessionWait>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CreateWaitRequest {
    kind: SessionWaitKind,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    wake_at: Option<DateTime<Utc>>,
    #[serde(default)]
    payload: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct FireWaitRequest {
    #[serde(default)]
    payload: Option<Value>,
}

pub(super) async fn list_session_waits(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
    Query(query): Query<ListWaitsQuery>,
) -> Result<Json<SessionWaitListResponse>, AppError> {
    let session_manager = open_session_manager(&state)?;
    ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
    let waits = SessionWaitStore::new(session_manager.db())
        .list_for_session(&session_id, query.pending_only)?;
    Ok(Json(SessionWaitListResponse { session_id, waits }))
}

pub(super) async fn create_session_wait(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(req): Json<CreateWaitRequest>,
) -> Result<(StatusCode, Json<SessionWait>), AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &session_id, user.as_ref())?;
    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &session_id,
        session.session_type,
        &headers,
    )
    .await?;

    let payload_json = req.payload.map(|value| value.to_string());
    let wait = SessionWaitStore::new(session_manager.db())
        .register(CreateSessionWaitInput {
            session_id,
            kind: req.kind,
            target_id: req.target_id,
            wake_at: req.wake_at,
            payload_json,
        })
        .map_err(|err| AppError::BadRequest(err.to_string()))?;

    if wait.kind == SessionWaitKind::Timer {
        state.scheduler.notify_changed();
    }
    Ok((StatusCode::CREATED, Json(wait)))
}

pub(super) async fn cancel_session_wait(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((session_id, wait_id)): Path<(String, String)>,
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

    if SessionWaitStore::new(session_manager.db()).cancel_wait(&session_id, &wait_id)? {
        return Ok(StatusCode::NO_CONTENT);
    }
    Err(AppError::NotFound("Pending session wait not found".into()))
}

pub(super) async fn fire_session_wait(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path((session_id, wait_id)): Path<(String, String)>,
    payload_body: Option<Json<FireWaitRequest>>,
) -> Result<Json<SessionWait>, AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &session_id, user.as_ref())?;
    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &session_id,
        session.session_type,
        &headers,
    )
    .await?;

    let payload_override = payload_body
        .and_then(|Json(req)| req.payload)
        .map(|value| value.to_string());
    let Some(wait) = SessionWaitStore::new(session_manager.db()).fire_wait(
        &session_id,
        &wait_id,
        payload_override.as_deref(),
    )?
    else {
        return Err(AppError::NotFound("Pending session wait not found".into()));
    };

    let state_clone = state.clone();
    let wait_clone = wait.clone();
    tokio::spawn(async move {
        if let Err(error) =
            crate::wait_wake::deliver_session_wait_wake(&state_clone, &wait_clone).await
        {
            tracing::warn!(
                wait_id = %wait_clone.wait_id,
                session_id = %wait_clone.session_id,
                %error,
                "Failed to deliver fired session wait wake"
            );
        }
    });

    Ok(Json(wait))
}
