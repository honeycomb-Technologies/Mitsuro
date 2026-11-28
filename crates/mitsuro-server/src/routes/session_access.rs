use std::path::{Path, PathBuf};

use mitsuro_core::storage::{AgentState, SessionInfo};
use mitsuro_core::SessionManager;

use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::utils::workspace::{allowed_root, workspace_base};
use crate::AppState;

pub(super) struct RequestWorkspaceScope {
    pub base_dir: PathBuf,
    pub allowed_root: PathBuf,
}

pub(super) fn current_user_id(user: Option<&CurrentUser>) -> Option<&str> {
    user.and_then(|u| u.0.user_id.as_deref())
}

pub(super) fn current_user_home_dir(user: Option<&CurrentUser>) -> Option<&Path> {
    user.and_then(|u| u.0.home_dir.as_deref())
}

pub(super) fn request_workspace_scope(
    state: &AppState,
    user: Option<&CurrentUser>,
) -> RequestWorkspaceScope {
    let home_dir = current_user_home_dir(user);
    let base_dir = workspace_base(home_dir, state.working_dir.as_ref());
    let allowed_root = allowed_root(home_dir, &base_dir);

    RequestWorkspaceScope {
        base_dir,
        allowed_root,
    }
}

pub(super) fn session_visible_to_user(session: &SessionInfo, user_id: Option<&str>) -> bool {
    // Local single-user sessions are represented by a NULL owner. Treat that
    // as an exact ownership scope, never as a wildcard for authenticated
    // users' sessions.
    session.user_id.as_deref() == user_id
}

pub(super) fn ensure_owned_session(
    session_manager: &SessionManager,
    session_id: &str,
    user: Option<&CurrentUser>,
) -> Result<(), AppError> {
    load_owned_session(session_manager, session_id, user).map(|_| ())
}

pub(crate) fn load_owned_session(
    session_manager: &SessionManager,
    session_id: &str,
    user: Option<&CurrentUser>,
) -> Result<SessionInfo, AppError> {
    let session = session_manager
        .get_session(session_id)?
        .ok_or_else(|| session_not_found(session_id))?;
    if !session_visible_to_user(&session, current_user_id(user)) {
        return Err(session_not_found(session_id));
    }
    if session_manager.is_internal_hive_group_lane(session_id)? {
        // Group lanes are an execution detail, not user-addressable sessions.
        // Returning the same shape as a missing session avoids leaking their
        // identifiers and blocks generic read/update/delete/chat routes.
        return Err(session_not_found(session_id));
    }
    Ok(session)
}

pub(crate) fn load_agent_state_or_idle(
    session_manager: &SessionManager,
    session_id: &str,
) -> Result<AgentState, AppError> {
    Ok(session_manager
        .try_get_agent_state(session_id)?
        .unwrap_or_else(idle_agent_state))
}

fn session_not_found(session_id: &str) -> AppError {
    AppError::NotFound(format!("Session {} not found", session_id))
}

fn idle_agent_state() -> AgentState {
    AgentState {
        state: "idle".to_string(),
        started_at: None,
        last_event_at: None,
    }
}
