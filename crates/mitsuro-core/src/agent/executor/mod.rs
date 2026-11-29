//! Tool execution for the agentic loop.
//!
//! Handles:
//! - Centralized approval + retry policy via `tool_control`
//! - Special tool dispatch (mode switch, plan tasks)
//! - Regular tool execution via `ToolRegistry::execute()`
//! - Tool output streaming via `ToolOutputChunk` → `LoopEvent::ToolOutputDelta`

mod plan_updates;
mod regular;
mod user_message;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use futures::future::join_all;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::ai::client::AiClient;
use crate::ai::providers::ReasoningEffort;
use crate::ai::types::{AiToolCall, Content};
use crate::process::ProcessRegistry;
use crate::skills::SkillsManager;
use crate::storage::{
    Database, PartialAssistantState, PendingInteractionSnapshot, RecoveryDecision,
    RecoveryNonResumableReason, RecoveryStatus, SessionManager, SessionRecoveryState, WorkMode,
};
use crate::tools::registry::{
    tool_policy_for_call, FileObservationTracker, PermissionMode, ToolCategory, ToolRegistry,
    ToolResult,
};

#[cfg(test)]
use super::loop_events::LoopInput;
use super::loop_events::{LoopEvent, LoopInputInbox};
use super::plan_handler;
use super::tool_control::{AuthorizationDecision, RetryDirective, ToolControl};
use super::ProviderCallTraceContext;

use self::plan_updates::emit_plan_update;
use self::regular::{execute_regular_tool, successful_background_agent_start};
use self::user_message::execute_send_user_message;

pub(crate) struct ToolExecutionBatch {
    pub(crate) results: Vec<Content>,
    pub(crate) next_work_mode: WorkMode,
    pub(crate) cancelled: bool,
    pub(crate) background_agent_started: bool,
}

