//! Pure persisted-history projection and Mitsuro tool envelope unwrapping for Rune Desktop.
//!
//! Keeps message reconstruction, tool argument/result normalization, ANSI stripping,
//! secret redaction, and unified diff synthesis completely decoupled from Tokio/HTTP
//! so both live SSE streams and persisted thread loads share one tested boundary.

use mitsuro_ui::{
    ChatTurn, CitationView, NoticeTone, ToolCallStatus, ToolCallView, ToolFamily, TurnRole,
    WorkStep,
};
use serde::Deserialize;
use serde_json::Value;

pub const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_ARG_PREVIEW_CHARS: usize = 1_200;

#[derive(Debug, Deserialize)]
pub struct WireMessage {
    pub role: String,
    pub content: Value,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedToolArgs {
    pub summary: String,
    pub command: Option<String>,
    pub file_path: Option<String>,
    pub synthesized_diff: Option<String>,
    pub additions: Option<usize>,
    pub deletions: Option<usize>,
    pub args_preview: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UnwrappedToolResult {
    pub summary: String,
    pub meta: Option<String>,
    pub file_path: Option<String>,
    pub diff: Option<String>,
    pub output: Option<String>,
    pub additions: Option<usize>,
    pub deletions: Option<usize>,
    pub child_session_id: Option<String>,
}

const BACKGROUND_AGENT_COMPLETE_PREFIX: &str = "[BACKGROUND AGENT COMPLETE]";
const BACKGROUND_PROCESS_COMPLETE_PREFIX: &str = "[BACKGROUND PROCESS COMPLETE]";
const COMPACTION_BOUNDARY_PREFIX: &str = "[COMPACTION_BOUNDARY]";
const COMPACTION_SUMMARY_PREFIX: &str = "# Conversation Compacted";

fn format_compact_tokens_label(tokens: u64) -> String {
    if tokens < 1_000 {
        format!("{tokens}")
    } else if tokens < 10_000 {
        let k = (tokens as f64 / 1_000.0 * 10.0).round() / 10.0;
        let formatted = format!("{k:.1}");
        format!("{}k", formatted.trim_end_matches(".0"))
    } else {
        format!("{}k", (tokens + 500) / 1_000)
    }
}

/// Parse an internal `[COMPACTION_BOUNDARY]` marker persisted with `role = "user"`
/// so Desktop renders a subtle compaction notice instead of raw JSON user bubbles.
pub fn parse_compaction_boundary_text(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix(COMPACTION_BOUNDARY_PREFIX)?.trim();
    if let Ok(json) = serde_json::from_str::<Value>(rest) {
        let before = json.get("tokens_before").and_then(Value::as_u64);
        let after = json.get("tokens_after").and_then(Value::as_u64);
        if let (Some(b), Some(a)) = (before, after) {
            if b > 0 {
                return Some(format!(
                    "Conversation compacted · {} → {} tokens",
                    format_compact_tokens_label(b),
                    format_compact_tokens_label(a)
                ));
            }
        }
    }
    Some("Conversation compacted".to_string())
}

/// Detect the internal `# Conversation Compacted` continuation summary persisted
/// immediately after `[COMPACTION_BOUNDARY]` for the LLM.
pub fn is_compaction_summary_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with(COMPACTION_SUMMARY_PREFIX)
        && (trimmed
            .contains("This session is being continued from a previous conversation that was compacted")
            || trimmed.contains("## Latest User Objective"))
}

fn extract_inline_token<'a>(haystack: &'a str, key: &str) -> Option<&'a str> {
    let idx = haystack.find(key)?;
    let rest = haystack[idx + key.len()..].trim_start();
    let token = rest.split_whitespace().next()?;
    (!token.is_empty()).then_some(token)
}

fn extract_inline_between<'a>(haystack: &'a str, start_key: &str, stop_keys: &[&str]) -> String {
    let Some(idx) = haystack.find(start_key) else {
        return String::new();
    };
    let rest = haystack[idx + start_key.len()..].trim_start();
    let end = stop_keys
        .iter()
        .filter_map(|k| rest.find(k))
        .min()
        .unwrap_or(rest.len());
    rest[..end].trim().to_string()
}

/// Structured metadata parsed from an internal `[BACKGROUND PROCESS COMPLETE]`
/// wake message persisted with `role = "user"` for the LLM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProcessCompletion {
    pub process_id: String,
    pub status: String,
    pub success: bool,
    pub output_preview: String,
}

/// Parse an internal `[BACKGROUND PROCESS COMPLETE]` wake payload so Desktop
/// never renders it as a human user bubble and settles the matching `bash` call.
pub fn parse_process_completion_text(text: &str) -> Option<ParsedProcessCompletion> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix(BACKGROUND_PROCESS_COMPLETE_PREFIX)?;
    let mut process_id = String::new();
    let mut status_line = String::new();
    let mut preview_lines: Vec<&str> = Vec::new();
    let mut in_preview = false;

    if !rest.contains('\n') {
        if let Some(pid) = extract_inline_token(rest, "process_id:") {
            process_id = pid.to_string();
        }
        status_line = extract_inline_between(
            rest,
            "status:",
            &[
                " command:",
                " description:",
                " output_preview:",
                " Continue from this result.",
            ],
        );
        let preview = extract_inline_between(
            rest,
            "output_preview:",
            &[" Continue from this result."],
        );
        if !preview.is_empty() {
            return Some(build_parsed_process_completion(
                process_id,
                status_line,
                preview,
            ));
        }
    } else {
        for raw_line in rest.lines() {
            if in_preview {
                if raw_line.trim().starts_with("Continue from this result.") {
                    break;
                }
                preview_lines.push(raw_line);
                continue;
            }
            let line = raw_line.trim();
            if let Some(val) = line.strip_prefix("process_id:") {
                process_id = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("status:") {
                status_line = val.trim().to_string();
            } else if line == "output_preview:" {
                in_preview = true;
            }
        }
    }

    if process_id.is_empty() {
        return None;
    }

    Some(build_parsed_process_completion(
        process_id,
        status_line,
        preview_lines.join("\n").trim().to_string(),
    ))
}

fn build_parsed_process_completion(
    process_id: String,
    status_line: String,
    output_preview: String,
) -> ParsedProcessCompletion {
    let lower = status_line.to_ascii_lowercase();
    let non_zero_exit = lower
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("exit_code="))
        .and_then(|code| code.parse::<i32>().ok())
        .is_some_and(|code| code != 0);
    let success = lower.starts_with("completed") && !non_zero_exit;

    ParsedProcessCompletion {
        process_id,
        status: if status_line.is_empty() {
            if success { "completed" } else { "failed" }.to_string()
        } else {
            status_line
        },
        success,
        output_preview,
    }
}

