use std::collections::HashSet;
use std::convert::Infallible;
use std::path::PathBuf;

use axum::{
    extract::State,
    http::HeaderMap,
    response::sse::{Event, Sse},
    Json,
};
use serde_json::json;
use tokio_stream::wrappers::ReceiverStream;

use mitsuro_core::agent::plan_handler::parse_plan_confirm_choice;
use mitsuro_core::agent::LoopInput;
use mitsuro_core::ai::types::{Content, ModelMessage, Role};
use mitsuro_core::plan::PlanManager;
use mitsuro_core::storage::{
    Database, PendingInteractionSnapshot, SessionRecoveryState, SessionType, WorkMode,
};
use mitsuro_core::tools::registry::PermissionMode;
use mitsuro_core::SessionManager;

use super::super::session_access::load_owned_session;
use super::content::{build_user_content, validate_content_blocks};
use super::session::{refresh_chat_code_tool_surface, setup_chat_session, RequestedModel};
use super::stream::start_orchestrator_sse;
use super::tools::apply_thinking_config;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::{SteerRequest, ThinkingLevel, ToolApprovalRequest, ToolResultRequest};
use crate::AppState;

/// Releases only the transient continuation execution lease when route setup
/// fails after an answer was durably accepted. The accepted response remains
/// in recovery and can be reclaimed with the same value after retry/restart.
struct ContinuationClaimLease {
    db_path: PathBuf,
    session_id: String,
    interaction_id: String,
    accepted_response: String,
    armed: bool,
}

impl ContinuationClaimLease {
    fn new(
        db_path: PathBuf,
        session_id: &str,
        interaction_id: &str,
        accepted_response: &str,
    ) -> Self {
        Self {
            db_path,
            session_id: session_id.to_string(),
            interaction_id: interaction_id.to_string(),
            accepted_response: accepted_response.to_string(),
            armed: true,
        }
    }

    fn complete<T>(mut self, result: Result<T, AppError>) -> Result<T, AppError> {
        if result.is_ok() {
            self.armed = false;
        }
        result
    }
}

impl Drop for ContinuationClaimLease {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let result = Database::new(&self.db_path).and_then(|db| {
            SessionManager::new(db)
                .yield_awaiting_interaction_claim(
                    &self.session_id,
                    &self.interaction_id,
                    &self.accepted_response,
                )
                .map(|_| ())
        });
        if let Err(error) = result {
            tracing::error!(
                session_id = %self.session_id,
                interaction_id = %self.interaction_id,
                %error,
                "Failed to yield continuation execution lease after route failure"
            );
        }
    }
}

pub(super) async fn steer(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Json(req): Json<SteerRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    validate_content_blocks(&req.content)?;
    if req.message.trim().is_empty() && req.content.is_empty() {
        return Err(AppError::BadRequest(
            "A live steering message cannot be empty".to_string(),
        ));
    }

    let session_manager = SessionManager::new(Database::new(&state.db_path)?);
    let session = load_owned_session(&session_manager, &req.session_id, user.as_ref())?;

    let content = build_user_content(&req.message, &req.content)?;
    let pending_id = uuid::Uuid::new_v4().to_string();

    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &req.session_id,
        session.session_type,
        &headers,
    )
    .await?;

    let sender = state
        .session_inputs
        .read()
        .await
        .get(&req.session_id)
        .cloned()
        .ok_or_else(|| {
            AppError::Conflict(format!(
                "Session {} has no active run to steer",
                req.session_id
            ))
        })?;

    let content_value = serde_json::to_value(&content)?;
    let content_json = serde_json::to_string(&content)?;
    session_manager.queue_pending_steering(&req.session_id, &pending_id, &content_json)?;
    let (origin_client_id, origin_surface) = crate::sync_hub::extract_client_origin(&headers);
    let user_id = user.as_ref().and_then(|u| u.0.user_id.clone());

    state
        .sync_hub
        .clear_draft(
            &state.db_pool,
            &req.session_id,
            Some(&req.session_id),
            user_id.as_deref(),
            origin_client_id.as_deref(),
            origin_surface.as_deref(),
        )
        .await;
    state
        .sync_hub
        .emit_user_message_added(
            &req.session_id,
            user_id,
            origin_client_id,
            origin_surface,
            content_value,
        )
        .await;

    let input = LoopInput::Steer {
        pending_id: Some(pending_id.clone()),
        content,
    };
    let status = if deliver_steering_with_rollover(&state, &req.session_id, sender, input).await {
        "accepted"
    } else {
        // The message is already durable. A subsequent session start promotes
        // it in chronological order even if no replacement run was available.
        "queued"
    };

    Ok(Json(json!({
        "status": status,
        "pending_id": pending_id,
    })))
}

