//! Streaming child-agent runner backed by the canonical `AgenticOrchestrator`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::sync::{mpsc, RwLock};
use tokio_util::sync::CancellationToken;

use crate::agent::loop_events::{LoopEvent, LoopInput, LoopStopReason};
use crate::agent::orchestrator::OrchestratorServices;
use crate::agent::run_spec::{RunProvenance, RunSpecBuilder};
use crate::agent::state::RunBudget;
use crate::agent::AgentCancellation;
use crate::ai::client::{AiClient, AnthropicAdaptiveEffort, CallOptions, CodexReasoningEffort};
use crate::ai::types::{Content, ModelMessage, Role, ThinkingConfig};
use crate::process::ProcessRegistry;
use crate::skills::SkillsManager;
use crate::storage::{Database, SessionManager, SessionType, WorkMode, WorkspaceMode};
use crate::tools::registry::{PermissionMode, ToolOutputChunk, ToolRegistry};

use super::{
    ChildAgentRegistry, ChildAgentStatus, SpawnAgentMode, SpawnAgentModel, SpawnAgentOutput,
    SpawnAgentRequest, WorktreeDiffSummary, WorktreeHandle,
};

/// Minimal universal read-only tools available when `spawn_agent(mode="read")`.
const READ_MODE_TOOLS: &[&str] = &[
    "read",
    "grep",
    "glob",
    "web_search",
    "web_fetch",
    "tool_search",
];

/// Minimal universal coding tools available when `spawn_agent(mode="write")`.
/// Matches the universal parent core without leaking 30+ catalog tools or
/// interactive/recursive tools (`spawn_agent`, `AskUserQuestion`, plan tools).
const WRITE_MODE_TOOLS: &[&str] = &[
    "read",
    "edit",
    "write",
    "bash",
    "glob",
    "grep",
    "web_search",
    "web_fetch",
    "tool_search",
];

/// Execution inputs for a single child-agent run.
pub struct ChildRunParams {
    pub request: SpawnAgentRequest,
    pub child_session_id: String,
    pub parent_session_id: Option<String>,
    pub user_id: Option<String>,
    pub working_dir: PathBuf,
    pub project_dir: Option<PathBuf>,
    pub db_path: PathBuf,
    pub permission_mode: PermissionMode,
    pub parent_allowlist: Option<HashSet<String>>,
    pub subagent_max_turns: Option<usize>,
    pub ai_client: Arc<AiClient>,
    pub tool_registry: Arc<ToolRegistry>,
    pub process_registry: Arc<ProcessRegistry>,
    pub skills_manager: Arc<RwLock<SkillsManager>>,
    pub cancellation: CancellationToken,
    pub parent_cancellation: Option<CancellationToken>,
    pub global_cancellation: AgentCancellation,
    pub output_tx: Option<mpsc::UnboundedSender<ToolOutputChunk>>,
    pub tool_use_id: Option<String>,
    pub registry: Option<ChildAgentRegistry>,
}

/// Create the linked child session row in SQLite before execution starts so
/// foreground and background calls immediately have a durable `child_session_id`.
#[allow(clippy::too_many_arguments)]
pub fn prepare_child_session(
    db_path: &Path,
    parent_session_id: Option<&str>,
    user_id: Option<&str>,
    model_id: &str,
    working_dir: &Path,
    project_dir: Option<&Path>,
    permission_mode: PermissionMode,
    title: &str,
    task: &str,
) -> Result<String> {
    let db = Database::new(db_path).context("open database for child session")?;
    let manager = SessionManager::new(db);
    let clean_title = resolve_child_title(Some(title), title, SpawnAgentMode::Read);
    let working_dir_str = working_dir.to_string_lossy();
    let project_dir_str = project_dir.map(|p| p.to_string_lossy().into_owned());
    let workspace_mode = if project_dir.is_some() {
        WorkspaceMode::Selected
    } else {
        WorkspaceMode::Neutral
    };
    let child_id = manager.create_child_session(
        parent_session_id,
        &clean_title,
        Some(model_id),
        Some(working_dir_str.as_ref()),
        project_dir_str.as_deref(),
        workspace_mode,
        user_id,
        permission_mode,
    )?;
    if !task.trim().is_empty() {
        let content_json = serde_json::json!([{ "type": "text", "text": task }]).to_string();
        if let Err(error) = manager.save_message(&child_id, "user", &content_json) {
            tracing::warn!(
                child_session_id = %child_id,
                %error,
                "Failed to persist initial child agent task message"
            );
        }
    }
    let _ = manager.set_agent_state(&child_id, "streaming");
    Ok(child_id)
}