pub fn settle_background_process_turn(turns: &mut [ChatTurn], completion: &ParsedProcessCompletion) {
    for turn in turns.iter_mut().rev() {
        if let Some(tool) = turn.tools.iter_mut().find(|t| {
            t.name.eq_ignore_ascii_case("bash")
                && (t
                    .output
                    .as_deref()
                    .is_some_and(|o| o.contains(&completion.process_id))
                    || t.meta
                        .as_deref()
                        .is_some_and(|m| m.contains(&completion.process_id)))
        }) {
            tool.status = if completion.success {
                ToolCallStatus::Completed
            } else {
                ToolCallStatus::Failed
            };
            tool.meta = Some(if completion.success {
                "done".to_string()
            } else {
                "failed".to_string()
            });
            if !completion.output_preview.is_empty() {
                tool.output = Some(format!(
                    "{}\n{}",
                    completion.status, completion.output_preview
                ));
            }
            return;
        }
    }
}

/// Structured metadata parsed from an internal `[BACKGROUND AGENT COMPLETE]`
/// wake message persisted with `role = "user"` for the LLM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedChildCompletion {
    pub child_session_id: String,
    pub mode: String,
    pub model: String,
    pub status: String,
    pub stop_reason: String,
    pub success: bool,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub result: String,
}