pub(crate) async fn deliver_steering_with_rollover(
    state: &AppState,
    session_id: &str,
    initial_sender: tokio::sync::mpsc::UnboundedSender<LoopInput>,
    input: LoopInput,
) -> bool {
    if initial_sender.send(input.clone()).is_ok() {
        return true;
    }

    // A run can roll over between cloning its sender and delivery. Retry a
    // replacement sender once with the same durable ID; never create another
    // staging row or duplicate canonical history.
    let replacement = state
        .session_inputs
        .read()
        .await
        .get(session_id)
        .cloned()
        .filter(|candidate| !candidate.same_channel(&initial_sender));
    replacement.is_some_and(|replacement| replacement.send(input).is_ok())
}

pub(super) async fn tool_result(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Json(req): Json<ToolResultRequest>,
) -> Result<Sse<ReceiverStream<Result<Event, Infallible>>>, AppError> {
    let session_manager = SessionManager::new(Database::new(&state.db_path)?);
    let session = load_owned_session(&session_manager, &req.session_id, user.as_ref())?;

    crate::control_leases::authorize_code_agent_mutation(
        &state,
        &req.session_id,
        session.session_type,
        &headers,
    )
    .await?;

    let mut ctx = setup_chat_session(
        &state,
        user.as_ref(),
        &req.session_id,
        RequestedModel::Unspecified,
        req.thinking_level,
        req.fast_mode,
        false,
    )
    .await?;

    // Permission mode and exact tool scope are one continuation contract. Load
    // the recovery snapshot once and fail the request if it cannot be read or
    // decoded; treating a recovery error as "no snapshot" would silently
    // resume with an unrestricted tool surface.
    let (recovery_state, pending_interaction) = claim_matching_continuation_recovery_state(
        &ctx.session_manager,
        &ctx.session_id,
        &req.tool_call_id,
        &req.result,
    )?;
    let claim_lease = ContinuationClaimLease::new(
        (*state.db_path).clone(),
        &req.session_id,
        &req.tool_call_id,
        &req.result,
    );
    let permission_mode = continuation_permission_mode(&ctx, req.permission_mode, &recovery_state);
    ctx.execution_tool_allowlist = continuation_execution_tool_allowlist(&recovery_state);
    ctx.session_manager
        .update_session_permission_mode(&req.session_id, permission_mode)?;

    // Plan confirmation is an internal orchestrator event, not a real tool call.
    // Don't add a ToolResult — instead add a user message to resume the conversation.
    if is_plan_confirmation(&pending_interaction) {
        let choice = parse_plan_confirm_choice(&req.result);
        let work_mode = if choice.as_deref() == Some("execute") {
            ctx.session_manager
                .update_session_work_mode(&req.session_id, WorkMode::Build)?;
            refresh_chat_code_tool_surface(&state, &mut ctx, WorkMode::Build, permission_mode)
                .await;
            persist_user_text_once(
                &mut ctx,
                "The plan has been approved. Begin executing the plan, starting with Task 1.1.",
            )?;
            WorkMode::Build
        } else {
            let plan_manager = PlanManager::new((*state.db_path).clone())?;
            plan_manager.abandon_plan(&req.session_id)?;
            persist_user_text_once(
                &mut ctx,
                "The plan has been abandoned. What would you like to do instead?",
            )?;
            ctx.work_mode
        };
        let result = start_orchestrator_sse(&state, ctx, work_mode, permission_mode, false).await;
        if result.is_ok() {
            let user_id = user.as_ref().and_then(|u| u.0.user_id.clone());
            state
                .sync_hub
                .emit_interaction_resolved(&req.session_id, user_id, &req.tool_call_id, &req.result)
                .await;
        }
        return claim_lease.complete(result);
    }

    let has_thinking = ctx.conversation.iter().any(|msg| {
        msg.content
            .iter()
            .any(|content| matches!(content, Content::Thinking { .. }))
    });
    // Older persisted turns may contain a thinking block without the exact
    // request-level setting. Preserve the level restored by setup_chat_session
    // and use High only as a legacy fallback when no setting was recovered.
    if has_thinking && ctx.options.thinking.is_none() {
        apply_thinking_config(ThinkingLevel::High, &mut ctx.options);
    }

    let merged = if let Some(last_msg) = ctx.conversation.last_mut() {
        if last_msg.role == Role::User
            && last_msg.content.iter().any(|content| {
                matches!(content, Content::ToolResult { tool_use_id, .. } if tool_use_id == req.tool_call_id.as_str())
            })
        {
            if let Some(output) = last_msg.content.iter_mut().find_map(|content| match content {
                Content::ToolResult {
                    tool_use_id, output, ..
                } if tool_use_id == req.tool_call_id.as_str() => Some(output),
                _ => None,
            }) {
                *output = serde_json::Value::String(req.result.clone());
            }
            let updated_json = serde_json::to_string(&last_msg.content)?;
            ctx.session_manager
                .update_last_message(&req.session_id, "user", &updated_json)?;
            true
        } else {
            false
        }
    } else {
        false
    };

    if !merged {
        let tool_result_content = vec![Content::ToolResult {
            tool_use_id: req.tool_call_id.clone(),
            output: serde_json::Value::String(req.result.clone()),
            is_error: None,
        }];
        let tool_result_json = serde_json::to_string(&tool_result_content)?;
        ctx.conversation.push(ModelMessage {
            role: Role::User,
            content: tool_result_content,
        });
        ctx.session_manager
            .save_message(&req.session_id, "user", &tool_result_json)?;
    }

    let work_mode = ctx.work_mode;
    let result = start_orchestrator_sse(&state, ctx, work_mode, permission_mode, false).await;
    if result.is_ok() {
        let user_id = user.as_ref().and_then(|u| u.0.user_id.clone());
        state
            .sync_hub
            .emit_interaction_resolved(&req.session_id, user_id, &req.tool_call_id, &req.result)
            .await;
    }
    claim_lease.complete(result)
}