/// Execute one child agent through the canonical streaming `AgenticOrchestrator`.
pub async fn run_child_agent(params: ChildRunParams) -> SpawnAgentOutput {
    let child_session_id = params.child_session_id.clone();
    let mode = params.request.mode;
    let model = params.request.model;
    let resolved_name = Some(resolve_child_title(
        params.request.name.as_deref(),
        &params.request.task,
        mode,
    ));

    let worktree = if params.request.worktree && mode == SpawnAgentMode::Write {
        match WorktreeHandle::create(params.working_dir.clone(), child_session_id.clone()).await {
            Ok(handle) => Some(handle),
            Err(error) => {
                let err_msg = format!("Failed to create git worktree: {error}");
                if let Some(ref registry) = params.registry {
                    registry.finish(
                        &child_session_id,
                        ChildAgentStatus::Failed,
                        "worktree_error".to_string(),
                        Some(err_msg.clone()),
                        0,
                        0,
                    );
                }
                return SpawnAgentOutput {
                    child_session_id,
                    name: resolved_name,
                    mode,
                    model,
                    success: false,
                    stop_reason: "worktree_error".to_string(),
                    response: String::new(),
                    tool_calls: 0,
                    tokens_used: 0,
                    worktree: None,
                    error: Some(err_msg),
                };
            }
        }
    } else {
        None
    };

    let (run_working_dir, run_project_dir) = if let Some(ref handle) = worktree {
        let wt_root = handle.worktree_path().to_path_buf();
        let wt_wd = handle.working_dir().to_path_buf();
        // RunSpec requires project_dir to sit within working_dir (or equal it).
        (wt_root.clone(), Some(wt_wd.max(wt_root)))
    } else {
        let project_dir = params
            .project_dir
            .clone()
            .filter(|pd| pd.starts_with(&params.working_dir));
        (params.working_dir.clone(), project_dir)
    };

    let allowlist = build_child_tool_allowlist(
        &params.tool_registry,
        mode,
        params.parent_allowlist.as_ref(),
    )
    .await;

    let all_tools = params.tool_registry.get_ai_tools_all().await;
    let child_tools: Vec<_> = all_tools
        .into_iter()
        .filter(|tool| allowlist.contains(&tool.name))
        .collect();

    let (mut call_options, default_max_turns) =
        build_child_call_options(&params.ai_client, model, &child_session_id, child_tools);
    if call_options.tools.as_ref().is_some_and(|t| t.is_empty()) {
        call_options.tools = None;
    }

    let max_turns = params
        .subagent_max_turns
        .map(|limit| limit.min(default_max_turns).max(2))
        .unwrap_or(default_max_turns);

    // The parent already authorized `spawn_agent(mode="write")` if Supervised
    // mode was active; running the child autonomously within its strict tool
    // allowlist avoids interactive approval deadlocks inside nested turns.
    let child_permission = match mode {
        SpawnAgentMode::Read => params.permission_mode,
        SpawnAgentMode::Write => PermissionMode::Autonomous,
    };

    let run_spec = match RunSpecBuilder::new(
        RunProvenance::Delegated,
        child_session_id.clone(),
        run_working_dir.clone(),
        SessionType::Code,
    )
    .project_dir(run_project_dir)
    .permission_mode(child_permission)
    .execution_tool_allowlist(Some(allowlist))
    .run_budget(Some(RunBudget::with_max_turns(max_turns)))
    .user_id(params.user_id.clone())
    .initial_work_mode(WorkMode::Build)
    .mode_aware_code_tools(false)
    .generate_title(false)
    .call_options(call_options)
    .build(&params.ai_client)
    {
        Ok(spec) => spec,
        Err(error) => {
            if let Some(handle) = worktree {
                handle.remove().await;
            }
            let err_msg = format!("Failed to build child run spec: {error}");
            if let Some(ref registry) = params.registry {
                registry.finish(
                    &child_session_id,
                    ChildAgentStatus::Failed,
                    "invalid_run_spec".to_string(),
                    Some(err_msg.clone()),
                    0,
                    0,
                );
            }
            return SpawnAgentOutput {
                child_session_id,
                name: resolved_name,
                mode,
                model,
                success: false,
                stop_reason: "invalid_run_spec".to_string(),
                response: String::new(),
                tool_calls: 0,
                tokens_used: 0,
                worktree: None,
                error: Some(err_msg),
            };
        }
    };

    let services = OrchestratorServices {
        ai_client: Arc::clone(&params.ai_client),
        tool_registry: Arc::clone(&params.tool_registry),
        process_registry: Arc::clone(&params.process_registry),
        db_path: params.db_path.clone(),
        skills_manager: Arc::clone(&params.skills_manager),
    };

    let conversation = vec![
        ModelMessage {
            role: Role::System,
            content: vec![Content::text(child_system_instruction(
                mode,
                model,
                worktree.is_some(),
            ))],
        },
        ModelMessage {
            role: Role::User,
            content: vec![Content::text(params.request.task.clone())],
        },
    ];

    emit_progress(
        params.output_tx.as_ref(),
        params.tool_use_id.as_deref(),
        format!(
            "[spawn_agent:{mode}/{model}] started ({child_session_id})\n",
            mode = mode.as_str(),
            model = model.as_str()
        ),
    );

    let (mut events, inputs) = run_spec.start(services, conversation);

    // Propagate parent, child, or global cancellation directly into the child loop.
    let cancel_inputs = inputs.clone();
    let child_cancel = params.cancellation.clone();
    let parent_cancel = params.parent_cancellation.clone();
    let global_cancel = params.global_cancellation.child_token();
    let cancel_watcher = tokio::spawn(async move {
        tokio::select! {
            _ = child_cancel.cancelled() => {}
            _ = global_cancel.cancelled() => {}
            _ = async {
                if let Some(token) = parent_cancel {
                    token.cancelled().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
        let _ = cancel_inputs.send(LoopInput::Cancel);
    });

    let mut current_turn_text = String::new();
    let mut final_text = String::new();
    let mut tool_calls = 0usize;
    let mut tokens_used = 0usize;
    let mut stop_reason = LoopStopReason::Completed;
    let mut last_error: Option<String> = None;
    let mut tool_step_labels: HashMap<String, String> = HashMap::new();
    let mut emitted_tool_starts: HashSet<String> = HashSet::new();

    while let Some(event) = events.recv().await {
        match event {
            LoopEvent::TextDelta { delta } | LoopEvent::TextDeltaWithCitations { delta, .. } => {
                current_turn_text.push_str(&delta);
            }
            LoopEvent::ToolCallComplete {
                id,
                name,
                arguments,
            } => {
                let label = format_tool_step(&name, &arguments);
                tool_step_labels.insert(id, label);
            }
            LoopEvent::ToolExecuting { id, name } => {
                tool_calls += 1;
                let step = tool_step_labels
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| name.clone());
                emitted_tool_starts.insert(id);
                emit_progress(
                    params.output_tx.as_ref(),
                    params.tool_use_id.as_deref(),
                    format!("· {step}\n"),
                );
                if let Some(ref registry) = params.registry {
                    registry.record_activity(
                        &child_session_id,
                        Some(Some(step.clone())),
                        Some(tool_calls),
                        Some(tokens_used),
                        Some(format!("▸ {step}")),
                    );
                }
            }
            LoopEvent::ToolResult { id, is_error, .. } => {
                let step = tool_step_labels.remove(&id);
                let had_start = emitted_tool_starts.remove(&id);
                if let Some(ref registry) = params.registry {
                    let marker = if is_error { "×" } else { "✓" };
                    let line = step
                        .as_deref()
                        .filter(|_| had_start || is_error)
                        .map(|label| format!("{marker} {label}"));
                    registry.record_activity(
                        &child_session_id,
                        Some(None),
                        Some(tool_calls),
                        Some(tokens_used),
                        line,
                    );
                }
            }
            LoopEvent::ToolApprovalRequired { id, .. } => {
                let approved = mode == SpawnAgentMode::Write;
                let _ = inputs.send(LoopInput::ToolApproval {
                    tool_call_id: id,
                    approved,
                });
            }
            LoopEvent::TurnComplete { .. } => {
                if !current_turn_text.trim().is_empty() {
                    let turn_copy = std::mem::take(&mut current_turn_text);
                    if let Some(ref registry) = params.registry {
                        for line in turn_copy
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .take(4)
                        {
                            registry.record_activity(
                                &child_session_id,
                                None,
                                None,
                                None,
                                Some(format!("assistant: {line}")),
                            );
                        }
                    }
                    final_text = turn_copy;
                } else {
                    current_turn_text.clear();
                }
            }
            LoopEvent::Usage { total_tokens, .. } => {
                tokens_used = tokens_used.max(total_tokens);
                if let Some(ref registry) = params.registry {
                    registry.record_activity(
                        &child_session_id,
                        None,
                        None,
                        Some(tokens_used),
                        None,
                    );
                }
            }
            LoopEvent::Error { error } => {
                last_error = Some(error.clone());
                if let Some(ref registry) = params.registry {
                    registry.record_activity(
                        &child_session_id,
                        Some(None),
                        None,
                        None,
                        Some(format!("× error: {error}")),
                    );
                }
            }
            LoopEvent::Finished {
                stop_reason: reason,
                ..
            } => {
                stop_reason = reason;
                break;
            }
            _ => {}
        }
    }

    cancel_watcher.abort();

    if !current_turn_text.trim().is_empty() {
        final_text = current_turn_text;
    }

    let worktree_summary: Option<WorktreeDiffSummary> = match worktree {
        Some(handle) => match handle.inspect_and_finalize().await {
            Ok(summary) => Some(summary),
            Err(error) => {
                tracing::warn!(child_session_id = %child_session_id, %error, "Failed to finalize child worktree");
                None
            }
        },
        None => None,
    };

    let success = matches!(stop_reason, LoopStopReason::Completed) && last_error.is_none();
    let stop_reason_label = stop_reason_to_str(&stop_reason).to_string();
    let final_status = if matches!(stop_reason, LoopStopReason::UserAbort) {
        ChildAgentStatus::Cancelled
    } else if success {
        ChildAgentStatus::Completed
    } else {
        ChildAgentStatus::Failed
    };
    let final_summary = if !final_text.trim().is_empty() {
        Some(final_text.trim().to_string())
    } else {
        last_error.clone()
    };

    emit_progress(
        params.output_tx.as_ref(),
        params.tool_use_id.as_deref(),
        format!("[spawn_agent] {stop_reason_label} ({tool_calls} tools, {tokens_used} tokens)\n"),
    );
    if let Some(ref registry) = params.registry {
        registry.finish(
            &child_session_id,
            final_status,
            stop_reason_label.clone(),
            final_summary,
            tool_calls,
            tokens_used,
        );
    }

    SpawnAgentOutput {
        child_session_id,
        name: resolved_name,
        mode,
        model,
        success,
        stop_reason: stop_reason_label,
        response: final_text.trim().to_string(),
        tool_calls,
        tokens_used,
        worktree: worktree_summary,
        error: last_error,
    }
}

async fn build_child_tool_allowlist(
    tool_registry: &ToolRegistry,
    mode: SpawnAgentMode,
    parent_allowlist: Option<&HashSet<String>>,
) -> HashSet<String> {
    let desired: &[&str] = match mode {
        SpawnAgentMode::Read => READ_MODE_TOOLS,
        SpawnAgentMode::Write => WRITE_MODE_TOOLS,
    };
    let registered: HashSet<String> = tool_registry
        .get_ai_tools_all()
        .await
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    let mut allowed: HashSet<String> = desired
        .iter()
        .filter(|name| registered.contains(**name))
        .map(|name| (*name).to_string())
        .collect();

    if let Some(parent) = parent_allowlist {
        allowed.retain(|name| parent.contains(name));
    }
    // Hard invariant: children never spawn nested children.
    allowed.remove("spawn_agent");
    allowed
}

fn build_child_call_options(
    ai_client: &AiClient,
    tier: SpawnAgentModel,
    child_session_id: &str,
    tools: Vec<crate::ai::types::AiTool>,
) -> (CallOptions, usize) {
    let mut options = CallOptions {
        tools: (!tools.is_empty()).then_some(tools),
        enable_caching: true,
        session_id: Some(child_session_id.to_string()),
        codex_parallel_tool_calls: true,
        ..Default::default()
    };

    let max_turns = match tier {
        SpawnAgentModel::Fast => {
            options.thinking = None;
            options.codex_reasoning_effort = Some(CodexReasoningEffort::Low);
            options.anthropic_adaptive_effort = Some(AnthropicAdaptiveEffort::Low);
            12
        }
        SpawnAgentModel::Inherit => 20,
        SpawnAgentModel::Oracle => {
            if ai_client.resolved_model().capabilities.supports_thinking {
                options.thinking = Some(ThinkingConfig::default());
            }
            options.codex_reasoning_effort = Some(CodexReasoningEffort::High);
            options.anthropic_adaptive_effort = Some(AnthropicAdaptiveEffort::High);
            25
        }
    };

    (options, max_turns)
}

fn child_system_instruction(
    mode: SpawnAgentMode,
    model: SpawnAgentModel,
    isolated_worktree: bool,
) -> String {
    let mode_line = match mode {
        SpawnAgentMode::Read => {
            "Mode: read-only. Inspect code, search files, and synthesize exact findings without modifying workspace files."
        }
        SpawnAgentMode::Write if isolated_worktree => {
            "Mode: write (isolated git worktree). Make focused edits, run verification commands, and summarize exact changes and check results."
        }
        SpawnAgentMode::Write => {
            "Mode: write. Make focused edits, run verification commands, and report exact changes and check results."
        }
    };
    let tier_line = match model {
        SpawnAgentModel::Fast => "Priority: speed and brevity. Gather the essential answer quickly.",
        SpawnAgentModel::Inherit => "Priority: thorough, accurate execution.",
        SpawnAgentModel::Oracle => {
            "Priority: deep technical rigor. Verify root causes, edge cases, invariants, and architectural trade-offs before concluding."
        }
    };
    format!(
        "[CHILD AGENT]\n{mode_line}\n{tier_line}\nWork autonomously without asking the user questions. Return a direct, structured final response citing concrete file paths, symbols, diffs, or command results."
    )
}

/// Derive a short, stable job/role name for a child subagent.
///
/// Prefers an explicit `name` passed to `spawn_agent` (e.g. `"Villa Environment Auditor"`).
/// When omitted, derives a concise role-like phrase from `task` rather than chopping
/// raw prompt prose with an `"Agent: "` prefix.
pub fn resolve_child_title(name: Option<&str>, task: &str, mode: SpawnAgentMode) -> String {
    if let Some(explicit) = name {
        let cleaned = sanitize_agent_name(explicit, 48);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }

    let first_line = task.lines().next().unwrap_or(task).trim();
    let stripped = strip_task_filler_prefix(first_line);
    let clause = stripped
        .split([':', ';', '\n'])
        .next()
        .unwrap_or(stripped)
        .split(". ")
        .next()
        .unwrap_or(stripped)
        .trim();

    let mut title = String::new();
    for (idx, word) in clause.split_whitespace().enumerate() {
        if idx >= 5 {
            break;
        }
        let sep = usize::from(!title.is_empty());
        if title.chars().count() + sep + word.chars().count() > 42 {
            if title.is_empty() {
                title.extend(word.chars().take(42));
            }
            break;
        }
        if sep == 1 {
            title.push(' ');
        }
        title.push_str(word);
    }

    let cleaned = trim_trailing_stopwords(
        title
            .trim_end_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '-' | '—' | '–'))
            .trim(),
    );
    if !cleaned.is_empty() {
        return capitalize_first(cleaned);
    }

    match mode {
        SpawnAgentMode::Read => "Research Agent".to_string(),
        SpawnAgentMode::Write => "Build Agent".to_string(),
    }
}

