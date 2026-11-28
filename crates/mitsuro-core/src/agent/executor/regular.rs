use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, RwLock};
use tokio_util::sync::CancellationToken;

use crate::agent::ProviderCallTraceContext;
use crate::ai::client::AiClient;
use crate::ai::providers::ReasoningEffort;
use crate::ai::types::AiToolCall;
use crate::process::ProcessRegistry;
use crate::skills::SkillsManager;
use crate::storage::{WorkMode, WorkspaceMode};
use crate::tools::registry::{
    FileObservationTracker, PermissionMode, ToolContext, ToolRegistry, ToolResult,
};

use super::super::loop_events::LoopEvent;

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_regular_tool(
    call: &AiToolCall,
    tool_registry: &Arc<ToolRegistry>,
    ai_client: &Arc<AiClient>,
    working_dir: &Path,
    project_dir: Option<&Path>,
    process_registry: &Arc<ProcessRegistry>,
    skills_manager: &Arc<RwLock<SkillsManager>>,
    session_id: &str,
    db_path: &Path,
    user_id: Option<&str>,
    permission_mode: PermissionMode,
    supervised_approval_granted: bool,
    work_mode: WorkMode,
    event_tx: &mpsc::UnboundedSender<LoopEvent>,
    provider_call_trace: Option<&ProviderCallTraceContext>,
    subagent_max_turns_override: Option<usize>,
    delegated_reasoning_effort: Option<ReasoningEffort>,
    execution_tool_allowlist: Option<&HashSet<String>>,
    file_observations: Arc<FileObservationTracker>,
    execution_cancellation: Option<CancellationToken>,
) -> ToolResult {
    let (output_tx, mut output_rx) =
        mpsc::unbounded_channel::<crate::tools::registry::ToolOutputChunk>();

    let forwarder_event_tx = event_tx.clone();
    let forwarder_tool_id = call.id.clone();
    let forwarder_tool_name = call.name.clone();
    let forwarder_handle = tokio::spawn(async move {
        let mut heartbeat_interval = tokio::time::interval(HEARTBEAT_INTERVAL);
        heartbeat_interval.tick().await;

        loop {
            tokio::select! {
                chunk = output_rx.recv() => {
                    match chunk {
                        Some(chunk) => {
                            if !chunk.chunk.is_empty() {
                                let _ = forwarder_event_tx.send(LoopEvent::ToolOutputDelta {
                                    id: forwarder_tool_id.clone(),
                                    delta: chunk.chunk,
                                });
                            }
                            if chunk.is_complete {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = heartbeat_interval.tick() => {
                    let _ = forwarder_event_tx.send(LoopEvent::ToolExecuting {
                        id: forwarder_tool_id.clone(),
                        name: forwarder_tool_name.clone(),
                    });
                }
            }
        }
    });

    let mut ctx = ToolContext {
        working_dir: working_dir.to_path_buf(),
        project_dir: project_dir.map(Path::to_path_buf),
        workspace_mode: if project_dir.is_some() {
            WorkspaceMode::Selected
        } else {
            WorkspaceMode::Neutral
        },
        session_id: Some(session_id.to_string()),
        db_path: Some(db_path.to_path_buf()),
        process_registry: Some(process_registry.clone()),
        plan_mode: work_mode == WorkMode::Plan,
        user_id: user_id.map(ToString::to_string),
        sandbox_root: Some(working_dir.to_path_buf()),
        ..Default::default()
    }
    .with_permission_mode(permission_mode)
    .with_supervised_approval(supervised_approval_granted)
    .with_subagent_max_turns(subagent_max_turns_override)
    .with_delegated_reasoning_effort(delegated_reasoning_effort)
    .with_execution_tool_allowlist(execution_tool_allowlist)
    .with_ai_client(ai_client.clone())
    .with_skills_manager(Arc::clone(skills_manager))
    .with_tool_registry(Arc::clone(tool_registry))
    .with_loop_event_tx(event_tx.clone())
    .with_file_observation_tracker(file_observations)
    .with_output_stream(output_tx, call.id.clone());

    if let Some(cancellation) = execution_cancellation {
        ctx = ctx.with_execution_cancellation(cancellation);
    }

    if let Some(trace) = provider_call_trace {
        ctx = ctx.with_provider_call_trace(trace.clone());
    }

    let result = tool_registry
        .execute(&call.name, call.arguments.clone(), &ctx)
        .await
        .unwrap_or_else(|| {
            ToolResult::error_with_code("unknown_tool", format!("Unknown tool: {}", call.name))
        });

    drop(ctx);
    let _ = forwarder_handle.await;
    result
}

pub(super) fn successful_background_agent_start(call: &AiToolCall, result: &ToolResult) -> bool {
    if call.name != "spawn_agent" || result.is_error {
        return false;
    }

    if call
        .arguments
        .get("background")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        return true;
    }

    let Ok(output) = serde_json::from_str::<serde_json::Value>(&result.output) else {
        return false;
    };
    output
        .get("data")
        .unwrap_or(&output)
        .get("background")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

#[cfg(test)]
mod tests {
    use super::successful_background_agent_start;
    use crate::ai::types::AiToolCall;
    use crate::tools::registry::ToolResult;
    use serde_json::json;

    #[test]
    fn background_spawn_detection_requires_explicit_true_and_success() {
        let bg = AiToolCall {
            id: "spawn-1".into(),
            name: "spawn_agent".into(),
            arguments: json!({"task": "audit crate", "background": true}),
        };
        assert!(successful_background_agent_start(
            &bg,
            &ToolResult::success_data(json!({"child_session_id": "c-1", "background": true}))
        ));
        assert!(!successful_background_agent_start(
            &bg,
            &ToolResult::error("failed")
        ));

        let fg = AiToolCall {
            id: "spawn-2".into(),
            name: "spawn_agent".into(),
            arguments: json!({"task": "audit crate"}),
        };
        assert!(!successful_background_agent_start(
            &fg,
            &ToolResult::success_data(json!({"child_session_id": "c-2"}))
        ));
    }
}