fn persist_user_text_once(
    ctx: &mut super::session::ChatSessionContext,
    text: &str,
) -> Result<(), AppError> {
    let already_persisted = ctx.conversation.last().is_some_and(|message| {
        message.role == Role::User
            && matches!(message.content.as_slice(), [Content::Text { text: existing, .. }] if existing == text)
    });
    if already_persisted {
        return Ok(());
    }

    let content = vec![Content::text(text.to_string())];
    let content_json = serde_json::to_string(&content)?;
    ctx.conversation.push(ModelMessage {
        role: Role::User,
        content,
    });
    ctx.session_manager
        .save_message(&ctx.session_id, "user", &content_json)?;
    Ok(())
}

fn continuation_permission_mode(
    ctx: &super::session::ChatSessionContext,
    requested_permission_mode: Option<PermissionMode>,
    recovered_state: &SessionRecoveryState,
) -> PermissionMode {
    resumed_permission_mode(
        ctx.session_type,
        requested_permission_mode,
        recovered_state.permission_mode,
        ctx.permission_mode,
    )
}

fn continuation_execution_tool_allowlist(
    recovered_state: &SessionRecoveryState,
) -> Option<HashSet<String>> {
    resumed_execution_tool_allowlist(recovered_state.execution_tool_allowlist.clone())
}

fn claim_matching_continuation_recovery_state(
    session_manager: &SessionManager,
    session_id: &str,
    tool_call_id: &str,
    accepted_response: &str,
) -> Result<(SessionRecoveryState, PendingInteractionSnapshot), AppError> {
    session_manager
        .claim_awaiting_interaction(session_id, tool_call_id, accepted_response)?
        .ok_or_else(|| {
            AppError::Conflict(format!(
                "Session {session_id} has no awaiting-input continuation for tool call {tool_call_id}"
            ))
        })
}

fn is_plan_confirmation(pending: &PendingInteractionSnapshot) -> bool {
    matches!(pending, PendingInteractionSnapshot::PlanConfirm { .. })
}

fn resumed_execution_tool_allowlist(recovered: Option<Vec<String>>) -> Option<HashSet<String>> {
    recovered.map(|names| names.into_iter().collect())
}

fn resumed_permission_mode(
    session_type: SessionType,
    requested_permission_mode: Option<PermissionMode>,
    recovered_permission_mode: Option<PermissionMode>,
    session_permission_mode: PermissionMode,
) -> PermissionMode {
    if session_type == SessionType::Hive {
        PermissionMode::Autonomous
    } else {
        recovered_permission_mode
            .or(requested_permission_mode)
            .unwrap_or(session_permission_mode)
    }
}

pub(super) async fn tool_approval(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    headers: HeaderMap,
    Json(req): Json<ToolApprovalRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    submit_tool_approval(&state, user.as_ref(), req, &headers).await
}

