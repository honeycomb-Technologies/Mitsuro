//! Unified `spawn_agent` tool — delegates focused read/write/oracle/background
//! work to a streaming child `AgenticOrchestrator` persisted as a linked thread.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::agent::subagent::{
    prepare_child_session, resolve_child_title, run_child_agent, ChildAgentRegistry,
    ChildCompletionEvent, ChildRunParams, SpawnAgentMode, SpawnAgentModel, SpawnAgentRequest,
};
use crate::agent::AgentCancellation;
use crate::ai::client::AiClient;
use crate::process::ProcessRegistry;
use crate::skills::SkillsManager;
use crate::tools::registry::Tool;
use crate::tools::{parse_params, ToolContext, ToolResult};

#[derive(Debug, Deserialize)]
struct SpawnAgentParams {
    /// Short, stable role/job name shown in the UI (e.g. "Villa Environment Auditor").
    #[serde(default)]
    name: Option<String>,
    /// Clear objective, relevant files/context, and expected output.
    task: String,
    /// `"read"` (default) for read-only inspection; `"write"` for edits/commands.
    #[serde(default)]
    mode: SpawnAgentMode,
    /// `"inherit"` (default), `"fast"` for low-latency search, or `"oracle"` for deep reasoning.
    #[serde(default)]
    model: SpawnAgentModel,
    /// Run a write child inside an isolated detached git worktree.
    #[serde(default)]
    worktree: bool,
    /// Run asynchronously as a linked child thread and wake the parent on completion.
    #[serde(default)]
    background: bool,
}

/// Lean, streaming child-agent spawner.
pub struct SpawnAgentTool {
    client: Arc<AiClient>,
    cancellation: AgentCancellation,
    registry: ChildAgentRegistry,
}

impl SpawnAgentTool {
    pub fn new(
        client: Arc<AiClient>,
        cancellation: AgentCancellation,
        registry: ChildAgentRegistry,
    ) -> Self {
        Self {
            client,
            cancellation,
            registry,
        }
    }
}

#[async_trait]
impl Tool for SpawnAgentTool {
    fn name(&self) -> &str {
        "spawn_agent"
    }

