//! Hive dispatch and session management endpoints

#[cfg(test)]
use std::path::PathBuf;

use axum::{
    http::HeaderMap,
    routing::{delete, get, post, put},
    Router,
};
use serde::Serialize;

use mitsuro_core::ai::models::{ModelKey as CoreModelKey, ModelLookupError};
#[cfg(test)]
use mitsuro_core::paths as core_paths;
use mitsuro_core::storage::Database;
use mitsuro_core::SessionManager;
use mitsuro_hive_protocol::ModelKey as ProtocolModelKey;

#[cfg(test)]
use super::session_access::current_user_home_dir;
#[cfg(test)]
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::AppState;

mod attention;
mod capabilities;
mod control_plane;
mod current;
mod governor;
mod groups;
mod home;
mod learning;
mod sessions;
mod worker_goals;
mod workers;

pub fn router() -> Router<AppState> {
    let main_route = get(sessions::main_session).post(sessions::main_session);
    let status_route = get(sessions::session_status);

    Router::new()
        .route("/capabilities", get(capabilities::capabilities))
        .route("/dispatch", post(sessions::dispatch))
        .route("/main", main_route)
        .route("/home", get(home::home))
        .route("/home/bootstrap", post(home::bootstrap_home))
        .route("/home/:kind", put(home::update_home_document))
        .route("/home/crew/:slug/:kind", put(home::update_crew_document))
        .route("/crew", get(home::crew))
        .route("/channels", get(home::channels))
        // Every public wire identity is assistant-first. Keep the explicit
        // introductions path as a compatibility alias to the same handler.
        .route(
            "/workers",
            get(workers::list_workers).post(workers::create_worker_introduction),
        )
        .route(
            "/workers/introductions",
            post(workers::create_worker_introduction),
        )
        .route(
            "/workers/by-session/:session_id",
            get(workers::get_worker_by_session),
        )
        .route(
            "/workers/:id",
            get(workers::get_worker)
                .patch(workers::update_worker)
                .delete(workers::archive_worker),
        )
        .route("/workers/:id/pause", post(workers::pause_worker))
        .route("/workers/:id/resume", post(workers::resume_worker))
        .route("/workers/:id/governor", get(governor::get_worker_governor))
        .route(
            "/workers/:id/governor/recovery",
            post(governor::grant_worker_governor_recovery),
        )
        .route(
            "/workers/:id/workflow",
            get(worker_goals::get_worker_goal).post(worker_goals::create_worker_goal),
        )
        .route(
            "/workers/:id/workflow/approve",
            post(worker_goals::approve_worker_goal),
        )
        .route(
            "/workers/:id/workflow/activate",
            post(worker_goals::activate_worker_goal),
        )
        .route(
            "/workers/:id/workflow/pause",
            post(worker_goals::pause_worker_goal),
        )
        .route(
            "/workers/:id/workflow/cancel",
            post(worker_goals::cancel_worker_goal),
        )
        .route(
            "/workers/:id/workflow/acceptance",
            post(worker_goals::resolve_worker_goal_acceptance),
        )
        .route(
            "/workers/:id/workspace",
            put(worker_goals::set_worker_goal_workspace),
        )
        .route(
            "/workers/:id/introduction/retry",
            post(workers::retry_worker_introduction),
        )
        .route(
            "/workers/:id/introduction/skip",
            post(workers::skip_worker_introduction),
        )
        .route(
            "/workers/:id/introduction/confirm",
            post(workers::confirm_worker_introduction),
        )
        .route(
            "/workers/:id/introduction/keep-talking",
            post(workers::keep_talking_worker_introduction),
        )
        .route("/workers/:id/dm", post(workers::ensure_worker_dm))
        .route(
            "/workers/:id/deliveries",
            get(workers::list_worker_deliveries),
        )
        .route(
            "/groups",
            get(groups::list_groups).post(groups::create_group),
        )
        .route(
            "/groups/:id",
            get(groups::get_group)
                .patch(groups::update_group)
                .delete(groups::archive_group),
        )
        .route(
            "/groups/:id/messages",
            get(groups::list_group_messages).post(groups::send_group_message),
        )
        .route("/groups/:id/turns/:turn_id", get(groups::get_group_turn))
        .route("/groups/:id/stop", post(groups::stop_group))
        .route("/groups/:id/events", get(groups::observe_group))
        .route("/current", get(current::current))
        .route("/attention", get(attention::attention))
        .route("/attention/:id/read", post(attention::set_attention_read))
        .route(
            "/attention/:id/clear",
            post(attention::set_attention_cleared),
        )
        .route("/learning-candidates", get(learning::list_candidates))
        .route(
            "/learning-candidates/:id/accept",
            post(learning::accept_candidate),
        )
        .route(
            "/learning-candidates/:id/reject",
            post(learning::reject_candidate),
        )
        .route("/daemon/recover", post(sessions::recover_daemon))
        .route("/schedules", get(control_plane::list_global_schedules))
        .route("/sessions", get(sessions::list_sessions))
        .route("/sessions/:id/status", status_route)
        .route(
            "/sessions/:id/schedules",
            get(control_plane::list_schedules).post(control_plane::create_schedule),
        )
        .route(
            "/sessions/:id/schedules/:schedule_id",
            get(control_plane::get_schedule)
                .put(control_plane::replace_schedule)
                .delete(control_plane::cancel_schedule),
        )
        .route(
            "/sessions/:id/schedules/:schedule_id/pause",
            post(control_plane::pause_schedule),
        )
        .route(
            "/sessions/:id/schedules/:schedule_id/resume",
            post(control_plane::resume_schedule),
        )
        .route(
            "/sessions/:id/schedules/:schedule_id/occurrences",
            get(control_plane::list_occurrences),
        )
        .route("/sessions/:id/runs", get(control_plane::list_runs))
        .route("/sessions/:id/runs/:run_id", get(control_plane::get_run))
        .route(
            "/sessions/:id/runs/:run_id/attempts",
            get(control_plane::list_attempts),
        )
        .route(
            "/sessions/:id/event-log",
            get(control_plane::list_event_log),
        )
        .route("/sessions/:id/events", get(sessions::observe_events))
        .route("/sessions/:id/message", post(sessions::send_message))
        .route("/sessions/:id/schedule", post(sessions::schedule_session))
        .route("/sessions/:id/priority", post(sessions::set_priority))
        .route("/sessions/:id/crew", post(sessions::set_crew))
        .route("/sessions/:id/pause", post(sessions::pause_session))
        .route("/sessions/:id/resume", post(sessions::resume_session))
        .route("/sessions/:id", delete(sessions::cancel_session))
}