pub(crate) async fn submit_tool_approval(
    state: &AppState,
    user: Option<&CurrentUser>,
    req: ToolApprovalRequest,
    headers: &HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let session_manager = SessionManager::new(Database::new(&state.db_path)?);
    let session = load_owned_session(&session_manager, &req.session_id, user)?;

    crate::control_leases::authorize_code_agent_mutation(
        state,
        &req.session_id,
        session.session_type,
        headers,
    )
    .await?;

    let sender = {
        let inputs = state.session_inputs.read().await;
        inputs.get(&req.session_id).cloned()
    };
    let Some(sender) = sender else {
        if recovery_has_pending_tool_approval(&session_manager, &req.session_id, &req.tool_call_id)?
        {
            return Err(AppError::Conflict(format!(
                "Session {} has recoverable pending tool approval {}, but the approval channel unavailable after reload or restart. Reload /sessions/{}/state for pending_interactions and retry once the session is active.",
                req.session_id, req.tool_call_id, req.session_id
            )));
        }
        return Err(AppError::NotFound("No active session".into()));
    };
    if sender
        .send(LoopInput::ToolApproval {
            tool_call_id: req.tool_call_id.clone(),
            approved: req.approved,
        })
        .is_err()
    {
        return Err(AppError::Conflict(format!(
            "Session {} is no longer accepting tool approvals",
            req.session_id
        )));
    }
    let user_id = user.and_then(|u| u.0.user_id.clone());
    state
        .sync_hub
        .emit_approval_resolved(&req.session_id, user_id, &req.tool_call_id, req.approved)
        .await;
    Ok(Json(json!({"status": "ok"})))
}

