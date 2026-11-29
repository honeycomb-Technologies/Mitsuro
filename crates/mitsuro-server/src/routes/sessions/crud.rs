use std::path::Path as StdPath;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;

use mitsuro_core::ai::models::{ModelKey, ModelLookupError, ModelMetadata};
use mitsuro_core::storage::{SessionType, WorkspaceMode};

use super::{current_user_id, load_owned_session, open_session_manager, request_workspace_scope};
use crate::ai_bootstrap::{persist_current_model_key_selection, persist_current_model_selection};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::{
    CreateSessionRequest, MessageResponse, SessionResponse, SessionWithMessagesResponse,
    UpdateSessionRequest,
};
use crate::utils::text::trimmed_nonempty;
use crate::utils::workspace::{
    normalize_resolved_requested_workspace, resolve_optional_workspace_path, NormalizedWorkspace,
    WorkspaceNormalizationPolicy,
};
use crate::AppState;

/// Query params for listing sessions
#[derive(Debug, Deserialize)]
pub(super) struct ListSessionsQuery {
    /// Filter sessions by working directory
    pub working_dir: Option<String>,
    /// Include reversibly archived sessions for management surfaces.
    #[serde(default)]
    pub include_archived: bool,
}

/// Query params for retrieving a session with messages (pagination)
#[derive(Debug, Deserialize)]
pub(super) struct GetSessionQuery {
    /// Maximum number of messages to return
    pub limit: Option<usize>,
    /// Number of messages to skip (from the beginning)
    pub offset: Option<usize>,
}

struct RequestedModelSelection {
    model_id: Option<String>,
    metadata: Option<ModelMetadata>,
}

impl RequestedModelSelection {
    fn key(&self) -> Option<ModelKey> {
        self.metadata.as_ref().map(ModelMetadata::key)
    }

    fn catalog_revision(&self) -> Option<&str> {
        self.metadata
            .as_ref()
            .and_then(|metadata| metadata.catalog_revision.as_deref())
    }
}

async fn resolve_requested_model_selection(
    state: &AppState,
    model: Option<&str>,
    key: Option<&ModelKey>,
) -> Result<RequestedModelSelection, AppError> {
    let normalized = trimmed_nonempty(model);
    if let Some(key) = key {
        if model.is_some() && normalized.is_none() {
            return Err(AppError::BadRequest(
                "model_key cannot be combined with an empty model override".to_string(),
            ));
        }
        if normalized.is_some_and(|model| model != key.model_id.as_str()) {
            return Err(AppError::BadRequest(format!(
                "Model '{}' does not match provider-aware key '{}'",
                normalized.unwrap_or_default(),
                key.model_id
            )));
        }
        let metadata = state
            .model_registry
            .get_model_by_key(key)
            .await
            .ok_or_else(|| AppError::BadRequest(format!("Model key {key:?} is not available")))?;
        return Ok(RequestedModelSelection {
            model_id: Some(key.model_id.clone()),
            metadata: Some(metadata),
        });
    }

    let Some(model_id) = normalized else {
        return Ok(RequestedModelSelection {
            model_id: None,
            metadata: None,
        });
    };
    match state.model_registry.resolve_legacy_key(model_id).await {
        Ok(key) => Ok(RequestedModelSelection {
            model_id: Some(model_id.to_string()),
            metadata: state.model_registry.get_model_by_key(&key).await,
        }),
        // Preserve compatibility with custom legacy slugs that rely on an
        // explicit MITSURO_PROVIDER at execution time.
        Err(ModelLookupError::NotFound { .. }) => Ok(RequestedModelSelection {
            model_id: Some(model_id.to_string()),
            metadata: None,
        }),
        Err(ModelLookupError::Ambiguous {
            model_id,
            candidates,
        }) => Err(AppError::BadRequest(format!(
            "Model '{model_id}' is ambiguous; submit one of these provider-aware keys: {candidates:?}"
        ))),
    }
}