/// Execute a batch of tool calls, emitting LoopEvents and receiving LoopInputs
/// for the approval workflow.
///
/// Returns `(tool_results, next_work_mode)`.
pub(crate) async fn execute_tools(
    tool_calls: &[AiToolCall],
    tool_registry: &Arc<ToolRegistry>,
    ai_client: &Arc<AiClient>,
    working_dir: &Path,
    project_dir: Option<&Path>,
    process_registry: &Arc<ProcessRegistry>,
    skills_manager: &Arc<tokio::sync::RwLock<SkillsManager>>,
    session_id: &str,
    db_path: &Path,
    user_id: Option<&str>,
    permission_mode: PermissionMode,
    current_mode: WorkMode,
    recovery_partial_assistant: Option<&PartialAssistantState>,
    event_tx: &mpsc::UnboundedSender<LoopEvent>,
    provider_call_trace: Option<&ProviderCallTraceContext>,
    input_inbox: &mut LoopInputInbox,
    subagent_max_turns_override: Option<usize>,
    delegated_reasoning_effort: Option<ReasoningEffort>,
    advertised_tool_names: &HashSet<String>,
    execution_tool_allowlist: Option<&HashSet<String>>,
    disabled_tools: Option<&[String]>,
    file_observations: Arc<FileObservationTracker>,
) -> ToolExecutionBatch {
    let mut work_mode = current_mode;
    let mut results = Vec::new();
    let mut background_agent_started = false;
    let tool_control = ToolControl::new(permission_mode);
    let mut parallel_calls_to_skip = 0usize;

    for (call_index, call) in tool_calls.iter().enumerate() {
        if parallel_calls_to_skip > 0 {
            parallel_calls_to_skip -= 1;
            continue;
        }

        // Mid-batch steering preemption (Pi pattern): once at least one tool call
        // in this batch has completed, skip remaining queued calls if the user
        // sent a steering directive so the orchestrator can redirect immediately
        // while keeping every ToolUse paired with a ToolResult. Background child
        // completion wakes (`LoopInput::ChildWake`) do NOT preempt an active tool
        // batch; they remain queued until the batch finishes cleanly.
        if !results.is_empty() && input_inbox.has_pending_user_steering() {
            for remaining in &tool_calls[call_index..] {
                let skipped = ToolResult::error_with_code(
                    "skipped_due_to_steering",
                    "Skipped remaining tool call because the user sent a steering message.",
                );
                results.push(tool_control.publish_result(remaining, &skipped, event_tx));
            }
            break;
        }

        // Treat the frozen provider request as an execution capability. A
        // provider may hallucinate a registered tool that was not included in
        // this run's schema; reject it before approvals, recovery
        // interaction persistence, or registry execution can observe it.
        if !advertised_tool_names.contains(&call.name) {
            let denied = ToolResult::error_with_code(
                "tool_not_advertised",
                format!("Tool '{}' was not advertised for this agent run", call.name),
            );
            results.push(tool_control.publish_result(call, &denied, event_tx));
            continue;
        }

        // An explicit per-turn allowlist is narrower than the ordinary tool
        // discovery surface. Enforce it against the effective operation so an
        // advertised wrapper (notably `tool_search`) cannot dispatch an
        // unadvertised target. This happens before approval, recovery
        // persistence, execution events, or registry dispatch observe the call.
        if let Some(denied) = tool_control.execution_scope_denial(call, execution_tool_allowlist) {
            results.push(tool_control.publish_result(call, &denied, event_tx));
            continue;
        }

        if is_parallel_safe_call(
            call,
            advertised_tool_names,
            execution_tool_allowlist,
            disabled_tools,
            &tool_control,
        ) {
            let parallel_calls = tool_calls[call_index..]
                .iter()
                .take_while(|candidate| {
                    is_parallel_safe_call(
                        candidate,
                        advertised_tool_names,
                        execution_tool_allowlist,
                        disabled_tools,
                        &tool_control,
                    )
                })
                .collect::<Vec<_>>();

            if parallel_calls.len() > 1 {
                for parallel_call in &parallel_calls {
                    let _ = event_tx.send(LoopEvent::ToolExecuting {
                        id: parallel_call.id.clone(),
                        name: parallel_call.name.clone(),
                    });
                }

                let executions = parallel_calls.iter().map(|parallel_call| async {
                    let mut retries_attempted = 0usize;
                    loop {
                        let result = execute_regular_tool(
                            parallel_call,
                            tool_registry,
                            ai_client,
                            working_dir,
                            project_dir,
                            process_registry,
                            skills_manager,
                            session_id,
                            db_path,
                            user_id,
                            permission_mode,
                            false,
                            work_mode,
                            event_tx,
                            provider_call_trace,
                            subagent_max_turns_override,
                            delegated_reasoning_effort,
                            execution_tool_allowlist,
                            Arc::clone(&file_observations),
                            None,
                        )
                        .await;

                        match tool_control.retry_directive(
                            parallel_call,
                            &result,
                            retries_attempted,
                        ) {
                            RetryDirective::Stop => break result,
                            RetryDirective::RetryOnce { reason } => {
                                retries_attempted += 1;
                                tracing::warn!(
                                    tool = %parallel_call.name,
                                    tool_call_id = %parallel_call.id,
                                    retries_attempted,
                                    reason,
                                    "Retrying parallel tool execution under centralized policy"
                                );
                            }
                        }
                    }
                });
                let execution = join_all(executions);
                tokio::pin!(execution);

                let mut input_closed = false;
                let batch_results = loop {
                    tokio::select! {
                        batch_results = &mut execution => break Some(batch_results),
                        cancelled = input_inbox.recv_cancel(), if !input_closed => {
                            match cancelled {
                                Some(()) => break None,
                                None => input_closed = true,
                            }
                        }
                    }
                };

                let Some(batch_results) = batch_results else {
                    for parallel_call in &parallel_calls {
                        let cancelled = ToolResult::error_with_code(
                            "cancelled",
                            "Tool execution cancelled by user",
                        );
                        results.push(tool_control.publish_result(
                            parallel_call,
                            &cancelled,
                            event_tx,
                        ));
                    }
                    return ToolExecutionBatch {
                        results,
                        next_work_mode: work_mode,
                        cancelled: true,
                        background_agent_started: false,
                    };
                };

                for (parallel_call, result) in parallel_calls.iter().zip(batch_results.iter()) {
                    background_agent_started |=
                        successful_background_agent_start(parallel_call, result);
                    results.extend(tool_control.publish_result_blocks(
                        parallel_call,
                        result,
                        event_tx,
                    ));
                }
                parallel_calls_to_skip = parallel_calls.len() - 1;
                continue;
            }
        }

        if let Some(disabled) = disabled_tools {
            if disabled.iter().any(|d| d == call.name.as_str()) {
                let denied = ToolResult::error_with_code(
                    "disabled_by_project",
                    format!("Tool '{}' is disabled in .mitsuro/settings.json", call.name),
                );
                results.push(tool_control.publish_result(call, &denied, event_tx));
                continue;
            }
        }

        let requires_approval = tool_control.requires_approval(call);
        if requires_approval {
            persist_pending_tool_approval_recovery(
                db_path,
                session_id,
                recovery_partial_assistant,
                call,
            );
        }

        match tool_control.authorize(call, event_tx, input_inbox).await {
            AuthorizationDecision::Execute => {
                if requires_approval {
                    persist_tool_executing_recovery_after_approval(
                        db_path,
                        session_id,
                        recovery_partial_assistant,
                        call,
                    );
                }
            }
            AuthorizationDecision::Deny(denial) => {
                let denied = denial.tool_result();
                results.push(tool_control.publish_result(call, &denied, event_tx));
                continue;
            }
            AuthorizationDecision::Cancel => {
                let cancelled =
                    ToolResult::error_with_code("cancelled", "Tool execution cancelled by user");
                results.push(tool_control.publish_result(call, &cancelled, event_tx));
                return ToolExecutionBatch {
                    results,
                    next_work_mode: work_mode,
                    cancelled: true,
                    background_agent_started: false,
                };
            }
        }

        let _ = event_tx.send(LoopEvent::ToolExecuting {
            id: call.id.clone(),
            name: call.name.clone(),
        });

        if call.name == "set_work_mode" || call.name == "enter_plan_mode" {
            let switch = plan_handler::handle_mode_switch(call, session_id, db_path, work_mode);
            work_mode = switch.next_mode;

            if let Some(reason) = switch.mode_change_reason {
                let _ = event_tx.send(LoopEvent::ModeChange {
                    mode: work_mode.to_string(),
                    reason: Some(reason),
                });
            }

            results.push(tool_control.publish_result(call, &switch.tool_result, event_tx));
            continue;
        }

        if call.name == "workflow_propose" {
            let result = plan_handler::handle_workflow_proposal(call, session_id, db_path);
            if !result.is_error {
                emit_workflow_update(session_id, db_path, call, event_tx);
            }
            results.push(tool_control.publish_result(call, &result, event_tx));
            continue;
        }

        if call.name == "workflow_update" {
            let result = plan_handler::handle_workflow_update(call, session_id, db_path);
            if !result.is_error {
                emit_workflow_update(session_id, db_path, call, event_tx);
            }
            results.push(tool_control.publish_result(call, &result, event_tx));
            continue;
        }

        if matches!(
            call.name.as_str(),
            "task_start" | "task_complete" | "add_subtask" | "set_dependency"
        ) {
            let result = plan_handler::handle_plan_task(call, session_id, db_path, permission_mode);
            if !result.is_error {
                emit_plan_update(session_id, db_path, event_tx);
                emit_workflow_update(session_id, db_path, call, event_tx);
            }
            results.push(tool_control.publish_result(call, &result, event_tx));
            continue;
        }

        if call.name == "send_user_message" {
            let result = execute_send_user_message(
                call,
                tool_registry,
                working_dir,
                project_dir,
                session_id,
                db_path,
                event_tx,
            )
            .await;
            results.push(tool_control.publish_result(call, &result, event_tx));
            continue;
        }

        let mut retries_attempted = 0usize;
        let result = loop {
            let execution_cancellation = CancellationToken::new();
            let execution = execute_regular_tool(
                call,
                tool_registry,
                ai_client,
                working_dir,
                project_dir,
                process_registry,
                skills_manager,
                session_id,
                db_path,
                user_id,
                permission_mode,
                requires_approval,
                work_mode,
                event_tx,
                provider_call_trace,
                subagent_max_turns_override,
                delegated_reasoning_effort,
                execution_tool_allowlist,
                Arc::clone(&file_observations),
                Some(execution_cancellation.clone()),
            );
            tokio::pin!(execution);

            let mut input_closed = false;
            let mut cancellation_requested = false;
            let result = loop {
                tokio::select! {
                    result = &mut execution => break Some(result),
                    cancelled = input_inbox.recv_cancel(), if !input_closed => {
                        match cancelled {
                            Some(()) if crate::agent::loop_kernel::tool_call_requires_completion_shield(&call.name, &call.arguments) => {
                                cancellation_requested = true;
                                execution_cancellation.cancel();
                                break Some(execution.as_mut().await);
                            }
                            Some(()) => break None,
                            None => input_closed = true,
                        }
                    }
                }
            };

            let Some(result) = result else {
                let cancelled =
                    ToolResult::error_with_code("cancelled", "Tool execution cancelled by user");
                results.push(tool_control.publish_result(call, &cancelled, event_tx));
                return ToolExecutionBatch {
                    results,
                    next_work_mode: work_mode,
                    cancelled: true,
                    background_agent_started: false,
                };
            };

            if cancellation_requested {
                results.push(tool_control.publish_result(call, &result, event_tx));
                return ToolExecutionBatch {
                    results,
                    next_work_mode: work_mode,
                    cancelled: true,
                    background_agent_started: false,
                };
            }

            match tool_control.retry_directive(call, &result, retries_attempted) {
                RetryDirective::Stop => break result,
                RetryDirective::RetryOnce { reason } => {
                    retries_attempted += 1;
                    tracing::warn!(
                        tool = %call.name,
                        tool_call_id = %call.id,
                        retries_attempted,
                        reason,
                        "Retrying tool execution under centralized policy"
                    );
                }
            }
        };

        background_agent_started |= successful_background_agent_start(call, &result);
        results.extend(tool_control.publish_result_blocks(call, &result, event_tx));
    }

    ToolExecutionBatch {
        results,
        next_work_mode: work_mode,
        cancelled: false,
        background_agent_started,
    }
}