fn recovery_has_pending_tool_approval(
    session_manager: &SessionManager,
    session_id: &str,
    tool_call_id: &str,
) -> Result<bool, AppError> {
    let Some(recovery) = session_manager.load_recovery_state(session_id)? else {
        return Ok(false);
    };

    Ok(recovery.pending_interactions.iter().any(|pending| {
        matches!(
            pending,
            PendingInteractionSnapshot::ToolApproval { tool_call }
                if tool_call.id == tool_call_id
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitsuro_core::agent::loop_events::LoopStopReason;
    use mitsuro_core::storage::{
        PartialAssistantState, RecoveryDecision, RecoveryNonResumableReason, RecoveryStatus,
    };

    fn awaiting_recovery(pending: PendingInteractionSnapshot) -> SessionRecoveryState {
        SessionRecoveryState::new_with_pending_interactions(
            RecoveryStatus::AwaitingInput,
            Some(LoopStopReason::AwaitingInput),
            None,
            PartialAssistantState::default(),
            vec![pending],
            RecoveryDecision::NonResumable {
                reason: RecoveryNonResumableReason::AwaitingHumanInput,
            },
        )
    }

    #[test]
    fn resumed_permission_mode_preserves_supervised_for_code_sessions() {
        assert_eq!(
            resumed_permission_mode(
                SessionType::Code,
                Some(PermissionMode::Supervised),
                None,
                PermissionMode::Autonomous
            ),
            PermissionMode::Supervised
        );
    }

    #[test]
    fn resumed_permission_mode_preserves_autonomous_for_code_sessions() {
        assert_eq!(
            resumed_permission_mode(
                SessionType::Code,
                Some(PermissionMode::Autonomous),
                None,
                PermissionMode::Supervised
            ),
            PermissionMode::Autonomous
        );
    }

    #[test]
    fn resumed_permission_mode_prefers_recovered_mode_for_code_sessions() {
        assert_eq!(
            resumed_permission_mode(
                SessionType::Code,
                Some(PermissionMode::Autonomous),
                Some(PermissionMode::Supervised),
                PermissionMode::Autonomous
            ),
            PermissionMode::Supervised
        );
    }

    #[test]
    fn resumed_permission_mode_uses_session_mode_when_request_omits_it() {
        assert_eq!(
            resumed_permission_mode(SessionType::Code, None, None, PermissionMode::Supervised),
            PermissionMode::Supervised
        );
    }

    #[test]
    fn resumed_permission_mode_keeps_hive_sessions_autonomous() {
        assert_eq!(
            resumed_permission_mode(
                SessionType::Hive,
                Some(PermissionMode::Supervised),
                Some(PermissionMode::Supervised),
                PermissionMode::Supervised
            ),
            PermissionMode::Autonomous
        );
    }

    #[test]
    fn resumed_tool_scope_preserves_none_empty_and_exact_names() {
        assert_eq!(resumed_execution_tool_allowlist(None), None);
        assert_eq!(
            resumed_execution_tool_allowlist(Some(Vec::new())),
            Some(HashSet::new())
        );
        assert_eq!(
            resumed_execution_tool_allowlist(Some(vec![
                "read".to_string(),
                "tool_search".to_string(),
            ])),
            Some(HashSet::from([
                "read".to_string(),
                "tool_search".to_string(),
            ]))
        );
    }

    #[test]
    fn continuation_recovery_claim_fails_closed_on_malformed_state() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be created");
        let db_path = temp_dir.path().join("mitsuro.db");
        let session_manager =
            SessionManager::new(Database::new(&db_path).expect("database should initialize"));
        let session_id = session_manager
            .create_session("Malformed recovery", None, None)
            .expect("session should be created");

        let db = Database::new(&db_path).expect("database should reopen");
        db.conn()
            .execute(
                "UPDATE sessions SET recovery_json = ?1 WHERE id = ?2",
                ("{malformed", session_id.as_str()),
            )
            .expect("malformed recovery fixture should persist");

        assert!(matches!(
            claim_matching_continuation_recovery_state(
                &session_manager,
                &session_id,
                "ask-1",
                "answer"
            ),
            Err(AppError::Internal(_))
        ));
    }

    #[test]
    fn continuation_recovery_requires_present_matching_interaction() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be created");
        let db_path = temp_dir.path().join("mitsuro.db");
        let session_manager =
            SessionManager::new(Database::new(&db_path).expect("database should initialize"));
        let session_id = session_manager
            .create_session("Matching recovery", None, None)
            .expect("session should be created");

        assert!(matches!(
            claim_matching_continuation_recovery_state(
                &session_manager,
                &session_id,
                "ask-1",
                "answer"
            ),
            Err(AppError::Conflict(_))
        ));

        let scope = HashSet::from(["AskUserQuestion".to_string()]);
        let recovery = awaiting_recovery(PendingInteractionSnapshot::ask_user_from_call(
            "ask-1",
            &json!({}),
        ))
        .with_permission_mode(PermissionMode::Supervised)
        .with_execution_tool_allowlist(Some(&scope));
        session_manager
            .update_recovery_state(&session_id, &recovery)
            .expect("recovery should persist");

        let (loaded, pending) = claim_matching_continuation_recovery_state(
            &session_manager,
            &session_id,
            "ask-1",
            "answer",
        )
        .unwrap_or_else(|_| panic!("matching continuation should be claimed"));
        assert_eq!(loaded.permission_mode, Some(PermissionMode::Supervised));
        assert_eq!(
            resumed_execution_tool_allowlist(loaded.execution_tool_allowlist),
            Some(scope)
        );
        assert!(!is_plan_confirmation(&pending));
        let durable_claim = session_manager
            .load_recovery_state(&session_id)
            .expect("recovery should load")
            .expect("accepted response should remain durable");
        assert_eq!(
            durable_claim
                .continuation_claim
                .as_ref()
                .map(|claim| claim.accepted_response.as_str()),
            Some("answer")
        );
        session_manager
            .yield_awaiting_interaction_claim(&session_id, "ask-1", "answer")
            .expect("test claim lease should yield");

        session_manager
            .update_recovery_state(&session_id, &recovery)
            .expect("recovery should be restored for mismatch test");
        assert!(matches!(
            claim_matching_continuation_recovery_state(
                &session_manager,
                &session_id,
                "different-call",
                "answer"
            ),
            Err(AppError::Conflict(_))
        ));

        let empty_scope = HashSet::new();
        let plan_recovery = awaiting_recovery(PendingInteractionSnapshot::plan_confirm(
            "opaque-id-without-plan-prefix",
            "Plan",
            0,
            Vec::new(),
        ))
        .with_permission_mode(PermissionMode::Supervised)
        .with_execution_tool_allowlist(Some(&empty_scope));
        session_manager
            .update_recovery_state(&session_id, &plan_recovery)
            .expect("plan recovery should persist");
        let (loaded, pending) = claim_matching_continuation_recovery_state(
            &session_manager,
            &session_id,
            "opaque-id-without-plan-prefix",
            "execute",
        )
        .unwrap_or_else(|_| panic!("matching plan continuation should be claimed"));
        assert_eq!(
            resumed_execution_tool_allowlist(loaded.execution_tool_allowlist),
            Some(empty_scope)
        );
        assert!(is_plan_confirmation(&pending));

        let prefixed_ask =
            PendingInteractionSnapshot::ask_user_from_call("plan-confirm-spoofed", &json!({}));
        assert!(!is_plan_confirmation(&prefixed_ask));
    }
}