/// List all sessions, optionally filtered by working directory
pub(super) async fn list_sessions(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<Vec<SessionResponse>>, AppError> {
    let session_manager = open_session_manager(&state)?;
    let workspace_scope = request_workspace_scope(&state, user.as_ref());
    let working_dir_filter = resolve_optional_workspace_path(
        query.working_dir.as_deref(),
        &workspace_scope.base_dir,
        &workspace_scope.allowed_root,
    )?;

    let user_id = user.as_ref().and_then(|u| u.0.user_id.as_deref());
    let sessions = if query.include_archived {
        session_manager
            .list_sessions_for_user_including_archived(working_dir_filter.as_deref(), user_id)?
    } else {
        session_manager.list_sessions_for_user(working_dir_filter.as_deref(), user_id)?
    };
    let response: Vec<SessionResponse> = sessions.into_iter().map(SessionResponse::from).collect();

    Ok(Json(response))
}

/// List all directories that have sessions
pub(super) async fn list_directories(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
) -> Result<Json<Vec<String>>, AppError> {
    let session_manager = open_session_manager(&state)?;

    let user_id = user.as_ref().and_then(|u| u.0.user_id.as_deref());
    let directories = session_manager.list_session_directories_for_user(user_id)?;

    Ok(Json(directories))
}

/// Create a new session
pub(super) async fn create_session(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<SessionResponse>), AppError> {
    let session_type = req.session_type.unwrap_or(SessionType::Code);
    if session_type == SessionType::Hive {
        return Err(AppError::Conflict(
            "Hive sessions must be created through POST /hive/dispatch so the background service owns the durable controller".into(),
        ));
    }
    let session_manager = open_session_manager(&state)?;
    let workspace_scope = request_workspace_scope(&state, user.as_ref());

    // Prefer an explicit placeholder so list/search UIs never depend on every
    // client synthesizing titles for empty strings.
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("New Session");
    let requested_model =
        resolve_requested_model_selection(&state, req.model.as_deref(), req.model_key.as_ref())
            .await?;
    let workspace = normalize_resolved_requested_workspace(
        req.working_dir.as_deref(),
        req.project_dir.as_deref(),
        req.workspace_mode,
        WorkspaceNormalizationPolicy {
            default_mode_without_paths: WorkspaceMode::Neutral,
            selected_fallback_dir: None,
        },
        &workspace_scope.base_dir,
        &workspace_scope.allowed_root,
    )?;
    validate_workspace_payload(
        &workspace,
        trimmed_nonempty(req.project_dir.as_deref())
            .or(trimmed_nonempty(req.working_dir.as_deref())),
    )?;
    let target_branch = req
        .target_branch
        .as_deref()
        .map(str::trim)
        .filter(|branch| !branch.is_empty());
    let session_id = session_manager.create_session_for_user_with_config_and_permission(
        title,
        requested_model.model_id.as_deref(),
        workspace.working_dir.as_deref(),
        workspace.project_dir.as_deref(),
        workspace.workspace_mode,
        current_user_id(user.as_ref()),
        target_branch,
        session_type,
        req.permission_mode.unwrap_or_default(),
    )?;

    if let Some(key) = requested_model.key() {
        session_manager.update_session_model_selection(
            &session_id,
            Some(&key),
            requested_model.catalog_revision(),
        )?;
    }

    if let Some(key) = requested_model.key() {
        persist_current_model_key_selection(
            &state.model_registry,
            state.db_path.as_ref().as_path(),
            current_user_id(user.as_ref()),
            &key,
        )
        .await?;
    } else if let Some(model) = requested_model.model_id.as_deref() {
        persist_current_model_selection(
            &state.model_registry,
            state.db_path.as_ref().as_path(),
            current_user_id(user.as_ref()),
            model,
        )
        .await?;
    }

    let session = session_manager
        .get_session(&session_id)?
        .ok_or_else(|| AppError::Internal("Failed to fetch created session".to_string()))?;

    let owner_user_id = current_user_id(user.as_ref()).map(ToOwned::to_owned);
    state.sync_hub.emit_session_created(
        owner_user_id,
        crate::sync_hub::session_info_to_sync_summary(&session, false),
    );

    Ok((StatusCode::CREATED, Json(SessionResponse::from(session))))
}

/// Get a session with its messages, with optional pagination
pub(super) async fn get_session(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
    Query(query): Query<GetSessionQuery>,
) -> Result<Json<SessionWithMessagesResponse>, AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &id, user.as_ref())?;

    let raw_messages = session_manager.load_session_messages(&id)?;
    let offset = query.offset.unwrap_or(0);
    const MAX_MESSAGE_LIMIT: usize = 10_000;
    let limit = query
        .limit
        .unwrap_or(MAX_MESSAGE_LIMIT)
        .min(MAX_MESSAGE_LIMIT);

    let messages: Vec<MessageResponse> = raw_messages
        .into_iter()
        .skip(offset)
        .take(limit)
        .filter_map(
            |(role, content_json)| match serde_json::from_str(&content_json) {
                Ok(content) => Some(MessageResponse { role, content }),
                Err(e) => {
                    tracing::warn!("Failed to parse message content for role '{}': {}", role, e);
                    None
                }
            },
        )
        .collect();

    Ok(Json(SessionWithMessagesResponse {
        session: SessionResponse::from(session),
        messages,
    }))
}

