use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};

use mitsuro_core::agent::LoopInput;

use super::{load_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::SimpleOkResponse;
use crate::AppState;

pub(super) async fn cancel_session(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<SimpleOkResponse>, AppError> {
    let manager = open_session_manager(&state)?;
    let session = load_owned_session(&manager, &session_id, user.as_ref())?;

    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &session_id,
        session.session_type,
        &headers,
    )
    .await?;

    // Cancel any running child agents owned by this parent session as well as
    // signalling any active foreground loop.
    state
        .tool_registry
        .child_agent_registry()
        .cancel_for_parent(&session_id);

    let sender = state.session_inputs.read().await.get(&session_id).cloned();
    if let Some(sender) = sender {
        sender.send(LoopInput::Cancel).map_err(|_| {
            AppError::Conflict(format!(
                "Session {session_id} is no longer accepting cancellation"
            ))
        })?;
    }

    Ok(Json(SimpleOkResponse { ok: true }))
}