    fn description(&self) -> &str {
        "Spawn a focused child agent with its own fresh context window. Always give it a concise, stable job `name` (2-4 words, e.g. 'Auth Auditor', 'Test Runner') that identifies its role in the UI. Supports read-only research, write/edit tasks, optional isolated git worktree, model tiers (inherit, fast, oracle), and background execution."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Short, stable role/job name for this subagent shown in the UI (2-4 words, e.g. 'Villa Environment Auditor', 'Quality Gates Auditor'). Never changes while the agent runs."
                },
                "task": {
                    "type": "string",
                    "description": "Clear objective, relevant files/context, and expected output."
                },
                "mode": {
                    "type": "string",
                    "enum": ["read", "write"],
                    "default": "read",
                    "description": "'read' for read-only inspection/research; 'write' for editing files and running commands."
                },
                "model": {
                    "type": "string",
                    "enum": ["inherit", "fast", "oracle"],
                    "default": "inherit",
                    "description": "'inherit' uses the parent model; 'fast' lowers reasoning for speed; 'oracle' escalates reasoning for deep analysis."
                },
                "worktree": {
                    "type": "boolean",
                    "default": false,
                    "description": "Isolate a write child inside a detached git worktree and return its diff + path."
                },
                "background": {
                    "type": "boolean",
                    "default": false,
                    "description": "Run asynchronously as a linked child thread and wake the parent on completion."
                }
            },
            "required": ["task"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params: SpawnAgentParams = match parse_params(params) {
            Ok(parsed) => parsed,
            Err(error) => return error,
        };

        let task = params.task.trim().to_string();
        if task.is_empty() {
            return ToolResult::error_with_code(
                "invalid_task",
                "spawn_agent requires a non-empty `task` description.",
            );
        }

        if ctx.plan_mode && params.mode == SpawnAgentMode::Write {
            return ToolResult::error_with_code(
                "plan_mode_restriction",
                "Cannot spawn a write-mode child agent while plan mode is active. Use mode='read' or exit plan mode first.",
            );
        }

        if params.worktree && params.mode != SpawnAgentMode::Write {
            return ToolResult::error_with_code(
                "invalid_worktree_mode",
                "`worktree: true` is only supported when `mode` is 'write'.",
            );
        }

        let Some(tool_registry) = ctx.tool_registry.clone() else {
            return ToolResult::error_with_code(
                "missing_tool_registry",
                "spawn_agent requires an active tool registry in ToolContext.",
            );
        };

        let ai_client = ctx
            .ai_client
            .clone()
            .unwrap_or_else(|| Arc::clone(&self.client));
        let process_registry = ctx
            .process_registry
            .clone()
            .unwrap_or_else(|| Arc::new(ProcessRegistry::new()));
        let skills_manager = ctx.skills_manager.clone().unwrap_or_else(|| {
            Arc::new(RwLock::new(SkillsManager::with_defaults(&ctx.working_dir)))
        });

        let _ephemeral_db_guard: Option<EphemeralDbGuard>;
        let db_path = match ctx.db_path.clone() {
            Some(path) => {
                _ephemeral_db_guard = None;
                path
            }
            None => {
                let path =
                    std::env::temp_dir().join(format!("mitsuro-child-{}.db", uuid::Uuid::new_v4()));
                _ephemeral_db_guard = if params.background {
                    None
                } else {
                    Some(EphemeralDbGuard(path.clone()))
                };
                path
            }
        };

        let resolved_title = resolve_child_title(params.name.as_deref(), &task, params.mode);

        let child_session_id = match prepare_child_session(
            &db_path,
            ctx.session_id.as_deref(),
            ctx.user_id.as_deref(),
            &ai_client.config().model,
            &ctx.working_dir,
            ctx.project_dir.as_deref(),
            ctx.permission_mode,
            &resolved_title,
            &task,
        ) {
            Ok(id) => id,
            Err(error) => {
                return ToolResult::error_with_code(
                    "child_session_create_failed",
                    format!("Failed to persist linked child session: {error}"),
                );
            }
        };

        let request = SpawnAgentRequest {
            name: Some(resolved_title.clone()),
            task,
            mode: params.mode,
            model: params.model,
            worktree: params.worktree,
            background: params.background,
        };

        let child_token = CancellationToken::new();
        self.registry.register_with_meta(
            child_session_id.clone(),
            ctx.session_id.clone(),
            resolved_title.clone(),
            request.task.clone(),
            request.mode,
            request.model,
            request.background,
            request.worktree,
            child_token.clone(),
        );

        if params.background {
            if !self.registry.has_completion_sender() {
                self.registry.unregister(&child_session_id);
                return ToolResult::error_with_code(
                    "background_unsupported",
                    "Background child execution requires a hosted server runtime. Omit `background: true` to run synchronously.",
                );
            }
            let Some(parent_session_id) = ctx.session_id.clone() else {
                self.registry.unregister(&child_session_id);
                return ToolResult::error_with_code(
                    "session_required",
                    "Background child execution requires a persisted parent session.",
                );
            };

            let registry = self.registry.clone();
            let working_dir = ctx.working_dir.clone();
            let project_dir = ctx.project_dir.clone();
            let user_id = ctx.user_id.clone();
            let child_id_for_task = child_session_id.clone();
            if let Ok(db) = crate::storage::Database::new(&db_path) {
                let _ = crate::storage::SessionWaitStore::new(&db).register(
                    crate::storage::CreateSessionWaitInput {
                        session_id: parent_session_id.clone(),
                        kind: crate::storage::SessionWaitKind::ChildRun,
                        target_id: Some(child_session_id.clone()),
                        wake_at: None,
                        payload_json: Some(
                            json!({
                                "mode": params.mode.as_str(),
                                "model": params.model.as_str(),
                                "worktree": params.worktree
                            })
                            .to_string(),
                        ),
                    },
                );
            }

            let run_params = ChildRunParams {
                request,
                child_session_id: child_session_id.clone(),
                parent_session_id: Some(parent_session_id.clone()),
                user_id: user_id.clone(),
                working_dir: working_dir.clone(),
                project_dir: project_dir.clone(),
                db_path,
                permission_mode: ctx.permission_mode,
                parent_allowlist: ctx.execution_tool_allowlist.clone(),
                subagent_max_turns: ctx.subagent_max_turns,
                ai_client,
                tool_registry,
                process_registry,
                skills_manager,
                cancellation: child_token,
                parent_cancellation: None,
                global_cancellation: self.cancellation.clone(),
                output_tx: None,
                tool_use_id: None,
                registry: Some(registry.clone()),
            };

            tokio::spawn(async move {
                let output = run_child_agent(run_params).await;
                registry.unregister(&child_id_for_task);
                let summary = if !output.response.is_empty() {
                    output.response.clone()
                } else if let Some(err) = output.error.clone() {
                    format!("Child agent failed: {err}")
                } else {
                    format!("Child agent ended with status '{}'.", output.stop_reason)
                };
                registry.notify_completion(ChildCompletionEvent {
                    child_session_id: output.child_session_id,
                    parent_session_id,
                    user_id,
                    working_dir,
                    project_dir,
                    mode: output.mode,
                    model: output.model,
                    success: output.success,
                    stop_reason: output.stop_reason,
                    summary,
                    tool_calls: output.tool_calls,
                    tokens_used: output.tokens_used,
                    worktree: output.worktree,
                });
            });

            return ToolResult::success_data(json!({
                "child_session_id": child_session_id,
                "name": resolved_title,
                "status": "running",
                "background": true,
                "mode": params.mode.as_str(),
                "model": params.model.as_str(),
                "worktree": params.worktree,
                "message": "Child agent launched in background. You will be woken automatically when it completes."
            }));
        }

        let run_params = ChildRunParams {
            request,
            child_session_id: child_session_id.clone(),
            parent_session_id: ctx.session_id.clone(),
            user_id: ctx.user_id.clone(),
            working_dir: ctx.working_dir.clone(),
            project_dir: ctx.project_dir.clone(),
            db_path,
            permission_mode: ctx.permission_mode,
            parent_allowlist: ctx.execution_tool_allowlist.clone(),
            subagent_max_turns: ctx.subagent_max_turns,
            ai_client,
            tool_registry,
            process_registry,
            skills_manager,
            cancellation: child_token,
            parent_cancellation: ctx.execution_cancellation.clone(),
            global_cancellation: self.cancellation.clone(),
            output_tx: ctx.output_tx.clone(),
            tool_use_id: ctx.tool_use_id.clone(),
            registry: Some(self.registry.clone()),
        };

        let output = run_child_agent(run_params).await;
        self.registry.unregister(&child_session_id);

        if output.success {
            ToolResult::success_data(json!(output))
        } else {
            let msg = output
                .error
                .clone()
                .unwrap_or_else(|| format!("Child agent finished with {}", output.stop_reason));
            ToolResult::error_with_details("child_agent_failed", msg, Some(json!(output)), None)
        }
    }
}