fn emit_workflow_update(
    session_id: &str,
    db_path: &Path,
    call: &AiToolCall,
    event_tx: &mpsc::UnboundedSender<LoopEvent>,
) {
    let Ok(manager) = crate::workflow::WorkflowManager::new(db_path.to_path_buf()) else {
        return;
    };
    let Ok(Some(snapshot)) = manager.get_snapshot(session_id) else {
        return;
    };
    let _ = event_tx.send(LoopEvent::WorkflowUpdated {
        goal_id: snapshot.goal.id,
        aggregate_revision: snapshot.aggregate_revision,
        operation_id: call.id.clone(),
    });
}

/// Only calls with a read-only runtime policy can share an execution batch.
/// Mutations, interactive operations, and delegated agents stay serialized so
/// approval ordering and same-path writes remain deterministic.
fn is_parallel_safe_call(
    call: &AiToolCall,
    advertised_tool_names: &HashSet<String>,
    execution_tool_allowlist: Option<&HashSet<String>>,
    disabled_tools: Option<&[String]>,
    tool_control: &ToolControl,
) -> bool {
    if !advertised_tool_names.contains(&call.name)
        || !tool_control.execution_target_is_allowlisted(call, execution_tool_allowlist)
        || disabled_tools.is_some_and(|disabled| {
            disabled
                .iter()
                .any(|name| name.as_str() == call.name.as_str())
        })
        || tool_control.requires_approval(call)
    {
        return false;
    }

    tool_policy_for_call(&call.name, &call.arguments).category == ToolCategory::ReadOnly
        && call.name != "agent"
}

fn persist_pending_tool_approval_recovery(
    db_path: &Path,
    session_id: &str,
    partial_assistant: Option<&PartialAssistantState>,
    call: &AiToolCall,
) {
    let Some(partial_assistant) = partial_assistant else {
        return;
    };

    let recovery = SessionRecoveryState::new_with_pending_interactions(
        RecoveryStatus::AwaitingInput,
        Some(super::loop_events::LoopStopReason::AwaitingInput),
        None,
        partial_assistant.clone(),
        vec![PendingInteractionSnapshot::tool_approval_from_call(
            &call.id,
            &call.name,
            &call.arguments,
        )],
        RecoveryDecision::NonResumable {
            reason: RecoveryNonResumableReason::AwaitingHumanInput,
        },
    );

    let result = Database::new(db_path).and_then(|db| {
        let manager = SessionManager::new(db);
        manager.update_recovery_state(session_id, &recovery)
    });

    if let Err(error) = result {
        tracing::warn!(
            session_id = %session_id,
            tool_call_id = %call.id,
            tool_name = %call.name,
            "Failed to persist pending tool approval recovery snapshot: {error}"
        );
    }
}