/// Update a session's title and workspace settings.
pub(super) async fn update_session(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
    Json(req): Json<UpdateSessionRequest>,
) -> Result<Json<SessionResponse>, AppError> {
    let session_manager = open_session_manager(&state)?;
    let session = load_owned_session(&session_manager, &id, user.as_ref())?;
    let updates_hive_owned_metadata = req.title.is_some()
        || req.working_dir.is_some()
        || req.project_dir.is_some()
        || req.workspace_mode.is_some()
        || req.mode.is_some()
        || req.model.is_some()
        || req.model_key.is_some()
        || req.target_branch.is_some()
        || req.permission_mode.is_some();
    if session.session_type == SessionType::Hive && updates_hive_owned_metadata {
        return Err(AppError::Conflict(
            "Hive runtime metadata is background-service-owned; only pin and archive organization may be changed through /sessions".into(),
        ));
    }
    let workspace_scope = request_workspace_scope(&state, user.as_ref());

    if req.title.is_none()
        && req.working_dir.is_none()
        && req.project_dir.is_none()
        && req.workspace_mode.is_none()
        && req.mode.is_none()
        && req.model.is_none()
        && req.model_key.is_none()
        && req.target_branch.is_none()
        && req.permission_mode.is_none()
        && req.pinned.is_none()
        && req.archived.is_none()
    {
        return Err(AppError::BadRequest(
            "At least one of title, working_dir, project_dir, workspace_mode, mode, model, model_key, target_branch, permission_mode, pinned, or archived must be provided".to_string(),
        ));
    }

    let requested_model = if req.model.is_some() || req.model_key.is_some() {
        Some(
            resolve_requested_model_selection(&state, req.model.as_deref(), req.model_key.as_ref())
                .await?,
        )
    } else {
        None
    };

    if let Some(title) = req.title.as_deref() {
        session_manager.update_session_title(&id, title)?;
    }

    let workspace_update = resolve_workspace_update(
        &req,
        &workspace_scope.base_dir,
        &workspace_scope.allowed_root,
    )?;

    if workspace_update.is_none() {
        let working_dir = resolve_optional_workspace_path(
            req.working_dir.as_deref(),
            &workspace_scope.base_dir,
            &workspace_scope.allowed_root,
        )?;
        if req.working_dir.is_some() {
            session_manager.update_session_working_dir(&id, working_dir.as_deref())?;
        }
    }

    if let Some(workspace) = workspace_update {
        session_manager.update_session_workspace(
            &id,
            workspace.project_dir.as_deref(),
            workspace.workspace_mode,
        )?;
    }

    if let Some(mode) = req.mode {
        session_manager.update_session_work_mode(&id, mode)?;
    }

    if let Some(selection) = requested_model.as_ref() {
        if let Some(key) = selection.key() {
            session_manager.update_session_model_selection(
                &id,
                Some(&key),
                selection.catalog_revision(),
            )?;
            persist_current_model_key_selection(
                &state.model_registry,
                state.db_path.as_ref().as_path(),
                current_user_id(user.as_ref()),
                &key,
            )
            .await?;
        } else {
            session_manager.update_session_model(&id, selection.model_id.as_deref())?;
        }
        if selection.key().is_none() {
            if let Some(model) = selection.model_id.as_deref() {
                persist_current_model_selection(
                    &state.model_registry,
                    state.db_path.as_ref().as_path(),
                    current_user_id(user.as_ref()),
                    model,
                )
                .await?;
            }
        }
    }

    if let Some(target_branch) = req.target_branch.as_ref() {
        let normalized = target_branch
            .as_deref()
            .and_then(|target_branch| trimmed_nonempty(Some(target_branch)));
        session_manager.update_session_target_branch(&id, normalized)?;
    }

    if let Some(permission_mode) = req.permission_mode {
        session_manager.update_session_permission_mode(&id, permission_mode)?;
    }

    if let Some(pinned) = req.pinned {
        session_manager.update_session_pinned(&id, pinned)?;
    }

    if let Some(archived) = req.archived {
        session_manager.update_session_archived(&id, archived)?;
    }

    let session = session_manager
        .get_session(&id)?
        .ok_or_else(|| AppError::Internal("Failed to fetch updated session".to_string()))?;

    if !session_manager
        .is_delegated_child_session(&id)
        .unwrap_or(false)
    {
        let owner_user_id = current_user_id(user.as_ref()).map(ToOwned::to_owned);
        let has_draft = state
            .sync_hub
            .has_non_empty_draft(&state.db_pool, &id, owner_user_id.as_deref())
            .await;
        state.sync_hub.emit_session_updated(
            owner_user_id,
            crate::sync_hub::session_info_to_sync_summary(&session, has_draft),
        );
    }

    Ok(Json(SessionResponse::from(session)))
}

