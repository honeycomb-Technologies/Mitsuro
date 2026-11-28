//! Conversation tree inspection and branching endpoints (`/api/sessions/:id/tree`).

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use mitsuro_core::storage::{BranchSwitchResult, SessionTree};

use super::{ensure_owned_session, load_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub(super) struct SwitchBranchRequest {
    target_message_id: i64,
    #[serde(default)]
    summarize_abandoned: bool,
    #[serde(default)]
    branch_summary: Option<String>,
}

pub(super) async fn get_session_tree(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
) -> Result<Json<SessionTree>, AppError> {
    let session_manager = open_session_manager(&state)?;
    ensure_owned_session(&session_manager, &session_id, user.as_ref())?;
    let tree = session_manager.load_session_tree(&session_id)?;
    Ok(Json(tree))
}

pub(super) async fn switch_session_branch(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(req): Json<SwitchBranchRequest>,
) -> Result<Json<BranchSwitchResult>, AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &session_id, user.as_ref())?;
    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &session_id,
        session.session_type,
        &headers,
    )
    .await?;

    let _guard = state.try_lock_session(&session_id).await.ok_or_else(|| {
        AppError::Conflict("Cannot switch branches while an agent run is active".into())
    })?;

    let summary = match req.branch_summary.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => Some(text.to_string()),
        _ if req.summarize_abandoned => {
            session_manager.summarize_abandoned_branch(&session_id, req.target_message_id)?
        }
        _ => None,
    };

    let result = session_manager
        .switch_session_branch(&session_id, req.target_message_id, summary.as_deref())
        .map_err(|err| AppError::BadRequest(err.to_string()))?;

    mitsuro_core::ai::client::cancel_session_cache_keepalive(&session_id);
    Ok(Json(result))
}