fn persist_tool_executing_recovery_after_approval(
    db_path: &Path,
    session_id: &str,
    partial_assistant: Option<&PartialAssistantState>,
    call: &AiToolCall,
) {
    let Some(partial_assistant) = partial_assistant else {
        return;
    };

    let recovery = SessionRecoveryState::new(
        RecoveryStatus::ToolExecuting,
        None,
        None,
        partial_assistant.clone(),
        RecoveryDecision::NonResumable {
            reason: RecoveryNonResumableReason::ToolExecutionInProgress,
        },
    );

    let result = Database::new(db_path).and_then(|db| {
        let manager = SessionManager::new(db);
        manager.update_recovery_state(session_id, &recovery)
    });

    if let Err(error) = result {
        tracing::warn!(
            session_id = %session_id,
            tool_call_id = %call.id,
            tool_name = %call.name,
            "Failed to persist tool-executing recovery snapshot after approval: {error}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::RecoveryToolCall;
    use crate::tools::registry::{Tool, ToolContext};
    use crate::tools::{ToolSearchTool, WriteTool};
    use async_trait::async_trait;
    use serde_json::json;
    use serde_json::Value;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex as StdMutex;
    use tempfile::TempDir;

    struct ConcurrentReadTool {
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
    }

    struct CountingGrepTool {
        calls: Arc<AtomicUsize>,
    }

    struct DelayedDelegatedWriteTool {
        started_tx: mpsc::UnboundedSender<String>,
    }

    struct CapturingAgentTool {
        calls: Arc<StdMutex<Vec<Value>>>,
        governance: Option<Arc<StdMutex<Vec<CapturedDelegationGovernance>>>>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct CapturedDelegationGovernance {
        permission_mode: PermissionMode,
        subagent_max_turns: Option<usize>,
        reasoning_effort: Option<ReasoningEffort>,
        execution_tool_allowlist: Option<HashSet<String>>,
    }

    #[async_trait]
    impl Tool for CapturingAgentTool {
        fn name(&self) -> &str {
            "spawn_agent"
        }

        fn description(&self) -> &str {
            "capture effective delegated-agent arguments"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
            self.calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(params);
            if let Some(governance) = self.governance.as_ref() {
                governance
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(CapturedDelegationGovernance {
                        permission_mode: ctx.permission_mode,
                        subagent_max_turns: ctx.subagent_max_turns,
                        reasoning_effort: ctx.delegated_reasoning_effort,
                        execution_tool_allowlist: ctx.execution_tool_allowlist.clone(),
                    });
            }
            ToolResult::success("captured")
        }
    }

    #[async_trait]
    impl Tool for DelayedDelegatedWriteTool {
        fn name(&self) -> &str {
            "agent"
        }

        fn description(&self) -> &str {
            "test foreground delegated writer"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
            let output_path = std::path::PathBuf::from(
                params["output_path"]
                    .as_str()
                    .expect("test output path should be a string"),
            );
            let delay_ms = params["delay_ms"]
                .as_u64()
                .expect("test delay should be an integer");
            let mut children = tokio::task::JoinSet::new();
            children.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                tokio::fs::write(output_path, "delegated mutation")
                    .await
                    .expect("test delegated write should succeed");
            });
            self.started_tx
                .send(
                    ctx.session_id
                        .clone()
                        .expect("test tool should receive a session id"),
                )
                .expect("test should still receive child-start notifications");

            while let Some(result) = children.join_next().await {
                result.expect("test delegated child should succeed");
            }
            ToolResult::success("delegated work complete")
        }
    }

    #[async_trait]
    impl Tool for ConcurrentReadTool {
        fn name(&self) -> &str {
            "read"
        }

        fn description(&self) -> &str {
            "test read"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value, _ctx: &ToolContext) -> ToolResult {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            ToolResult::success("read complete")
        }
    }

    #[async_trait]
    impl Tool for CountingGrepTool {
        fn name(&self) -> &str {
            "grep"
        }

        fn description(&self) -> &str {
            "test grep"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value, _ctx: &ToolContext) -> ToolResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            ToolResult::success("grep complete")
        }
    }

    #[tokio::test]
    async fn independent_read_only_calls_execute_concurrently_and_preserve_result_order() {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let registry = Arc::new(ToolRegistry::new());
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        registry
            .register(Arc::new(ConcurrentReadTool {
                active,
                max_active: Arc::clone(&max_active),
            }))
            .await;
        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let (_input_tx, input_rx) = mpsc::unbounded_channel();
        let mut input_inbox = LoopInputInbox::new(input_rx);
        let calls = vec![
            AiToolCall {
                id: "read-1".into(),
                name: "read".into(),
                arguments: json!({"file_path": "one"}),
            },
            AiToolCall {
                id: "read-2".into(),
                name: "read".into(),
                arguments: json!({"file_path": "two"}),
            },
        ];
        let advertised = HashSet::from(["read".to_string()]);

        let batch = execute_tools(
            &calls,
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "session",
            &temp_dir.path().join("db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            None,
            None,
            &advertised,
            None,
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!batch.cancelled);
        assert_eq!(batch.results.len(), 2);
        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert!(matches!(
            &batch.results[0],
            Content::ToolResult { tool_use_id, .. } if tool_use_id == "read-1"
        ));
        assert!(matches!(
            &batch.results[1],
            Content::ToolResult { tool_use_id, .. } if tool_use_id == "read-2"
        ));
    }

    #[tokio::test]
    async fn parallel_batch_does_not_admit_a_later_out_of_scope_deferred_target() {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let registry = Arc::new(ToolRegistry::new());
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let grep_calls = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(ToolSearchTool)).await;
        registry
            .register(Arc::new(ConcurrentReadTool {
                active,
                max_active: Arc::clone(&max_active),
            }))
            .await;
        registry
            .register(Arc::new(CountingGrepTool {
                calls: Arc::clone(&grep_calls),
            }))
            .await;
        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let (_input_tx, input_rx) = mpsc::unbounded_channel();
        let mut input_inbox = LoopInputInbox::new(input_rx);
        let calls = vec![
            AiToolCall {
                id: "allowed-read".into(),
                name: "tool_search".into(),
                arguments: json!({
                    "action": "execute",
                    "tool": "read",
                    "arguments": {"file_path": "one"}
                }),
            },
            AiToolCall {
                id: "blocked-grep".into(),
                name: "tool_search".into(),
                arguments: json!({
                    "action": "execute",
                    "tool": "grep",
                    "arguments": {"pattern": "needle"}
                }),
            },
        ];
        let advertised = HashSet::from(["tool_search".to_string()]);
        let explicit_scope = HashSet::from(["tool_search".to_string(), "read".to_string()]);

        let batch = execute_tools(
            &calls,
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "session",
            &temp_dir.path().join("db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            None,
            None,
            &advertised,
            Some(&explicit_scope),
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!batch.cancelled);
        assert_eq!(batch.results.len(), 2);
        assert_eq!(grep_calls.load(Ordering::SeqCst), 0);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
        match &batch.results[1] {
            Content::ToolResult {
                output, is_error, ..
            } => {
                assert_eq!(output["error_code"], "tool_not_advertised");
                assert_eq!(*is_error, Some(true));
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[tokio::test]
    async fn unadvertised_supervised_write_is_rejected_without_approval_or_execution() {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let registry = Arc::new(ToolRegistry::new());
        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let (_input_tx, input_rx) = mpsc::unbounded_channel();
        let mut input_inbox = LoopInputInbox::new(input_rx);
        let advertised = HashSet::from(["read".to_string()]);
        let call = AiToolCall {
            id: "hallucinated-bash".into(),
            name: "bash".into(),
            arguments: json!({"command": "touch should-not-exist"}),
        };

        let batch = execute_tools(
            &[call],
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "session",
            &temp_dir.path().join("db"),
            None,
            PermissionMode::Supervised,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            None,
            None,
            &advertised,
            None,
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!batch.cancelled);
        assert_eq!(batch.results.len(), 1);
        match &batch.results[0] {
            Content::ToolResult {
                tool_use_id,
                output,
                is_error,
            } => {
                assert_eq!(tool_use_id, "hallucinated-bash");
                assert_eq!(output["error_code"], "tool_not_advertised");
                assert_eq!(*is_error, Some(true));
            }
            other => panic!("unexpected result: {other:?}"),
        }

        let events = std::iter::from_fn(|| event_rx.try_recv().ok()).collect::<Vec<_>>();
        assert!(events.iter().all(|event| !matches!(
            event,
            LoopEvent::ToolApprovalRequired { .. } | LoopEvent::ToolExecuting { .. }
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            LoopEvent::ToolResult { id, is_error: true, .. } if id == "hallucinated-bash"
        )));
        assert!(!temp_dir.path().join("should-not-exist").exists());
    }

    #[tokio::test]
    async fn explicit_tool_scope_blocks_nested_write_but_unrestricted_deferred_dispatch_works() {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let registry = Arc::new(ToolRegistry::new());
        registry.register(Arc::new(ToolSearchTool)).await;
        registry.register(Arc::new(WriteTool)).await;
        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let advertised = HashSet::from(["tool_search".to_string()]);
        let explicit_scope = HashSet::from(["tool_search".to_string()]);

        let blocked_call = AiToolCall {
            id: "nested-write-blocked".into(),
            name: "tool_search".into(),
            arguments: json!({
                "action": "execute",
                "tool": "write",
                "arguments": {
                    "file_path": "escaped.txt",
                    "content": "must not be written"
                }
            }),
        };
        let (blocked_event_tx, mut blocked_event_rx) = mpsc::unbounded_channel();
        let (_blocked_input_tx, blocked_input_rx) = mpsc::unbounded_channel();
        let mut blocked_input_inbox = LoopInputInbox::new(blocked_input_rx);

        let blocked = execute_tools(
            &[blocked_call],
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "blocked-session",
            &temp_dir.path().join("blocked.db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &blocked_event_tx,
            None,
            &mut blocked_input_inbox,
            None,
            None,
            &advertised,
            Some(&explicit_scope),
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!blocked.cancelled);
        assert_eq!(blocked.results.len(), 1);
        match &blocked.results[0] {
            Content::ToolResult {
                output, is_error, ..
            } => {
                assert_eq!(output["error_code"], "tool_not_advertised");
                assert_eq!(*is_error, Some(true));
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let blocked_events =
            std::iter::from_fn(|| blocked_event_rx.try_recv().ok()).collect::<Vec<_>>();
        assert!(blocked_events.iter().all(|event| !matches!(
            event,
            LoopEvent::ToolApprovalRequired { .. } | LoopEvent::ToolExecuting { .. }
        )));
        assert!(!temp_dir.path().join("escaped.txt").exists());

        let allowed_call = AiToolCall {
            id: "nested-write-allowed".into(),
            name: "tool_search".into(),
            arguments: json!({
                "action": "execute",
                "tool": "write",
                "arguments": {
                    "file_path": "deferred-ok.txt",
                    "content": "ordinary deferred dispatch remains available"
                }
            }),
        };
        let (allowed_event_tx, _allowed_event_rx) = mpsc::unbounded_channel();
        let (_allowed_input_tx, allowed_input_rx) = mpsc::unbounded_channel();
        let mut allowed_input_inbox = LoopInputInbox::new(allowed_input_rx);

        let allowed = execute_tools(
            &[allowed_call],
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "allowed-session",
            &temp_dir.path().join("allowed.db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &allowed_event_tx,
            None,
            &mut allowed_input_inbox,
            None,
            None,
            &advertised,
            None,
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!allowed.cancelled);
        assert_eq!(allowed.results.len(), 1);
        assert!(matches!(
            &allowed.results[0],
            Content::ToolResult {
                is_error: None | Some(false),
                ..
            }
        ));
        assert_eq!(
            fs::read_to_string(temp_dir.path().join("deferred-ok.txt"))
                .expect("unrestricted deferred write should create the file"),
            "ordinary deferred dispatch remains available"
        );

        let exact_scope = HashSet::from(["tool_search".to_string(), "write".to_string()]);
        let exact_call = AiToolCall {
            id: "nested-write-exact".into(),
            name: "tool_search".into(),
            arguments: json!({
                "action": "execute",
                "tool": "write",
                "arguments": {
                    "file_path": "exact-ok.txt",
                    "content": "explicit wrapper and target are allowed"
                }
            }),
        };
        let (exact_event_tx, _exact_event_rx) = mpsc::unbounded_channel();
        let (_exact_input_tx, exact_input_rx) = mpsc::unbounded_channel();
        let mut exact_input_inbox = LoopInputInbox::new(exact_input_rx);
        let exact = execute_tools(
            &[exact_call],
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "exact-session",
            &temp_dir.path().join("exact.db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &exact_event_tx,
            None,
            &mut exact_input_inbox,
            None,
            None,
            &advertised,
            Some(&exact_scope),
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;
        assert!(matches!(
            &exact.results[0],
            Content::ToolResult {
                is_error: None | Some(false),
                ..
            }
        ));
        assert_eq!(
            fs::read_to_string(temp_dir.path().join("exact-ok.txt"))
                .expect("explicitly scoped deferred write should create the file"),
            "explicit wrapper and target are allowed"
        );
    }

    #[tokio::test]
    async fn background_agent_batch_reports_start_and_preserves_governance() {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let registry = Arc::new(ToolRegistry::new());
        let captured_calls = Arc::new(StdMutex::new(Vec::new()));
        let captured_governance = Arc::new(StdMutex::new(Vec::new()));
        registry
            .register(Arc::new(CapturingAgentTool {
                calls: Arc::clone(&captured_calls),
                governance: Some(Arc::clone(&captured_governance)),
            }))
            .await;

        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let (input_tx, input_rx) = mpsc::unbounded_channel();
        input_tx
            .send(LoopInput::ToolApproval {
                tool_call_id: "scoped-agent".to_string(),
                approved: true,
            })
            .expect("approval input should be queued");
        let mut input_inbox = LoopInputInbox::new(input_rx);
        let advertised = HashSet::from(["spawn_agent".to_string()]);
        let exact_scope = HashSet::from(["spawn_agent".to_string()]);
        let call = AiToolCall {
            id: "scoped-agent".to_string(),
            name: "spawn_agent".to_string(),
            arguments: json!({
                "mode": "write",
                "task": "attempt mutation",
                "background": true
            }),
        };

        let batch = execute_tools(
            &[call],
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "session",
            &temp_dir.path().join("db"),
            None,
            PermissionMode::Supervised,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            Some(6),
            Some(ReasoningEffort::Medium),
            &advertised,
            Some(&exact_scope),
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!batch.cancelled);
        assert!(batch.background_agent_started);
        assert_eq!(captured_calls.lock().unwrap().len(), 1);
        assert_eq!(
            captured_governance
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_slice(),
            &[CapturedDelegationGovernance {
                permission_mode: PermissionMode::Supervised,
                subagent_max_turns: Some(6),
                reasoning_effort: Some(ReasoningEffort::Medium),
                execution_tool_allowlist: Some(exact_scope),
            }]
        );
    }

    async fn run_delayed_delegated_write(
        registry: Arc<ToolRegistry>,
        working_dir: std::path::PathBuf,
        session_id: String,
        output_path: std::path::PathBuf,
        delay_ms: u64,
        input_rx: mpsc::UnboundedReceiver<LoopInput>,
    ) -> ToolExecutionBatch {
        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            working_dir.join("skills"),
            None,
        )));
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let call = AiToolCall {
            id: format!("agent-{session_id}"),
            name: "agent".to_string(),
            arguments: json!({
                "agent_type": "build",
                "output_path": output_path,
                "delay_ms": delay_ms,
            }),
        };

        let mut input_inbox = LoopInputInbox::new(input_rx);
        let advertised = HashSet::from(["agent".to_string()]);
        execute_tools(
            &[call],
            &registry,
            &ai_client,
            &working_dir,
            Some(&working_dir),
            &process_registry,
            &skills_manager,
            &session_id,
            &working_dir.join(format!("{session_id}.db")),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            None,
            None,
            &advertised,
            None,
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await
    }

    #[tokio::test]
    async fn loop_cancel_waits_for_dispatched_write_without_cancelling_another_session() {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let registry = Arc::new(ToolRegistry::new());
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        registry
            .register(Arc::new(DelayedDelegatedWriteTool { started_tx }))
            .await;
        let cancelled_output = temp_dir.path().join("cancelled.txt");
        let unaffected_output = temp_dir.path().join("unaffected.txt");
        let (cancel_tx, cancel_rx) = mpsc::unbounded_channel();
        let (_other_tx, other_rx) = mpsc::unbounded_channel();

        let cancelled_run = tokio::spawn(run_delayed_delegated_write(
            Arc::clone(&registry),
            temp_dir.path().to_path_buf(),
            "cancelled-session".to_string(),
            cancelled_output.clone(),
            150,
            cancel_rx,
        ));
        let unaffected_run = tokio::spawn(run_delayed_delegated_write(
            registry,
            temp_dir.path().to_path_buf(),
            "other-session".to_string(),
            unaffected_output.clone(),
            80,
            other_rx,
        ));

        let mut started_sessions = std::collections::HashSet::new();
        while started_sessions.len() < 2 {
            let session_id =
                tokio::time::timeout(std::time::Duration::from_secs(1), started_rx.recv())
                    .await
                    .expect("both delegated children should start")
                    .expect("child-start channel should stay open");
            started_sessions.insert(session_id);
        }
        assert!(started_sessions.contains("cancelled-session"));
        assert!(started_sessions.contains("other-session"));

        cancel_tx
            .send(LoopInput::Cancel)
            .expect("cancelled session should accept LoopInput::Cancel");

        let cancelled_batch =
            tokio::time::timeout(std::time::Duration::from_secs(1), cancelled_run)
                .await
                .expect("cancelled run should stop promptly")
                .expect("cancelled run task should join");
        let unaffected_batch =
            tokio::time::timeout(std::time::Duration::from_secs(1), unaffected_run)
                .await
                .expect("other session should finish")
                .expect("other session task should join");
        tokio::time::sleep(std::time::Duration::from_millis(170)).await;

        assert!(cancelled_batch.cancelled);
        assert!(!unaffected_batch.cancelled);
        assert_eq!(
            std::fs::read_to_string(cancelled_output)
                .expect("dispatched write should reach its producer-owned result"),
            "delegated mutation"
        );
        assert_eq!(
            std::fs::read_to_string(unaffected_output).expect("other session output should exist"),
            "delegated mutation"
        );
    }

    #[test]
    fn completion_shield_follows_effective_write_policy() {
        let write = AiToolCall {
            id: "write".to_string(),
            name: "write".to_string(),
            arguments: json!({"file_path": "out.txt", "content": "data"}),
        };
        let deferred_write = AiToolCall {
            id: "deferred-write".to_string(),
            name: "tool_search".to_string(),
            arguments: json!({
                "action": "execute",
                "tool": "write",
                "arguments": {"file_path": "out.txt", "content": "data"}
            }),
        };
        let read = AiToolCall {
            id: "read".to_string(),
            name: "read".to_string(),
            arguments: json!({"file_path": "out.txt"}),
        };
        let bash = AiToolCall {
            id: "bash".to_string(),
            name: "bash".to_string(),
            arguments: json!({"command": "sleep 30"}),
        };
        let execute_agent = AiToolCall {
            id: "execute-agent".to_string(),
            name: "agent".to_string(),
            arguments: json!({
                "name": "validator",
                "instructions": "run the validation",
                "capabilities": ["execute"]
            }),
        };
        let legacy_verify_agent = AiToolCall {
            id: "legacy-verify-agent".to_string(),
            name: "agent".to_string(),
            arguments: json!({"agent_type": "verify", "prompt": "validate"}),
        };

        assert!(
            crate::agent::loop_kernel::tool_call_requires_completion_shield(
                &write.name,
                &write.arguments
            )
        );
        assert!(
            crate::agent::loop_kernel::tool_call_requires_completion_shield(
                &deferred_write.name,
                &deferred_write.arguments
            )
        );
        assert!(
            crate::agent::loop_kernel::tool_call_requires_completion_shield(
                &execute_agent.name,
                &execute_agent.arguments
            )
        );
        assert!(
            crate::agent::loop_kernel::tool_call_requires_completion_shield(
                &legacy_verify_agent.name,
                &legacy_verify_agent.arguments
            )
        );
        assert!(
            !crate::agent::loop_kernel::tool_call_requires_completion_shield(
                &read.name,
                &read.arguments
            )
        );
        assert!(
            !crate::agent::loop_kernel::tool_call_requires_completion_shield(
                &bash.name,
                &bash.arguments
            )
        );
    }

    fn create_session_db() -> (TempDir, std::path::PathBuf, String) {
        let temp_dir = TempDir::new().expect("temp dir should be created");
        let db_path = temp_dir.path().join("mitsuro.db");
        let db = Database::new(&db_path).expect("database should initialize");
        let manager = SessionManager::new(db);
        let session_id = manager
            .create_session("approval recovery", Some("gpt-5"), Some("/tmp"))
            .expect("session should be created");
        (temp_dir, db_path, session_id)
    }

    #[test]
    fn approved_tool_recovery_transition_marks_tool_executing_without_pending_prompt() {
        let (_temp_dir, db_path, session_id) = create_session_db();
        let call = AiToolCall {
            id: "call-edit".to_string(),
            name: "edit".to_string(),
            arguments: json!({"file_path": "src/lib.rs"}),
        };
        let partial_assistant = PartialAssistantState {
            citations: Vec::new(),
            text: "I will edit the file.".to_string(),
            thinking: String::new(),
            tool_calls: vec![RecoveryToolCall::from_call_parts(
                &call.id,
                &call.name,
                &call.arguments,
            )],
        };

        persist_pending_tool_approval_recovery(
            &db_path,
            &session_id,
            Some(&partial_assistant),
            &call,
        );
        persist_tool_executing_recovery_after_approval(
            &db_path,
            &session_id,
            Some(&partial_assistant),
            &call,
        );

        let db = Database::new(&db_path).expect("database should reopen");
        let manager = SessionManager::new(db);
        let loaded = manager
            .load_recovery_state(&session_id)
            .expect("recovery load should succeed")
            .expect("recovery state should be present");

        assert_eq!(loaded.status, RecoveryStatus::ToolExecuting);
        assert!(loaded.pending_interactions.is_empty());
        assert_eq!(
            loaded.decision,
            RecoveryDecision::NonResumable {
                reason: RecoveryNonResumableReason::ToolExecutionInProgress
            }
        );
        assert_eq!(
            loaded.partial_assistant.tool_calls[0].arguments.value["file_path"],
            "src/lib.rs"
        );
    }

    #[tokio::test]
    async fn mid_batch_steering_skips_remaining_sequential_tools_without_cancelling() {
        struct SteeringProbeTool {
            name: &'static str,
            hits: Arc<AtomicUsize>,
            steer_tx: Option<mpsc::UnboundedSender<LoopInput>>,
        }

        #[async_trait::async_trait]
        impl crate::tools::registry::Tool for SteeringProbeTool {
            fn name(&self) -> &str {
                self.name
            }

            fn description(&self) -> &str {
                "probe sequential tool execution with steering"
            }

            fn parameters_schema(&self) -> serde_json::Value {
                json!({"type": "object"})
            }

            async fn execute(
                &self,
                _params: serde_json::Value,
                _ctx: &crate::tools::registry::ToolContext,
            ) -> ToolResult {
                self.hits.fetch_add(1, Ordering::SeqCst);
                if let Some(tx) = &self.steer_tx {
                    let _ = tx.send(LoopInput::Steer {
                        pending_id: Some("steer-1".into()),
                        content: vec![Content::text("switch to plan B".into())],
                    });
                }
                ToolResult::success_data(json!({"ran": self.name}))
            }
        }

        let temp_dir = TempDir::new().expect("temp dir");
        let registry = Arc::new(ToolRegistry::new());
        let first_hits = Arc::new(AtomicUsize::new(0));
        let second_hits = Arc::new(AtomicUsize::new(0));
        let (input_tx, input_rx) = mpsc::unbounded_channel();

        // Use write-classified names so they execute sequentially rather than in parallel.
        registry
            .register(Arc::new(SteeringProbeTool {
                name: "probe_first_write",
                hits: Arc::clone(&first_hits),
                steer_tx: Some(input_tx),
            }))
            .await;
        registry
            .register(Arc::new(SteeringProbeTool {
                name: "probe_second_write",
                hits: Arc::clone(&second_hits),
                steer_tx: None,
            }))
            .await;

        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let mut input_inbox = LoopInputInbox::new(input_rx);
        let advertised = HashSet::from([
            "probe_first_write".to_string(),
            "probe_second_write".to_string(),
        ]);
        let calls = vec![
            AiToolCall {
                id: "call-1".into(),
                name: "probe_first_write".into(),
                arguments: json!({}),
            },
            AiToolCall {
                id: "call-2".into(),
                name: "probe_second_write".into(),
                arguments: json!({}),
            },
        ];

        let batch = execute_tools(
            &calls,
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "steer-session",
            &temp_dir.path().join("steer.db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            None,
            None,
            &advertised,
            None,
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!batch.cancelled);
        assert_eq!(first_hits.load(Ordering::SeqCst), 1);
        assert_eq!(second_hits.load(Ordering::SeqCst), 0);
        assert_eq!(batch.results.len(), 2);
        match &batch.results[1] {
            Content::ToolResult {
                tool_use_id,
                output,
                is_error,
            } => {
                assert_eq!(tool_use_id, "call-2");
                assert_eq!(output["error_code"], "skipped_due_to_steering");
                assert_eq!(*is_error, Some(true));
            }
            other => panic!("unexpected second result: {other:?}"),
        }
        // Steering message remains intact in the inbox for the orchestrator to inject.
        assert_eq!(input_inbox.take_steering().len(), 1);
    }

    #[tokio::test]
    async fn child_wake_does_not_preempt_remaining_tool_calls_in_batch() {
        struct ChildWakeProbeTool {
            name: &'static str,
            hits: Arc<AtomicUsize>,
            wake_tx: Option<(mpsc::UnboundedSender<LoopInput>, std::path::PathBuf)>,
        }

        #[async_trait::async_trait]
        impl crate::tools::registry::Tool for ChildWakeProbeTool {
            fn name(&self) -> &str {
                self.name
            }

            fn description(&self) -> &str {
                "probe sequential tool execution with background child wake"
            }

            fn parameters_schema(&self) -> serde_json::Value {
                json!({"type": "object"})
            }

            async fn execute(
                &self,
                _params: serde_json::Value,
                _ctx: &crate::tools::registry::ToolContext,
            ) -> ToolResult {
                self.hits.fetch_add(1, Ordering::SeqCst);
                if let Some((tx, ws)) = &self.wake_tx {
                    let _ = tx.send(LoopInput::ChildWake {
                        pending_id: "child-wake-art".into(),
                        launch_workspace: ws.clone(),
                        content: vec![Content::text("[BACKGROUND AGENT COMPLETE]".into())],
                    });
                }
                ToolResult::success_data(json!({"ran": self.name}))
            }
        }

        let temp_dir = TempDir::new().expect("temp dir");
        let registry = Arc::new(ToolRegistry::new());
        let first_hits = Arc::new(AtomicUsize::new(0));
        let second_hits = Arc::new(AtomicUsize::new(0));
        let (input_tx, input_rx) = mpsc::unbounded_channel();

        registry
            .register(Arc::new(ChildWakeProbeTool {
                name: "probe_first_write",
                hits: Arc::clone(&first_hits),
                wake_tx: Some((input_tx, temp_dir.path().to_path_buf())),
            }))
            .await;
        registry
            .register(Arc::new(ChildWakeProbeTool {
                name: "probe_second_write",
                hits: Arc::clone(&second_hits),
                wake_tx: None,
            }))
            .await;

        let ai_client = Arc::new(AiClient::new(Default::default(), String::new()));
        let process_registry = Arc::new(ProcessRegistry::new());
        let skills_manager = Arc::new(tokio::sync::RwLock::new(SkillsManager::new(
            temp_dir.path().join("skills"),
            None,
        )));
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        let mut input_inbox = LoopInputInbox::new(input_rx);
        let advertised = HashSet::from([
            "probe_first_write".to_string(),
            "probe_second_write".to_string(),
        ]);
        let calls = vec![
            AiToolCall {
                id: "call-1".into(),
                name: "probe_first_write".into(),
                arguments: json!({}),
            },
            AiToolCall {
                id: "call-2".into(),
                name: "probe_second_write".into(),
                arguments: json!({}),
            },
        ];

        let batch = execute_tools(
            &calls,
            &registry,
            &ai_client,
            temp_dir.path(),
            Some(temp_dir.path()),
            &process_registry,
            &skills_manager,
            "wake-session",
            &temp_dir.path().join("wake.db"),
            None,
            PermissionMode::Autonomous,
            WorkMode::Build,
            None,
            &event_tx,
            None,
            &mut input_inbox,
            None,
            None,
            &advertised,
            None,
            None,
            Arc::new(FileObservationTracker::new()),
        )
        .await;

        assert!(!batch.cancelled);
        assert_eq!(first_hits.load(Ordering::SeqCst), 1);
        assert_eq!(second_hits.load(Ordering::SeqCst), 1);
        assert_eq!(batch.results.len(), 2);
        match &batch.results[1] {
            Content::ToolResult {
                tool_use_id,
                is_error,
                ..
            } => {
                assert_eq!(tool_use_id, "call-2");
                assert_ne!(*is_error, Some(true));
            }
            other => panic!("unexpected second result: {other:?}"),
        }
        // ChildWake remains queued in the inbox for the orchestrator to inject on the next turn.
        assert_eq!(input_inbox.take_steering().len(), 1);
    }
}