/// Parse an internal `[BACKGROUND AGENT COMPLETE]` wake payload so UI surfaces
/// never render it as a human user bubble and can settle the corresponding
/// `spawn_agent` entry.
pub fn parse_child_completion_text(text: &str) -> Option<ParsedChildCompletion> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix(BACKGROUND_AGENT_COMPLETE_PREFIX)?;
    let mut child_session_id = String::new();
    let mut mode = String::new();
    let mut model = String::new();
    let mut status = String::new();
    let mut stop_reason = String::new();
    let mut tool_calls = 0usize;
    let mut tokens_used = 0usize;

    let is_single_line = !rest.contains('\n');
    let (header_block, body_block) = match rest.split_once("\n\n") {
        Some((h, b)) => (h, b),
        None => (rest, ""),
    };

    if is_single_line {
        if let Some(cid) = extract_inline_token(rest, "child_session_id:") {
            child_session_id = cid.to_string();
        }
        if let Some(m) = extract_inline_token(rest, "mode:") {
            mode = m.to_string();
        }
        if let Some(m) = extract_inline_token(rest, "model:") {
            model = m.to_string();
        }
        let raw_status = extract_inline_between(
            rest,
            "status:",
            &[" tool_calls:", " tokens_used:", " Result:", " Error:"],
        );
        if let Some((st, reason)) = raw_status.split_once('(') {
            status = st.trim().to_string();
            stop_reason = reason.trim_end_matches(')').trim().to_string();
        } else {
            status = raw_status;
        }
        if let Some(tc) = extract_inline_token(rest, "tool_calls:") {
            tool_calls = tc.parse().unwrap_or(0);
        }
        if let Some(tok) = extract_inline_token(rest, "tokens_used:") {
            tokens_used = tok.parse().unwrap_or(0);
        }
    } else {
        for line in header_block.lines() {
            let line = line.trim();
            if let Some(val) = line.strip_prefix("child_session_id:") {
                child_session_id = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("mode:") {
                mode = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("model:") {
                model = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("status:") {
                let raw = val.trim();
                if let Some((st, reason)) = raw.split_once('(') {
                    status = st.trim().to_string();
                    stop_reason = reason.trim_end_matches(')').trim().to_string();
                } else {
                    status = raw.to_string();
                }
            } else if let Some(val) = line.strip_prefix("tool_calls:") {
                tool_calls = val.trim().parse().unwrap_or(0);
            } else if let Some(val) = line.strip_prefix("tokens_used:") {
                tokens_used = val.trim().parse().unwrap_or(0);
            }
        }
    }

    if child_session_id.is_empty() {
        return None;
    }

    let body_owned = if is_single_line && body_block.is_empty() {
        let extracted = extract_inline_between(
            rest,
            "Result:",
            &[" Synthesize these findings"],
        );
        if extracted.is_empty() {
            extract_inline_between(rest, "Error:", &[" Synthesize these findings"])
        } else {
            extracted
        }
    } else {
        let body = body_block.trim();
        let body = body
            .strip_prefix("Result:")
            .or_else(|| body.strip_prefix("Error:"))
            .map(str::trim)
            .unwrap_or(body);
        body.split("\n\nSynthesize these findings")
            .next()
            .unwrap_or(body)
            .trim()
            .to_string()
    };
    let result = body_owned;
    let success =
        status.eq_ignore_ascii_case("completed") || status.eq_ignore_ascii_case("success");

    Some(ParsedChildCompletion {
        child_session_id,
        mode,
        model,
        status,
        stop_reason,
        success,
        tool_calls,
        tokens_used,
        result,
    })
}

pub fn settle_background_agent_turn(turns: &mut [ChatTurn], completion: &ParsedChildCompletion) {
    let status_word = if completion.success {
        "completed"
    } else if completion.stop_reason.eq_ignore_ascii_case("cancelled")
        || completion.status.eq_ignore_ascii_case("cancelled")
    {
        "cancelled"
    } else {
        "failed"
    };
    let meta = if completion.tool_calls > 0 {
        format!("{status_word} · {} tools", completion.tool_calls)
    } else {
        status_word.to_string()
    };

    // Pass 1: exact match by `child_session_id` (or output/id containing child_session_id).
    for turn in turns.iter_mut().rev() {
        if let Some(tool) = turn.tools.iter_mut().find(|t| {
            t.child_session_id.as_deref() == Some(completion.child_session_id.as_str())
                || t.id == completion.child_session_id
                || (t.name == "spawn_agent"
                    && t.output
                        .as_deref()
                        .is_some_and(|o| o.contains(&completion.child_session_id)))
        }) {
            tool.child_session_id = Some(completion.child_session_id.clone());
            tool.status = if completion.success {
                ToolCallStatus::Completed
            } else {
                ToolCallStatus::Failed
            };
            tool.meta = Some(meta);
            if !completion.result.is_empty() {
                tool.output = Some(completion.result.clone());
            }
            return;
        }
    }

    // Pass 2: fallback for pre-v0.11.4 persisted runs where `child_session_id` was omitted.
    for turn in turns.iter_mut() {
        if let Some(tool) = turn
            .tools
            .iter_mut()
            .find(|t| t.name == "spawn_agent" && t.child_session_id.is_none())
        {
            tool.child_session_id = Some(completion.child_session_id.clone());
            tool.status = if completion.success {
                ToolCallStatus::Completed
            } else {
                ToolCallStatus::Failed
            };
            tool.meta = Some(meta);
            if !completion.result.is_empty() {
                tool.output = Some(completion.result.clone());
            }
            return;
        }
    }
}

/// Reconstruct rich `ChatTurn` entries from persisted `GET /api/sessions/:id` messages.
///
/// Preserves:
/// - `thinking` and `redacted_thinking` blocks
/// - `tool_use` calls with arguments
/// - `tool_result` outputs (whether stored in `role == "tool"` or `role == "user"` messages)
/// - `text` blocks and inline citations
/// - Multiple consecutive assistant tool-loop messages collapsed into one logical assistant turn
///   until the next human user prompt arrives (never creating phantom empty user bubbles).
pub fn messages_to_turns(messages: &[WireMessage]) -> Vec<ChatTurn> {
    let mut turns: Vec<ChatTurn> = Vec::new();

    for (idx, msg) in messages.iter().enumerate() {
        match msg.role.as_str() {
            "tool" => {
                apply_persisted_tool_results(&mut turns, &msg.content);
            }
            "user" => {
                apply_persisted_tool_results(&mut turns, &msg.content);
                let user_text = extract_message_markdown(&msg.content);
                if user_text.trim().is_empty() {
                    continue;
                }
                if let Some(label) = parse_compaction_boundary_text(&user_text) {
                    turns.push(ChatTurn::notice(
                        format!("hist-compact-{idx}"),
                        label,
                        NoticeTone::Compaction,
                    ));
                    continue;
                }
                if let Some(completion) = parse_child_completion_text(&user_text) {
                    settle_background_agent_turn(&mut turns, &completion);
                    continue;
                }
                if let Some(process_completion) = parse_process_completion_text(&user_text) {
                    settle_background_process_turn(&mut turns, &process_completion);
                    continue;
                }
                turns.push(ChatTurn::user(format!("hist-user-{idx}"), user_text));
            }
            "assistant" => {
                let asst_text = extract_message_markdown(&msg.content);
                if is_compaction_summary_text(&asst_text) {
                    if turns
                        .last()
                        .is_none_or(|t| t.role != TurnRole::Notice || t.notice_tone != NoticeTone::Compaction)
                    {
                        turns.push(ChatTurn::notice(
                            format!("hist-compact-summary-{idx}"),
                            "Conversation compacted",
                            NoticeTone::Compaction,
                        ));
                    }
                    continue;
                }
                project_assistant_message(&mut turns, &msg.content, idx);
            }
            _ => {}
        }
    }

    // Finalize all historical turns and drop completely empty assistant shells.
    turns.retain(|t| {
        !t.markdown.trim().is_empty()
            || t.thinking
                .as_deref()
                .is_some_and(|th| !th.trim().is_empty())
            || !t.tools.is_empty()
            || t.role == TurnRole::Notice
    });
    for turn in &mut turns {
        turn.is_streaming = false;
        for tool in &mut turn.tools {
            if tool.status == ToolCallStatus::Running {
                tool.status = ToolCallStatus::Completed;
            }
        }
    }
    turns
}

fn ensure_assistant_turn(turns: &mut Vec<ChatTurn>, idx: usize) -> &mut ChatTurn {
    let reuse_last = turns.last().is_some_and(|t| t.role == TurnRole::Assistant);
    if !reuse_last {
        turns.push(ChatTurn::assistant(format!("hist-asst-{idx}")));
    }
    turns.last_mut().expect("assistant turn just ensured")
}

fn project_assistant_message(turns: &mut Vec<ChatTurn>, content: &Value, idx: usize) {
    match content {
        Value::String(s) => {
            if !s.trim().is_empty() {
                let turn = ensure_assistant_turn(turns, idx);
                append_markdown(&mut turn.markdown, s);
            }
        }
        Value::Array(blocks) => {
            for (bidx, block) in blocks.iter().enumerate() {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "text" => {
                        if let Some(txt) = block.get("text").and_then(Value::as_str) {
                            if !txt.trim().is_empty() {
                                let turn = ensure_assistant_turn(turns, idx);
                                append_markdown(&mut turn.markdown, txt);
                                for cit in extract_citations_from_value(block.get("citations")) {
                                    if !turn.citations.iter().any(|c| c.url == cit.url) {
                                        turn.citations.push(cit);
                                    }
                                }
                            }
                        }
                    }
                    "thinking" => {
                        if let Some(thought) = block.get("thinking").and_then(Value::as_str) {
                            let trimmed = thought.trim();
                            if !trimmed.is_empty() {
                                let turn = ensure_assistant_turn(turns, idx);
                                let slot = turn.thinking.get_or_insert_with(String::new);
                                if !slot.is_empty() {
                                    slot.push_str("\n\n");
                                }
                                slot.push_str(trimmed);
                                turn.work_steps.push(WorkStep::Thought {
                                    id: format!("hist-thought-{idx}-{bidx}"),
                                    content: trimmed.to_string(),
                                });
                            }
                        }
                    }
                    "redacted_thinking" => {
                        let turn = ensure_assistant_turn(turns, idx);
                        let slot = turn.thinking.get_or_insert_with(String::new);
                        if slot.is_empty() {
                            slot.push_str("[Extended reasoning redacted by provider]");
                        }
                    }
                    "tool_use" => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("hist-tool-{idx}-{bidx}"));
                        let name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .to_string();
                        let input = block.get("input").unwrap_or(&Value::Null);
                        let parsed = parse_tool_arguments(&name, input);
                        let turn = ensure_assistant_turn(turns, idx);
                        let mut view =
                            ToolCallView::new(id, &name, ToolCallStatus::Completed, parsed.summary);
                        view.command = parsed.command;
                        view.file_path = parsed.file_path;
                        view.diff = parsed.synthesized_diff;
                        view.additions = parsed.additions;
                        view.deletions = parsed.deletions;
                        view.args_preview = parsed.args_preview;
                        if let (Some(a), Some(d)) = (view.additions, view.deletions) {
                            if a > 0 || d > 0 {
                                view.meta = Some(format!("+{a} -{d}"));
                            }
                        }
                        if let Some(existing) = turn.tools.iter_mut().find(|t| t.id == view.id) {
                            *existing = view;
                        } else {
                            let tid = view.id.clone();
                            turn.tools.push(view);
                            turn.work_steps.push(WorkStep::Tool { tool_id: tid });
                        }
                    }
                    "tool_result" => {
                        apply_single_tool_result(turns, block);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn apply_persisted_tool_results(turns: &mut [ChatTurn], content: &Value) {
    if let Value::Array(blocks) = content {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                apply_single_tool_result(turns, block);
            }
        }
    }
}

fn apply_single_tool_result(turns: &mut [ChatTurn], block: &Value) {
    let Some(tool_use_id) = block
        .get("tool_use_id")
        .or_else(|| block.get("id"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let is_error = block
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let output_val = block
        .get("output")
        .or_else(|| block.get("content"))
        .unwrap_or(&Value::Null);

    // Find the matching tool call scanning backwards (most recent turn first).
    for turn in turns.iter_mut().rev() {
        if let Some(tool) = turn.tools.iter_mut().find(|t| t.id == tool_use_id) {
            let unwrapped = unwrap_tool_result(&tool.name, output_val, is_error);
            apply_unwrapped_result_to_tool(tool, unwrapped, is_error);
            return;
        }
    }
}

pub fn apply_unwrapped_result_to_tool(
    tool: &mut ToolCallView,
    unwrapped: UnwrappedToolResult,
    is_error: bool,
) {
    tool.status = if is_error {
        ToolCallStatus::Failed
    } else {
        ToolCallStatus::Completed
    };
    if tool.file_path.is_none() {
        tool.file_path = unwrapped.file_path;
    }
    if tool.child_session_id.is_none() && unwrapped.child_session_id.is_some() {
        tool.child_session_id = unwrapped.child_session_id;
    }
    if unwrapped.diff.is_some() {
        tool.diff = unwrapped.diff;
    }
    if unwrapped.additions.is_some() || unwrapped.deletions.is_some() {
        tool.additions = unwrapped.additions;
        tool.deletions = unwrapped.deletions;
    }
    if let Some(meta) = unwrapped.meta {
        tool.meta = Some(meta);
    } else if let (Some(a), Some(d)) = (tool.additions, tool.deletions) {
        if a > 0 || d > 0 {
            tool.meta = Some(format!("+{a} -{d}"));
        }
    }
    if let Some(out) = unwrapped.output {
        if !out.trim().is_empty() {
            // Preserve a longer live-streamed bash transcript over a truncated final preview.
            let keep_existing = tool.family == ToolFamily::Bash
                && tool
                    .output
                    .as_deref()
                    .is_some_and(|cur| cur.len() > out.len() && cur.contains(out.trim()));
            if !keep_existing {
                tool.output = Some(bound_utf8(&out, MAX_TOOL_OUTPUT_BYTES));
            }
        }
    }
    if tool.summary.trim().is_empty() || tool.summary == "preparing…" || tool.summary == "running…"
    {
        if !unwrapped.summary.trim().is_empty() {
            tool.summary = unwrapped.summary;
        } else if let Some(ref path) = tool.file_path {
            tool.summary = short_path(path, 52);
        } else if let Some(ref cmd) = tool.command {
            tool.summary = first_line_bounded(cmd, 72);
        } else {
            tool.summary = if is_error { "failed" } else { "completed" }.to_string();
        }
    }
}

/// Extract clean structured target, command, file path, optional diff, and redacted preview
/// from a tool's JSON arguments (both live `tool_call_complete` and persisted `tool_use`).
pub fn parse_tool_arguments(name: &str, args: &Value) -> ParsedToolArgs {
    let family = ToolFamily::from_name(name);
    let lower = name.to_ascii_lowercase();

    let command = str_field(args, &["command", "cmd"]).map(sanitize_terminal_text);
    let file_path = str_field(args, &["file_path", "path", "target_file"]).map(ToOwned::to_owned);

    let summary = if matches!(
        lower.as_str(),
        "askuserquestion" | "planconfirm" | "plan_confirm"
    ) {
        String::new()
    } else if lower == "tool_search"
        && str_field(args, &["action"]).is_some_and(|a| a.eq_ignore_ascii_case("execute"))
    {
        let target_tool = str_field(args, &["tool", "name"]).unwrap_or("tool");
        let inner = args.get("arguments").unwrap_or(&Value::Null);
        let inner_action = str_field(inner, &["action"]);
        let inner_detail = str_field(inner, &["pattern", "query", "url", "path", "file_path"]);
        let mut parts = vec![target_tool];
        if let Some(a) = inner_action {
            parts.push(a);
        }
        if let Some(d) = inner_detail {
            parts.push(d);
        }
        first_line_bounded(&parts.join(" "), 72)
    } else if matches!(lower.as_str(), "spawn_agent" | "agent") {
        str_field(args, &["name", "title", "task", "description", "prompt"])
            .map(|s| first_line_bounded(s, 72))
            .unwrap_or_default()
    } else if let Some(ref cmd) = command {
        str_field(args, &["description"])
            .map(|d| first_line_bounded(d, 72))
            .unwrap_or_else(|| first_line_bounded(cmd, 72))
    } else if let Some(ref path) = file_path {
        short_path(path, 52)
    } else if let Some(s) = str_field(
        args,
        &[
            "pattern",
            "query",
            "task",
            "description",
            "prompt",
            "url",
            "name",
            "agent_type",
        ],
    ) {
        first_line_bounded(s, 72)
    } else {
        first_scalar_summary(args)
    };

    // Synthesize unified diff for edit/write/apply_patch arguments when available.
    let (synthesized_diff, additions, deletions) = if family == ToolFamily::Edit {
        if let Some(patch) = str_field(args, &["patch", "diff"]) {
            let clean = sanitize_terminal_text(patch);
            let (a, d) = count_diff_stats(&clean);
            (
                Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES)),
                Some(a),
                Some(d),
            )
        } else {
            let old = str_field(args, &["old_string", "old_str"]);
            let new = str_field(args, &["new_string", "new_str", "content"]);
            match (old, new) {
                (Some(o), Some(n)) if o != n => {
                    let diff = synthesize_simple_diff(o, n);
                    let (a, d) = count_diff_stats(&diff);
                    (
                        Some(bound_utf8(&diff, MAX_TOOL_OUTPUT_BYTES)),
                        Some(a),
                        Some(d),
                    )
                }
                (None, Some(n))
                    if matches!(lower.as_str(), "write" | "write_file") && !n.is_empty() =>
                {
                    let diff = synthesize_simple_diff("", n);
                    let (a, d) = count_diff_stats(&diff);
                    (
                        Some(bound_utf8(&diff, MAX_TOOL_OUTPUT_BYTES)),
                        Some(a),
                        Some(d),
                    )
                }
                _ => (None, None, None),
            }
        }
    } else {
        (None, None, None)
    };

    let args_preview = format_redacted_args_preview(args);

    ParsedToolArgs {
        summary,
        command,
        file_path,
        synthesized_diff,
        additions,
        deletions,
        args_preview,
    }
}

/// Unwrap Mitsuro's tool result envelope (raw string, `{ ok, data, diff, error }`,
/// or history wrapper `{ tool, retention, summary, is_error, result }`).
pub fn unwrap_tool_result(tool_name: &str, raw: &Value, is_error: bool) -> UnwrappedToolResult {
    // Parse JSON string payloads so live `tool_result` (string) and persisted `Value` share one path.
    let parsed_owned: Option<Value> = raw.as_str().and_then(|s| {
        let trimmed = s.trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            serde_json::from_str::<Value>(trimmed).ok()
        } else {
            None
        }
    });
    let value = parsed_owned.as_ref().unwrap_or(raw);

    if let Some(plain) = value.as_str() {
        let clean = sanitize_terminal_text(plain);
        return build_plain_result(tool_name, &clean, is_error);
    }

    // Peel history wrapper `{ tool?, retention?, summary?, is_error?, result }`.
    let outer_summary = value
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let inner = peel_history_wrapper(value).unwrap_or(value);
    if let Some(plain) = inner.as_str() {
        let clean = sanitize_terminal_text(plain);
        let mut res = build_plain_result(tool_name, &clean, is_error);
        if res.summary.is_empty() {
            if let Some(sum) = outer_summary {
                res.summary = sum;
            }
        }
        return res;
    }

    let data = inner.get("data").or_else(|| inner.get("result"));
    let family = ToolFamily::from_name(tool_name);
    let file_path = first_str(inner, data, &["file_path", "path"]).map(ToOwned::to_owned);
    let child_session_id =
        first_str(inner, data, &["child_session_id", "childSessionId"]).map(ToOwned::to_owned);

    let mut out = UnwrappedToolResult {
        file_path,
        child_session_id,
        ..Default::default()
    };

    match family {
        ToolFamily::Edit => {
            if let Some(diff_raw) = first_str(inner, data, &["diff", "diff_preview", "patch"]) {
                let clean = sanitize_terminal_text(diff_raw);
                let (a, d) = count_diff_stats(&clean);
                out.diff = Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES));
                out.additions = Some(a);
                out.deletions = Some(d);
                if a > 0 || d > 0 {
                    out.meta = Some(format!("+{a} -{d}"));
                }
            } else if let Some(content) = first_str(inner, data, &["content"]) {
                let clean = sanitize_terminal_text(content);
                out.output = Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES));
            }
            if let Some(msg) = first_str(inner, data, &["message", "error"]) {
                out.summary = first_line_bounded(&sanitize_terminal_text(msg), 80);
                if out.diff.is_none() && out.output.is_none() {
                    out.output = Some(sanitize_terminal_text(msg));
                }
            }
        }
        ToolFamily::Bash => {
            let exit_code = data
                .and_then(|d| d.get("exit_code"))
                .or_else(|| inner.get("exit_code"))
                .and_then(Value::as_i64);
            let process_id = first_str(inner, data, &["process_id", "processId"]);
            if let Some(code) = exit_code {
                out.meta = Some(format!("exit {code}"));
            } else if let Some(pid) = process_id {
                out.meta = Some(format!("bg · {pid}"));
            }
            if let Some(body) = first_str(
                inner,
                data,
                &[
                    "output",
                    "output_preview",
                    "stdout",
                    "stderr",
                    "error",
                    "message",
                ],
            ) {
                let clean = sanitize_terminal_text(body);
                out.summary = first_line_bounded(&clean, 80);
                out.output = Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES));
            }
        }
        ToolFamily::Read => {
            let lines_ret = data
                .and_then(|d| d.get("lines_returned"))
                .or_else(|| inner.get("lines_returned"))
                .and_then(Value::as_u64);
            let total_lines = data
                .and_then(|d| d.get("total_lines"))
                .or_else(|| inner.get("total_lines"))
                .and_then(Value::as_u64);
            if let Some(n) = lines_ret.or(total_lines) {
                out.meta = Some(format!("{n} lines"));
            }
            if let Some(content) =
                first_str(inner, data, &["content", "output", "error", "message"])
            {
                let clean = sanitize_terminal_text(content);
                out.output = Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES));
            }
        }
        ToolFamily::Agent => {
            let src = data.unwrap_or(inner);
            let tool_calls = src.get("tool_calls").and_then(Value::as_u64);
            let tokens = src.get("tokens_used").and_then(Value::as_u64);
            if let (Some(tc), Some(tk)) = (tool_calls, tokens) {
                out.meta = Some(format!("{tc} tools · {}", compact_count(tk as usize)));
            }
            if let Some(body) = first_str(
                inner,
                data,
                &["response", "summary", "error", "message", "output"],
            ) {
                let clean = sanitize_terminal_text(body);
                out.summary = first_line_bounded(&clean, 80);
                out.output = Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES));
            }
        }
        ToolFamily::Search | ToolFamily::Generic => {
            if let Some(body) = first_str(
                inner,
                data,
                &[
                    "output",
                    "output_preview",
                    "content",
                    "preview",
                    "text",
                    "message",
                    "error",
                ],
            ) {
                let clean = sanitize_terminal_text(body);
                let line_count = clean.lines().filter(|l| !l.trim().is_empty()).count();
                if family == ToolFamily::Search && line_count > 1 {
                    out.meta = Some(format!("{line_count} lines"));
                }
                out.summary = first_line_bounded(&clean, 80);
                out.output = Some(bound_utf8(&clean, MAX_TOOL_OUTPUT_BYTES));
            } else if let Some(matches) = data
                .and_then(|d| d.get("matches").or_else(|| d.get("files")))
                .and_then(Value::as_array)
            {
                let rendered = matches
                    .iter()
                    .take(80)
                    .map(|item| match item {
                        Value::String(s) => s.clone(),
                        other => compact_json_line(other),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                out.meta = Some(format!("{} matches", matches.len()));
                out.summary = format!("{} matches", matches.len());
                if !rendered.is_empty() {
                    out.output = Some(bound_utf8(&rendered, MAX_TOOL_OUTPUT_BYTES));
                }
            } else if let Some(err) = inner
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(Value::as_str)
            {
                let clean = sanitize_terminal_text(err);
                out.summary = first_line_bounded(&clean, 80);
                out.output = Some(clean);
            } else if !inner.is_null() {
                let pretty =
                    serde_json::to_string_pretty(data.unwrap_or(inner)).unwrap_or_default();
                if !pretty.is_empty() && pretty != "{}" && pretty != "null" {
                    out.summary = first_line_bounded(&pretty, 80);
                    out.output = Some(bound_utf8(&pretty, MAX_TOOL_OUTPUT_BYTES));
                }
            }
        }
    }

    if out.summary.is_empty() {
        if let Some(sum) = outer_summary {
            out.summary = first_line_bounded(&sum, 80);
            if out.output.is_none() && out.diff.is_none() {
                out.output = Some(sum);
            }
        } else if is_error {
            out.summary = "failed".to_string();
        }
    }

    out
}

