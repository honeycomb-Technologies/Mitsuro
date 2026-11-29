//! Session management endpoints

mod approvals;
mod cancellation;
mod children;
mod continuity;
mod control;
mod crud;
mod pinch;
mod presence;
mod queue;
mod state;
mod stream;
mod tasks;
mod tree;
mod waits;
mod workflow;

use axum::{
    routing::{delete, get, patch, post},
    Router,
};

use mitsuro_core::SessionManager;

use self::approvals::tool_approval_for_session;
use self::cancellation::cancel_session;
use self::children::list_session_children;
use self::continuity::{
    delete_session_draft, get_session_draft, get_workspace_continuity, put_session_draft,
};
use self::control::{get_session_control, heartbeat_session_control, take_session_control};
use self::crud::{
    create_session, delete_session, get_session, list_directories, list_sessions, update_session,
};
use self::pinch::pinch_session;
use self::presence::{get_session_presence, heartbeat_session_presence, remove_session_presence};
use self::queue::{cancel_queued_input, enqueue_session_input, list_queued_inputs};
pub(crate) use self::state::live_partial_assistant_for_state;
use self::state::{get_session_state, get_session_trace};
use self::stream::observe_agent_stream;
use self::tasks::{
    create_thread_task, delete_thread_task, list_thread_tasks, replace_thread_tasks,
    update_thread_task,
};
use self::tree::{get_session_tree, switch_session_branch};
use self::waits::{
    cancel_session_wait, create_session_wait, fire_session_wait, list_session_waits,
};
use self::workflow::{execute_workflow_command, get_workflow};

use super::session_access::{
    current_user_id, ensure_owned_session, load_agent_state_or_idle, load_owned_session,
    request_workspace_scope,
};
use crate::error::AppError;
use crate::AppState;

/// Build the sessions router
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_sessions).post(create_session))
        .route("/directories", get(list_directories))
        .route("/continuity", get(get_workspace_continuity))
        .route(
            "/:id",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route(
            "/:id/draft",
            get(get_session_draft)
                .put(put_session_draft)
                .delete(delete_session_draft),
        )
        .route("/:id/state", get(get_session_state))
        .route("/:id/children", get(list_session_children))
        .route("/:id/stream", get(observe_agent_stream))
        .route("/:id/workflow", get(get_workflow))
        .route("/:id/workflow/commands", post(execute_workflow_command))
        .route("/:id/trace", get(get_session_trace))
        .route("/:id/cancel", post(cancel_session))
        .route(
            "/:id/control",
            get(get_session_control)
                .post(take_session_control)
                .put(heartbeat_session_control),
        )
        .route(
            "/:id/presence",
            get(get_session_presence).put(heartbeat_session_presence),
        )
        .route("/:id/presence/:client_id", delete(remove_session_presence))
        .route("/:id/pinch", post(pinch_session))
        .route("/:id/tool-approval", post(tool_approval_for_session))
        .route(
            "/:id/queue",
            get(list_queued_inputs).post(enqueue_session_input),
        )
        .route("/:id/queue/:input_id", delete(cancel_queued_input))
        .route(
            "/:id/tasks",
            get(list_thread_tasks)
                .post(create_thread_task)
                .put(replace_thread_tasks),
        )
        .route(
            "/:id/tasks/:task_id",
            patch(update_thread_task).delete(delete_thread_task),
        )
        .route("/:id/tree", get(get_session_tree))
        .route("/:id/tree/switch", post(switch_session_branch))
        .route(
            "/:id/waits",
            get(list_session_waits).post(create_session_wait),
        )
        .route("/:id/waits/:wait_id", delete(cancel_session_wait))
        .route("/:id/waits/:wait_id/fire", post(fire_session_wait))
}

fn open_session_manager(state: &AppState) -> Result<SessionManager, AppError> {
    Ok(SessionManager::new(state.db_pool.get()?.into_inner()))
}
#[cfg(test)]
mod tests;