#[derive(Debug, Serialize)]
struct OkResponse {
    ok: bool,
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedHiveModel {
    pub(super) model: String,
    pub(super) key: CoreModelKey,
    pub(super) catalog_revision: Option<String>,
}

impl ResolvedHiveModel {
    pub(super) fn protocol_key(&self) -> Result<ProtocolModelKey, AppError> {
        let value = serde_json::to_value(&self.key)
            .map_err(|error| AppError::Internal(error.to_string()))?;
        serde_json::from_value(value).map_err(|error| AppError::Internal(error.to_string()))
    }
}

/// Resolve every new Hive mutation to one exact provider/auth/transport row.
/// Bare IDs remain a compatibility input, but ambiguity is never settled by
/// provider order or whichever credential happened to refresh first.
pub(super) async fn resolve_hive_model(
    state: &AppState,
    user_id: Option<&str>,
    requested_model: Option<&str>,
    requested_key: Option<&CoreModelKey>,
) -> Result<ResolvedHiveModel, AppError> {
    let requested_model = requested_model
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let (Some(model), Some(key)) = (requested_model, requested_key) {
        if model != key.model_id {
            return Err(AppError::BadRequest(
                "model must match model_key.model_id".to_string(),
            ));
        }
    }

    let key = match requested_key {
        Some(key) => key.clone(),
        None => {
            let model = requested_model.ok_or_else(|| {
                AppError::BadRequest("No model selected. Choose a model and try again.".into())
            })?;
            state
                .model_registry
                .resolve_legacy_key(model)
                .await
                .map_err(|error| match error {
                    ModelLookupError::NotFound { model_id } => {
                        AppError::BadRequest(format!("Model '{model_id}' is not available"))
                    }
                    ModelLookupError::Ambiguous { model_id, .. } => AppError::BadRequest(format!(
                        "Model '{model_id}' is ambiguous; submit an exact model_key"
                    )),
                })?
        }
    };

    let client = state
        .resolve_ai_client_for_key_for_user(&key, user_id)
        .await
        .ok_or_else(|| {
            AppError::BadRequest("The selected model has no usable provider credentials.".into())
        })?;
    let runtime = client.resolved_model();
    Ok(ResolvedHiveModel {
        model: runtime.wire_model_id.clone(),
        key: runtime.key.clone(),
        catalog_revision: runtime.catalog_revision.clone(),
    })
}

fn open_session_manager(state: &AppState) -> Result<SessionManager, AppError> {
    Ok(SessionManager::new(Database::new(&state.db_path)?))
}

const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;

pub(super) fn idempotency_key_from_headers(
    headers: &HeaderMap,
) -> Result<Option<String>, AppError> {
    let Some(value) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .map_err(|_| AppError::BadRequest("Idempotency-Key is not valid ASCII".into()))?;
    if value.trim().is_empty() || value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(AppError::BadRequest(format!(
            "Idempotency-Key must contain 1 to {MAX_IDEMPOTENCY_KEY_BYTES} bytes"
        )));
    }
    if value != value.trim() {
        return Err(AppError::BadRequest(
            "Idempotency-Key must not have surrounding whitespace".into(),
        ));
    }
    Ok(Some(value.to_string()))
}

#[cfg(test)]
fn hive_home_dir_for_user(user: Option<&CurrentUser>) -> PathBuf {
    current_user_home_dir(user)
        .map(core_paths::hive_dir_for_home)
        .unwrap_or_else(core_paths::hive_dir)
}

#[cfg(test)]
mod idempotency_tests {
    use axum::http::{HeaderMap, HeaderValue};

    use super::idempotency_key_from_headers;

    #[test]
    fn idempotency_key_enforces_exact_byte_and_whitespace_bounds() {
        let mut headers = HeaderMap::new();
        let accepted = "a".repeat(256);
        headers.insert(
            "idempotency-key",
            HeaderValue::from_str(&accepted).expect("valid header"),
        );
        assert!(matches!(
            idempotency_key_from_headers(&headers),
            Ok(Some(value)) if value == accepted
        ));

        let too_long = "a".repeat(257);
        headers.insert(
            "idempotency-key",
            HeaderValue::from_str(&too_long).expect("valid header"),
        );
        assert!(idempotency_key_from_headers(&headers).is_err());

        headers.insert(
            "idempotency-key",
            HeaderValue::from_static(" leading-space"),
        );
        assert!(idempotency_key_from_headers(&headers).is_err());
    }
}

#[cfg(test)]
mod tests;