fn build_plain_result(tool_name: &str, clean: &str, is_error: bool) -> UnwrappedToolResult {
    let family = ToolFamily::from_name(tool_name);
    let mut out = UnwrappedToolResult::default();
    if family == ToolFamily::Edit && looks_like_unified_diff(clean) {
        let (a, d) = count_diff_stats(clean);
        out.diff = Some(bound_utf8(clean, MAX_TOOL_OUTPUT_BYTES));
        out.additions = Some(a);
        out.deletions = Some(d);
        if a > 0 || d > 0 {
            out.meta = Some(format!("+{a} -{d}"));
        }
    } else if !clean.trim().is_empty() {
        out.output = Some(bound_utf8(clean, MAX_TOOL_OUTPUT_BYTES));
    }
    out.summary = if clean.trim().is_empty() {
        if is_error { "failed" } else { "completed" }.to_string()
    } else {
        first_line_bounded(clean, 80)
    };
    out
}

fn peel_history_wrapper(value: &Value) -> Option<&Value> {
    let result = value.get("result")?;
    let looks_like = value.get("retention").is_some()
        || value.get("tool").is_some()
        || (value.get("summary").is_some() && value.get("is_error").is_some());
    looks_like.then_some(result)
}

fn first_str<'a>(root: &'a Value, data: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = data
            .and_then(|d| d.get(*key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
        if let Some(s) = root
            .get(*key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
    }
    None
}

fn str_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = value
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
    }
    None
}