fn sanitize_agent_name(raw: &str, max_chars: usize) -> String {
    let first_line = raw.lines().next().unwrap_or(raw).trim();
    let stripped = first_line
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '_'))
        .trim();
    let without_prefix = strip_ascii_prefix_ci(stripped, "agent:")
        .or_else(|| strip_ascii_prefix_ci(stripped, "subagent:"))
        .unwrap_or(stripped)
        .trim();
    let collapsed = without_prefix
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for ch in collapsed.chars().take(max_chars) {
        out.push(ch);
    }
    out.trim_end_matches(|c: char| matches!(c, ',' | '.' | ':' | ';'))
        .trim()
        .to_string()
}

fn strip_ascii_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then_some(&value[prefix.len()..])
}

fn strip_task_filler_prefix(input: &str) -> &str {
    const FILLERS: &[&str] = &[
        "agent:",
        "subagent:",
        "independently ",
        "read-only ",
        "readonly ",
        "please ",
        "carefully ",
        "thoroughly ",
        "perform a ",
        "conduct a ",
        "do a ",
        "run a ",
    ];
    let mut current = input.trim();
    loop {
        let mut matched = false;
        for prefix in FILLERS {
            if let Some(rest) = strip_ascii_prefix_ci(current, prefix) {
                current = rest.trim_start();
                matched = true;
                break;
            }
        }
        if !matched {
            return current;
        }
    }
}

