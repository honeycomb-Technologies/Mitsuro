//! Durable follow-ups. Only the admission path creates scoped envelopes; legacy
//! queue payloads (even JSON resembling this envelope) have unprefixed IDs.
use std::{path::PathBuf, time::Duration};

use mitsuro_core::storage::{QueuedInputStatus, QueuedInputStore, SessionInfo};
use serde::{Deserialize, Serialize};

use super::*;
use crate::routes::session_access::{current_user_home_dir, request_workspace_scope};
use crate::utils::workspace::{resolve_optional_workspace_path, resolve_session_working_dir};

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct FollowUp {
    pub(crate) content: String,
    owner: Option<String>,
    home: Option<PathBuf>,
    server_root: PathBuf,
    allowed_root: PathBuf,
    working_dir: PathBuf,
    project_dir: Option<PathBuf>,
    session_type: SessionType,
    permission_mode: PermissionMode,
    work_mode: WorkMode,
}

impl FollowUp {
    pub(crate) fn capture(
        state: &AppState,
        user: Option<&CurrentUser>,
        session: &SessionInfo,
        content: &serde_json::Value,
    ) -> Result<Self, AppError> {
        let text = content
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 256 * 1024)
            .ok_or_else(|| {
                AppError::BadRequest("Follow-up must be nonempty text of at most 256 KiB".into())
            })?;
        if session.session_type == SessionType::Hive || session.archived_at.is_some() {
            return Err(AppError::Conflict(
                "Follow-ups require an active Chat or Code session".into(),
            ));
        }
        let scope = request_workspace_scope(state, user);
        let canonical = |p: PathBuf| {
            p.canonicalize()
                .map_err(|_| AppError::BadRequest("Follow-up workspace must exist".into()))
        };
        let working_dir = resolve_session_working_dir(
            session.working_dir.as_deref(),
            &scope.base_dir,
            &scope.allowed_root,
        )?;
        let project_dir = resolve_optional_workspace_path(
            session.project_dir.as_deref(),
            &scope.base_dir,
            &scope.allowed_root,
        )?;
        Ok(Self {
            content: text.to_owned(),
            owner: current_user_id(user).map(str::to_owned),
            home: current_user_home_dir(user).map(ToOwned::to_owned),
            server_root: canonical(state.working_dir.as_ref().clone())?,
            allowed_root: canonical(scope.allowed_root)?,
            working_dir: canonical(working_dir)?,
            project_dir: project_dir.map(PathBuf::from).map(canonical).transpose()?,
            session_type: session.session_type,
            permission_mode: session.permission_mode,
            work_mode: session.work_mode,
        })
    }
}

/// Retain this handle for the lifetime of the HTTP listener, not the router
/// constructor (which is also used by isolated evaluations and tests).
pub(crate) struct Worker(tokio::task::JoinHandle<()>);
impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn start(state: AppState) -> Worker {
    Worker(tokio::spawn(async move {
        let mut cursor = String::new();
        loop {
            let page = state
                .db_pool
                .get()
                .and_then(|db| QueuedInputStore::new(&db).pending_sessions(&cursor));
            match page {
                Ok(sessions) => {
                    let more = sessions.len() == 64;
                    for id in sessions {
                        if let Err(error) = dispatch_one(&state, &id).await {
                            tracing::warn!(session_id=%id, ?error, "Follow-up dispatch deferred");
                        }
                        cursor = id;
                    }
                    if !more {
                        cursor.clear();
                    }
                }
                Err(error) => tracing::warn!(%error, "Cannot scan follow-up queue"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }))
}

async fn dispatch_one(state: &AppState, id: &str) -> Result<(), AppError> {
    let Some(guard) = state.try_lock_session(id).await else {
        return Ok(());
    };
    let manager = SessionManager::new(Database::new(&state.db_path)?);
    let Some(item) = QueuedInputStore::new(manager.db()).head(id)? else {
        return Ok(());
    };
    if item.status != QueuedInputStatus::Queued || !item.id.starts_with("scoped-v1:") {
        return Ok(());
    }
    let saved: FollowUp = serde_json::from_value(item.content)?;
    let user = CurrentUser(AuthenticatedUser {
        user_id: saved.owner.clone(),
        home_dir: saved.home.clone(),
    });
    let session = load_owned_session(&manager, id, Some(&user))?;
    if session.agent_state != "idle" || manager.load_recovery_state(id)?.is_some() {
        return Ok(());
    }
    let content = serde_json::Value::String(saved.content.clone());
    if saved != FollowUp::capture(state, Some(&user), &session, &content)? {
        return Err(AppError::Conflict(
            "Follow-up scope or session policy changed; cancel and resubmit".into(),
        ));
    }
    let mut ctx = setup_chat_session_with_guard(
        state,
        Some(&user),
        id,
        RequestedModel::Unspecified,
        crate::types::ThinkingLevel::Off,
        false,
        false,
        Some(guard),
    )
    .await?;
    if ctx.session_type == SessionType::Code && should_suppress_code_tools(&saved.content, false) {
        ctx.options.tools = None;
        ctx.options.parallel_tool_calls = Some(false);
        ctx.options.codex_parallel_tool_calls = false;
    }
    let body = build_user_content(&saved.content, &[])?;
    let body_value = serde_json::to_value(&body)?;
    if !QueuedInputStore::new(ctx.session_manager.db()).begin_dispatch(
        id,
        &item.id,
        &serde_json::to_string(&body)?,
    )? {
        return Ok(());
    }
    ctx.conversation.push(ModelMessage {
        role: Role::User,
        content: body,
    });
    let remaining_items = QueuedInputStore::new(ctx.session_manager.db())
        .list_active(id)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| mitsuro_protocol::QueuedInputDto {
            id: entry.id.clone(),
            session_id: entry.session_id,
            client_turn_id: entry.client_turn_id,
            content: if entry.id.starts_with("scoped-v1:") {
                entry.content.get("content").cloned().unwrap_or_default()
            } else {
                entry.content
            },
            status: match entry.status {
                QueuedInputStatus::Queued => mitsuro_protocol::QueuedInputStatusDto::Queued,
                QueuedInputStatus::Processing => mitsuro_protocol::QueuedInputStatusDto::Processing,
                QueuedInputStatus::Completed => mitsuro_protocol::QueuedInputStatusDto::Completed,
                QueuedInputStatus::Cancelled => mitsuro_protocol::QueuedInputStatusDto::Cancelled,
            },
            created_at: entry.created_at,
            updated_at: entry.updated_at,
        })
        .collect();
    state
        .sync_hub
        .emit_queue_updated(id, saved.owner.clone(), remaining_items)
        .await;
    state
        .sync_hub
        .emit_user_message_added(
            id,
            saved.owner.clone(),
            None,
            Some("queue".to_string()),
            body_value,
        )
        .await;
    let work = ctx.work_mode;
    let permission = ctx.permission_mode;
    super::stream::start_follow_up(state, ctx, work, permission, item.id).await
}