fn first_scalar_summary(args: &Value) -> String {
    let Some(map) = args.as_object() else {
        return String::new();
    };
    for (k, v) in map {
        if is_sensitive_key(k) {
            continue;
        }
        if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return first_line_bounded(s, 72);
        }
    }
    String::new()
}

fn format_redacted_args_preview(args: &Value) -> Option<String> {
    let map = args.as_object()?;
    if map.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    for (k, v) in map {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "old_string" | "new_string" | "old_str" | "new_str" | "content" | "patch" | "diff"
        ) {
            continue;
        }
        let val_str = if is_sensitive_key(k) {
            "[redacted]".to_string()
        } else {
            match v {
                Value::String(s) => first_line_bounded(&sanitize_terminal_text(s), 140),
                other => first_line_bounded(&other.to_string(), 140),
            }
        };
        lines.push(format!("{k}: {val_str}"));
    }
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    Some(joined.chars().take(MAX_ARG_PREVIEW_CHARS).collect())
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "authorization",
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub fn extract_citations_from_value(value: Option<&Value>) -> Vec<CitationView> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?.trim().to_string();
            if url.is_empty() {
                return None;
            }
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| short_url_host(&url));
            let cited_text = item
                .get("cited_text")
                .and_then(Value::as_str)
                .map(|s| first_line_bounded(s, 140))
                .filter(|s| !s.is_empty());
            Some(CitationView {
                title,
                url,
                cited_text,
            })
        })
        .collect()
}