fn trim_trailing_stopwords(text: &str) -> &str {
    const STOPWORDS: &[&str] = &[
        "from", "of", "for", "with", "and", "or", "in", "on", "to", "the", "a", "an", "by", "at",
    ];
    let mut current = text.trim();
    while let Some((head, tail)) = current.rsplit_once(' ') {
        if STOPWORDS.iter().any(|w| tail.eq_ignore_ascii_case(w)) && !head.trim().is_empty() {
            current = head.trim_end();
        } else {
            break;
        }
    }
    current
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(text.len());
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

fn format_tool_step(name: &str, arguments: &serde_json::Value) -> String {
    const TARGET_KEYS: &[&str] = &["command", "file_path", "path", "pattern", "query", "url"];
    let target = TARGET_KEYS
        .iter()
        .find_map(|key| arguments.get(*key).and_then(|v| v.as_str()))
        .map(|s| s.lines().next().unwrap_or_default().trim())
        .filter(|s| !s.is_empty());
    match target {
        Some(target) => {
            let mut short = String::new();
            for ch in target.chars().take(56) {
                short.push(ch);
            }
            if target.chars().count() > 56 {
                short.push('…');
            }
            format!("{name} {short}")
        }
        None => name.to_string(),
    }
}

fn emit_progress(
    output_tx: Option<&mpsc::UnboundedSender<ToolOutputChunk>>,
    tool_use_id: Option<&str>,
    chunk: String,
) {
    let (Some(tx), Some(id)) = (output_tx, tool_use_id) else {
        return;
    };
    let _ = tx.send(ToolOutputChunk {
        tool_use_id: id.to_string(),
        chunk,
        is_complete: false,
        exit_code: None,
    });
}

fn stop_reason_to_str(reason: &LoopStopReason) -> &'static str {
    match reason {
        LoopStopReason::Completed => "completed",
        LoopStopReason::AwaitingInput => "awaiting_input",
        LoopStopReason::Sleeping => "sleeping",
        LoopStopReason::BudgetExhausted => "budget_exhausted",
        LoopStopReason::ProviderError => "provider_error",
        LoopStopReason::LoopGuardTriggered => "loop_guard_triggered",
        LoopStopReason::StreamIdleTimeout => "stream_idle_timeout",
        LoopStopReason::UserAbort => "cancelled",
        LoopStopReason::Pinched => "pinched",
        LoopStopReason::PinchFailed => "pinch_failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::register_all_tools;

    #[tokio::test]
    async fn child_tool_allowlist_stays_minimal_and_never_leaks_catalog() {
        let registry = ToolRegistry::new();
        register_all_tools(&registry).await;

        let read_allowed = build_child_tool_allowlist(&registry, SpawnAgentMode::Read, None).await;
        assert_eq!(read_allowed.len(), 6);
        assert!(read_allowed.contains("read"));
        assert!(read_allowed.contains("tool_search"));
        assert!(!read_allowed.contains("edit"));
        assert!(!read_allowed.contains("bash"));

        let write_allowed =
            build_child_tool_allowlist(&registry, SpawnAgentMode::Write, None).await;
        assert_eq!(write_allowed.len(), 9);
        for expected in [
            "read",
            "edit",
            "write",
            "bash",
            "glob",
            "grep",
            "web_search",
            "web_fetch",
            "tool_search",
        ] {
            assert!(write_allowed.contains(expected), "missing {expected}");
        }
        assert!(!write_allowed.contains("spawn_agent"));
        assert!(!write_allowed.contains("apply_patch"));
        assert!(!write_allowed.contains("browser_check"));
        assert!(!write_allowed.contains("AskUserQuestion"));
    }

    #[test]
    fn resolve_child_title_prefers_explicit_role_name_and_cleans_fallback() {
        assert_eq!(
            resolve_child_title(
                Some("Villa Environment Auditor"),
                "Independently audit the Villa/Terrace environment from source and design intent.",
                SpawnAgentMode::Read,
            ),
            "Villa Environment Auditor"
        );
        assert_eq!(
            resolve_child_title(
                Some("Agent: Quality Gates Auditor"),
                "Audit quality gates",
                SpawnAgentMode::Read,
            ),
            "Quality Gates Auditor"
        );
        assert_eq!(
            resolve_child_title(
                None,
                "Independently audit the Villa/Terrace environment from source and design intent.",
                SpawnAgentMode::Read,
            ),
            "Audit the Villa/Terrace environment"
        );
        assert_eq!(
            resolve_child_title(
                None,
                "Read-only audit of quality gates: releases, evidence and performance",
                SpawnAgentMode::Read,
            ),
            "Audit of quality gates"
        );
        assert_eq!(
            resolve_child_title(None, "   ", SpawnAgentMode::Write),
            "Build Agent"
        );
    }
}