struct EphemeralDbGuard(std::path::PathBuf);

impl Drop for EphemeralDbGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let wal = std::path::PathBuf::from(format!("{}-wal", self.0.display()));
        let shm = std::path::PathBuf::from(format!("{}-shm", self.0.display()));
        let _ = std::fs::remove_file(wal);
        let _ = std::fs::remove_file(shm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::client::AiClientConfig;
    use crate::tools::registry::ToolRegistry;

    #[test]
    fn schema_has_expected_fields() {
        let tool = SpawnAgentTool::new(
            Arc::new(AiClient::new(AiClientConfig::default(), String::new())),
            AgentCancellation::new(),
            ChildAgentRegistry::new(),
        );
        assert_eq!(tool.name(), "spawn_agent");
        let schema = tool.parameters_schema();
        let props = schema["properties"].as_object().expect("properties object");
        let keys: std::collections::BTreeSet<&str> = props.keys().map(String::as_str).collect();
        let expected: std::collections::BTreeSet<&str> =
            ["name", "task", "mode", "model", "worktree", "background"]
                .into_iter()
                .collect();
        assert_eq!(keys, expected);
    }

    #[tokio::test]
    async fn rejects_write_mode_in_plan_mode() {
        let tool = SpawnAgentTool::new(
            Arc::new(AiClient::new(AiClientConfig::default(), String::new())),
            AgentCancellation::new(),
            ChildAgentRegistry::new(),
        );
        let ctx = ToolContext {
            plan_mode: true,
            tool_registry: Some(Arc::new(ToolRegistry::new())),
            ..Default::default()
        };
        let result = tool
            .execute(json!({ "task": "edit main.rs", "mode": "write" }), &ctx)
            .await;
        assert!(result.is_error);
        assert!(result.output.contains("plan_mode_restriction"));
    }

    #[tokio::test]
    async fn rejects_worktree_in_read_mode() {
        let tool = SpawnAgentTool::new(
            Arc::new(AiClient::new(AiClientConfig::default(), String::new())),
            AgentCancellation::new(),
            ChildAgentRegistry::new(),
        );
        let ctx = ToolContext {
            tool_registry: Some(Arc::new(ToolRegistry::new())),
            ..Default::default()
        };
        let result = tool
            .execute(
                json!({ "task": "inspect files", "mode": "read", "worktree": true }),
                &ctx,
            )
            .await;
        assert!(result.is_error);
        assert!(result.output.contains("invalid_worktree_mode"));
    }
}