fn short_url_host(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(url)
        .to_string()
}

pub fn extract_message_markdown(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "text" {
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn append_markdown(target: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if !target.is_empty() && !target.ends_with('\n') {
        target.push_str("\n\n");
    }
    target.push_str(piece);
}

pub fn looks_like_unified_diff(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("@@ ")
            || line.starts_with("diff --git ")
            || line.starts_with("*** Update File:")
            || line.starts_with("--- ")
    })
}

/// Produce a clean line-level unified-style diff from `old` and `new` strings
/// when a tool call carries `old_string`/`new_string` or `write` content.
pub fn synthesize_simple_diff(old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = if old.is_empty() {
        Vec::new()
    } else {
        old.lines().collect()
    };
    let new_lines: Vec<&str> = if new.is_empty() {
        Vec::new()
    } else {
        new.lines().collect()
    };

    // Trim matching prefix & suffix so focused edits stay crisp and readable.
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx_before = prefix.saturating_sub(2);
    let old_mid_end = old_lines.len() - suffix;
    let new_mid_end = new_lines.len() - suffix;
    let ctx_after_end = (old_mid_end + 2).min(old_lines.len());

    let mut out = String::new();
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        ctx_before + 1,
        (old_mid_end - ctx_before) + (ctx_after_end - old_mid_end),
        ctx_before + 1,
        (new_mid_end - ctx_before) + (ctx_after_end - old_mid_end)
    ));
    for line in &old_lines[ctx_before..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_mid_end] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_mid_end] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_mid_end..ctx_after_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn count_diff_stats(diff: &str) -> (usize, usize) {
    let mut adds = 0usize;
    let mut dels = 0usize;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") || line.starts_with("***") {
            continue;
        }
        if line.starts_with('+') {
            adds += 1;
        } else if line.starts_with('-') {
            dels += 1;
        }
    }
    (adds, dels)
}