/// Delete a session
pub(super) async fn delete_session(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let session_manager = open_session_manager(&state)?;
    let _session = load_owned_session(&session_manager, &id, user.as_ref())?;

    session_manager.delete_session(&id)?;

    let mut locks = state.session_locks.write().await;
    locks.remove(&id);
    drop(locks);

    state.sync_hub.remove_cached_draft(&id).await;
    state
        .sync_hub
        .emit_session_deleted(current_user_id(user.as_ref()).map(ToOwned::to_owned), id);

    Ok(StatusCode::NO_CONTENT)
}

fn resolve_workspace_update(
    req: &UpdateSessionRequest,
    workspace_base: &StdPath,
    allowed_root: &StdPath,
) -> Result<Option<NormalizedWorkspace>, AppError> {
    if req.project_dir.is_none() && req.workspace_mode.is_none() {
        return Ok(None);
    }

    let project_hint = trimmed_nonempty(req.project_dir.as_deref())
        .or(trimmed_nonempty(req.working_dir.as_deref()));
    let workspace = normalize_resolved_requested_workspace(
        req.working_dir.as_deref(),
        req.project_dir.as_deref(),
        req.workspace_mode,
        WorkspaceNormalizationPolicy {
            default_mode_without_paths: WorkspaceMode::Neutral,
            selected_fallback_dir: None,
        },
        workspace_base,
        allowed_root,
    )?;

    validate_workspace_payload(&workspace, project_hint)?;
    Ok(Some(workspace))
}

fn validate_workspace_payload(
    workspace: &NormalizedWorkspace,
    project_hint: Option<&str>,
) -> Result<(), AppError> {
    match workspace.workspace_mode {
        WorkspaceMode::Neutral if project_hint.is_some() => Err(AppError::BadRequest(
            "workspace mode 'neutral' cannot include a project_dir".to_string(),
        )),
        WorkspaceMode::Selected | WorkspaceMode::Created if workspace.project_dir.is_none() => {
            Err(AppError::BadRequest(
                "workspace modes 'selected' and 'created' require a project_dir".to_string(),
            ))
        }
        _ => Ok(()),
    }
}