/// Strip ANSI CSI/OSC escape codes and normalize `\r` progress overwrites.
pub fn sanitize_terminal_text(input: &str) -> String {
    #[derive(Clone, Copy)]
    enum Mode {
        Text,
        Esc,
        Csi,
        Osc,
        OscEsc,
    }
    let mut mode = Mode::Text;
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match mode {
            Mode::Text => match ch {
                '\u{1b}' => mode = Mode::Esc,
                '\r' => {
                    if let Some(pos) = out.rfind('\n') {
                        out.truncate(pos + 1);
                    } else {
                        out.clear();
                    }
                }
                '\n' | '\t' => out.push(ch),
                c if c.is_control() => {}
                c => out.push(c),
            },
            Mode::Esc => {
                mode = match ch {
                    '[' => Mode::Csi,
                    ']' => Mode::Osc,
                    _ => Mode::Text,
                };
            }
            Mode::Csi => {
                if ('@'..='~').contains(&ch) {
                    mode = Mode::Text;
                }
            }
            Mode::Osc => match ch {
                '\u{7}' => mode = Mode::Text,
                '\u{1b}' => mode = Mode::OscEsc,
                _ => {}
            },
            Mode::OscEsc => {
                mode = if ch == '\\' { Mode::Text } else { Mode::Osc };
            }
        }
    }
    out
}

pub fn bound_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let marker = "\n… output truncated …\n";
    let budget = max_bytes.saturating_sub(marker.len());
    let head_len = floor_char_boundary(text, budget / 3);
    let tail_start = ceil_char_boundary(text, text.len().saturating_sub(budget - budget / 3));
    let mut out = String::with_capacity(max_bytes);
    out.push_str(&text[..head_len]);
    out.push_str(marker);
    out.push_str(&text[tail_start..]);
    out
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

pub fn short_path(path: &str, max_chars: usize) -> String {
    let cleaned = path.trim();
    if cleaned.chars().count() <= max_chars {
        return cleaned.to_string();
    }
    let parts: Vec<&str> = cleaned.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        let tail = format!("…/{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]);
        if tail.chars().count() <= max_chars {
            return tail;
        }
    }
    let skip = cleaned
        .chars()
        .count()
        .saturating_sub(max_chars.saturating_sub(1));
    format!("…{}", cleaned.chars().skip(skip).collect::<String>())
}

pub fn first_line_bounded(text: &str, max_chars: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= max_chars {
        line.to_string()
    } else {
        format!(
            "{}…",
            line.chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    }
}

fn compact_json_line(v: &Value) -> String {
    if let Some(path) = v.get("path").and_then(Value::as_str) {
        if let Some(line) = v.get("line").and_then(Value::as_u64) {
            let snippet = v
                .get("text")
                .or_else(|| v.get("content"))
                .and_then(Value::as_str)
                .unwrap_or("");
            return format!("{path}:{line}  {}", snippet.trim());
        }
        return path.to_string();
    }
    first_line_bounded(&v.to_string(), 120)
}

fn compact_count(n: usize) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M tok", n as f32 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k tok", n as f32 / 1_000.0)
    } else {
        format!("{n} tok")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn persisted_history_preserves_thinking_tools_and_skips_phantom_user_tool_results() {
        let messages = vec![
            WireMessage {
                role: "user".into(),
                content: json!([{"type": "text", "text": "Fix the composer bar"}]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([
                    {"type": "thinking", "thinking": "Inspect composer.rs first."},
                    {
                        "type": "tool_use",
                        "id": "call-edit-1",
                        "name": "edit",
                        "input": {
                            "file_path": "crates/mitsuro-ui/src/view/composer.rs",
                            "old_string": "let h = 32.0;",
                            "new_string": "let h = 30.0;\nlet gap = 6.0;"
                        }
                    }
                ]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([
                    {
                        "type": "tool_result",
                        "tool_use_id": "call-edit-1",
                        "is_error": false,
                        "output": {
                            "tool": "edit",
                            "retention": "summary",
                            "summary": "Edited composer.rs",
                            "is_error": false,
                            "result": {
                                "ok": true,
                                "data": {
                                    "file_path": "crates/mitsuro-ui/src/view/composer.rs",
                                    "diff": "@@ -1,1 +1,2 @@\n-let h = 32.0;\n+let h = 30.0;\n+let gap = 6.0;\n"
                                }
                            }
                        }
                    }
                ]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([
                    {"type": "text", "text": "Updated the composer bar height and spacing."}
                ]),
            },
        ];

        let turns = messages_to_turns(&messages);
        assert_eq!(
            turns.len(),
            2,
            "tool_result user message must not create a 3rd turn"
        );
        assert_eq!(turns[0].role, TurnRole::User);
        assert_eq!(turns[0].markdown, "Fix the composer bar");

        let asst = &turns[1];
        assert_eq!(asst.role, TurnRole::Assistant);
        assert_eq!(asst.thinking.as_deref(), Some("Inspect composer.rs first."));
        assert_eq!(
            asst.markdown,
            "Updated the composer bar height and spacing."
        );
        assert_eq!(asst.tools.len(), 1);
        let tool = &asst.tools[0];
        assert_eq!(tool.family, ToolFamily::Edit);
        assert_eq!(tool.status, ToolCallStatus::Completed);
        assert_eq!(tool.additions, Some(2));
        assert_eq!(tool.deletions, Some(1));
        assert_eq!(tool.meta.as_deref(), Some("+2 -1"));
        assert!(tool
            .diff
            .as_deref()
            .unwrap_or("")
            .contains("+let h = 30.0;"));
    }

    #[test]
    fn sanitizes_ansi_and_redacts_secrets_in_args() {
        assert_eq!(
            sanitize_terminal_text("old\r\u{1b}[32mok\u{1b}[0m\nline2"),
            "ok\nline2"
        );
        let parsed = parse_tool_arguments(
            "bash",
            &json!({"command": "cargo test", "api_key": "sk-secret-123"}),
        );
        assert_eq!(parsed.summary, "cargo test");
        assert!(parsed
            .args_preview
            .as_deref()
            .unwrap_or("")
            .contains("[redacted]"));
        assert!(!parsed
            .args_preview
            .as_deref()
            .unwrap_or("")
            .contains("sk-secret-123"));
    }

    #[test]
    fn background_agent_completion_never_renders_as_user_bubble_and_records_work_steps() {
        let messages = vec![
            WireMessage {
                role: "user".into(),
                content: json!([{"type": "text", "text": "Build a platformer"}]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([
                    {"type": "thinking", "thinking": "**Delegating art renderer**"},
                    {
                        "type": "tool_use",
                        "id": "call-spawn-1",
                        "name": "spawn_agent",
                        "input": {"task": "Create art.js", "mode": "write", "background": true}
                    }
                ]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([
                    {
                        "type": "tool_result",
                        "tool_use_id": "call-spawn-1",
                        "is_error": false,
                        "output": {
                            "tool": "spawn_agent",
                            "is_error": false,
                            "result": {
                                "child_session_id": "child-art-1",
                                "status": "running",
                                "background": true
                            }
                        }
                    }
                ]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([
                    {
                        "type": "text",
                        "text": "[BACKGROUND AGENT COMPLETE]\nchild_session_id: child-art-1\nmode: write\nmodel: inherit\nstatus: completed (completed)\ntool_calls: 5\ntokens_used: 15595\n\nResult:\nImplemented draw(c, s) in art.js.\n\nSynthesize these findings into your ongoing work without repeating."
                    }
                ]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([{"type": "text", "text": "Lantern Leap is ready."}]),
            },
        ];

        let turns = messages_to_turns(&messages);
        let user_turns: Vec<&ChatTurn> =
            turns.iter().filter(|t| t.role == TurnRole::User).collect();
        assert_eq!(
            user_turns.len(),
            1,
            "background agent completion wake must never create a user bubble"
        );
        assert_eq!(user_turns[0].markdown, "Build a platformer");
        let asst = turns
            .iter()
            .find(|t| t.role == TurnRole::Assistant)
            .expect("assistant turn");
        assert_eq!(
            asst.work_steps.len(),
            2,
            "thinking + tool recorded in chronological order"
        );
        let spawn = asst
            .tools
            .iter()
            .find(|t| t.id == "call-spawn-1")
            .expect("spawn_agent tool");
        assert_eq!(spawn.child_session_id.as_deref(), Some("child-art-1"));
        assert_eq!(spawn.status, ToolCallStatus::Completed);
        assert_eq!(spawn.meta.as_deref(), Some("completed · 5 tools"));
        assert_eq!(
            spawn.output.as_deref(),
            Some("Implemented draw(c, s) in art.js.")
        );
    }

    #[test]
    fn background_process_complete_wake_never_renders_as_user_bubble_and_settles_bash() {
        let messages = vec![
            WireMessage {
                role: "user".into(),
                content: json!([{"type": "text", "text": "Audit SD Prototype"}]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([
                    {
                        "type": "tool_use",
                        "id": "call-spawn-named",
                        "name": "spawn_agent",
                        "input": {
                            "name": "Villa Environment Auditor",
                            "task": "Independently audit the Villa/Terrace environment",
                            "mode": "read",
                            "background": true
                        }
                    },
                    {
                        "type": "tool_use",
                        "id": "call-bash-bg",
                        "name": "bash",
                        "input": {"command": "godot --headless --script probe.gd", "run_in_background": true}
                    }
                ]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([
                    {
                        "type": "tool_result",
                        "tool_use_id": "call-bash-bg",
                        "output": "{\"is_error\":false,\"result\":{\"process_id\":\"proc-42\",\"message\":\"Process started in background\"}}"
                    }
                ]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([
                    {
                        "type": "text",
                        "text": "[BACKGROUND PROCESS COMPLETE]\nprocess_id: proc-42\nstatus: completed exit_code=0 duration_ms=1141\ncommand: /usr/bin/bwrap --die-with-parent ...\noutput_preview:\nPROBE PASS\n\nContinue from this result."
                    }
                ]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([{"type": "text", "text": "Audit finished."}]),
            },
        ];

        let turns = messages_to_turns(&messages);
        let user_turns: Vec<&ChatTurn> =
            turns.iter().filter(|t| t.role == TurnRole::User).collect();
        assert_eq!(user_turns.len(), 1);
        assert_eq!(user_turns[0].markdown, "Audit SD Prototype");

        let asst = turns
            .iter()
            .find(|t| t.role == TurnRole::Assistant)
            .expect("assistant turn");
        let spawn = asst
            .tools
            .iter()
            .find(|t| t.id == "call-spawn-named")
            .expect("spawn_agent tool");
        assert_eq!(spawn.summary, "Villa Environment Auditor");

        let bash = asst
            .tools
            .iter()
            .find(|t| t.id == "call-bash-bg")
            .expect("bash tool");
        assert_eq!(bash.status, ToolCallStatus::Completed);
        assert!(bash.output.as_deref().unwrap_or("").contains("PROBE PASS"));
    }

    #[test]
    fn compaction_boundary_and_single_line_process_wake_are_projected_cleanly() {
        let messages = vec![
            WireMessage {
                role: "user".into(),
                content: json!([{
                    "type": "text",
                    "text": "[COMPACTION_BOUNDARY]\n{\"checkpoint_id\":\"cp-1\",\"tokens_before\":240318,\"tokens_after\":26827}"
                }]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([{
                    "type": "text",
                    "text": "# Conversation Compacted\n\nThis session is being continued from a previous conversation that was compacted to stay within the context window."
                }]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([{"type": "text", "text": "Resume walkthrough"}]),
            },
            WireMessage {
                role: "assistant".into(),
                content: json!([{
                    "type": "tool_use",
                    "id": "call-bash-flat",
                    "name": "bash",
                    "input": {"command": "godot --headless", "run_in_background": true}
                }]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([{
                    "type": "tool_result",
                    "tool_use_id": "call-bash-flat",
                    "output": "{\"is_error\":false,\"result\":{\"process_id\":\"ac502936-8423-4526-872c-084dc0244b66\"}}"
                }]),
            },
            WireMessage {
                role: "user".into(),
                content: json!([{
                    "type": "text",
                    "text": "[BACKGROUND PROCESS COMPLETE] process_id: ac502936-8423-4526-872c-084dc0244b66 status: failed duration_ms=210284: Exit code: 124 command: /usr/bin/bwrap"
                }]),
            },
        ];

        let turns = messages_to_turns(&messages);
        let notices: Vec<&ChatTurn> = turns
            .iter()
            .filter(|t| t.role == TurnRole::Notice && t.notice_tone == NoticeTone::Compaction)
            .collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].markdown, "Conversation compacted · 240k → 27k tokens");

        let users: Vec<&ChatTurn> = turns.iter().filter(|t| t.role == TurnRole::User).collect();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].markdown, "Resume walkthrough");

        let asst = turns
            .iter()
            .find(|t| t.role == TurnRole::Assistant)
            .expect("assistant turn");
        let bash = asst
            .tools
            .iter()
            .find(|t| t.id == "call-bash-flat")
            .expect("bash tool");
        assert_eq!(bash.status, ToolCallStatus::Failed);
    }
}
