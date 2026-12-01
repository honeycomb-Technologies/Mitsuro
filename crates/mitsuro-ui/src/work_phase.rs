//! Pure presentation models for Desktop parity with Mobile:
//! - Amp-style milestone-split collapsible work phases (`group_work_phases`)
//! - Dense 1-line tool step formatting (`format_amp_tool_step`)
//! - Subagent-only bottom dock with turn-boundary clearing and archive (`build_subagent_dock_model`)
//! - Markdown workspace image extraction (`extract_markdown_image_refs`, `resolve_workspace_image_path`)

use std::collections::{HashMap, HashSet};

use crate::state::{ChatTurn, ToolCallStatus, ToolCallView, ToolFamily, TurnRole};

/// Chronological step recorded inside an assistant turn (thinking chunk or tool call ID).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WorkStep {
    Thought { id: String, content: String },
    Tool { tool_id: String },
}

/// Resolved step inside a grouped Amp-style work phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkPhaseStep {
    Thought {
        id: String,
        heading: Option<String>,
        content: String,
    },
    Tool(ToolCallView),
}

/// A single collapsible Amp-style work phase accordion row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkPhase {
    pub id: String,
    pub steps: Vec<WorkPhaseStep>,
}

/// Quiet single-line header summary for a [`WorkPhase`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkPhaseSummary {
    pub title: String,
    pub is_running: bool,
    pub tool_count: usize,
    pub thought_count: usize,
    pub error_count: usize,
    pub agent_count: usize,
    pub single_heading_title: Option<String>,
}

/// Dense single-line Amp tool step (`Read app.rs L70-250`, `Ran cargo test`, `Subagent art.js`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmpToolStepLine {
    pub verb: String,
    pub target: String,
    pub meta: Option<String>,
    pub mono_target: bool,
    pub is_error: bool,
    pub is_running: bool,
    pub is_agent: bool,
    pub child_session_id: Option<String>,
}

/// Live or persisted delegated child subagent belonging to the current session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChildAgentView {
    pub child_session_id: String,
    pub parent_session_id: String,
    pub title: String,
    pub task: String,
    pub mode: String,
    pub model: String,
    pub background: bool,
    pub worktree: bool,
    pub status: ChildAgentStatus,
    pub current_tool: Option<String>,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub stop_reason: Option<String>,
    pub summary: Option<String>,
    pub started_at_ms: Option<u64>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChildAgentStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl ChildAgentStatus {
    pub fn from_wire(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" | "streaming" | "thinking" | "tool_executing" | "pending" => Self::Running,
            "cancelled" | "canceled" => Self::Cancelled,
            "failed" | "error" => Self::Failed,
            _ => Self::Completed,
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Running => "LIVE",
            Self::Completed => "DONE",
            Self::Failed => "FAILED",
            Self::Cancelled => "STOPPED",
        }
    }
}

/// Display item inside the stacked bottom Subagent Dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockSubagentItem {
    pub id: String,
    pub child_session_id: Option<String>,
    pub title: String,
    pub mode: String,
    pub model: String,
    pub status: ChildAgentStatus,
    pub current_tool: Option<String>,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub summary: Option<String>,
    pub started_at_ms: Option<u64>,
    pub updated_at: String,
}

/// Complete view model for the stacked Subagent Dock above the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentDockModel {
    pub agents: Vec<DockSubagentItem>,
    pub archived_agents: Vec<DockSubagentItem>,
    pub archived_count: usize,
    pub total_count: usize,
    pub running_count: usize,
    pub completed_count: usize,
    pub failed_count: usize,
    pub total_tool_calls: usize,
    pub total_tokens: usize,
    pub headline: String,
    pub subtitle: String,
    pub counter_label: String,
}

/// An inline Markdown image reference (`![alt](src)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownImageRef {
    pub alt: String,
    pub src: String,
}

const INTERNAL_TOOL_NAMES: &[&str] = &[
    "enter_plan_mode",
    "set_work_mode",
    "set_workspace_context",
    "task_start",
    "task_complete",
    "add_subtask",
    "set_dependency",
];

/// Hide internal orchestration plumbing (matching Mobile's `isInternalTool` / `isHiddenToolCall`).
pub fn is_hidden_internal_tool(tool: &ToolCallView) -> bool {
    let name = tool.name.trim().to_ascii_lowercase();
    if INTERNAL_TOOL_NAMES.contains(&name.as_str()) {
        return true;
    }
    if name == "tool_search" {
        let hay = format!(
            "{} {}",
            tool.summary.to_ascii_lowercase(),
            tool.args_preview
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
        );
        if hay.contains("set_workspace_context")
            || hay.contains("enter_plan_mode")
            || hay.contains("set_work_mode")
        {
            return true;
        }
    }
    false
}

/// Extract a concise phase heading from a reasoning block (`**Preparing QA**` or `# Inspecting`).
pub fn extract_thinking_heading(content: &str) -> Option<String> {
    let first_line = content.lines().map(str::trim).find(|l| !l.is_empty())?;
    let candidate = if let Some(rest) = first_line.strip_prefix("**") {
        let end = rest.find("**")?;
        let inner = &rest[..end];
        if inner.contains('\n') || inner.len() < 2 || inner.len() > 80 {
            return None;
        }
        inner
    } else if first_line.starts_with('#') {
        let hashes = first_line.bytes().take_while(|&b| b == b'#').count();
        if hashes == 0 || hashes > 4 {
            return None;
        }
        let rest = first_line[hashes..].trim();
        if rest.len() < 2 || rest.len() > 80 {
            return None;
        }
        rest
    } else {
        return None;
    };

    let cleaned = candidate
        .trim_end_matches(|c: char| matches!(c, ':' | '.' | ' ' | '\t'))
        .trim();
    if cleaned.len() < 2 || cleaned.len() > 76 {
        return None;
    }
    if cleaned.starts_with(['`', '[', '{']) {
        return None;
    }
    Some(cleaned.to_string())
}

/// Strip the leading bold/markdown heading from reasoning text so it isn't repeated inside the body.
pub fn strip_leading_thinking_heading(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let Some(first_idx) = lines.iter().position(|l| !l.trim().is_empty()) else {
        return String::new();
    };
    let first_line = lines[first_idx].trim();
    let rest = lines[first_idx + 1..].join("\n");
    let rest_trimmed = rest.trim();

    if let Some(after_open) = first_line.strip_prefix("**") {
        if let Some(end) = after_open.find("**") {
            let remainder = after_open[end + 2..]
                .trim_start_matches(|c: char| matches!(c, ':' | '.' | '-' | ' ' | '\t'))
                .trim();
            if !remainder.is_empty() && !rest_trimmed.is_empty() {
                return format!("{remainder}\n\n{rest_trimmed}");
            }
            if !remainder.is_empty() {
                return remainder.to_string();
            }
            return rest_trimmed.to_string();
        }
    }
    if first_line.starts_with('#') {
        let hashes = first_line.bytes().take_while(|&b| b == b'#').count();
        if (1..=4).contains(&hashes) && first_line[hashes..].starts_with(' ') {
            return rest_trimmed.to_string();
        }
    }
    content.trim().to_string()
}

const MAX_STANDALONE_WORK_PHASES: usize = 4;

fn is_dock_owned_subagent_tool(tool: &ToolCallView) -> bool {
    tool.name.trim().eq_ignore_ascii_case("spawn_agent")
}

/// Group an assistant turn's thinking + tool steps into Amp-style milestone work phases.
///
/// Starts a fresh phase whenever a `Thought` carries a new milestone heading after prior tool
/// activity or an earlier headed thought — preventing over-merging while still condensing
/// consecutive unheaded thoughts and tool calls cleanly, and keeping `spawn_agent` children
/// dedicated to the Subagent Dock instead of duplicating them inline.
pub fn build_work_phases(turn: &ChatTurn, zen: bool) -> Vec<WorkPhase> {
    let tool_map: HashMap<&str, &ToolCallView> =
        turn.tools.iter().map(|t| (t.id.as_str(), t)).collect();

    let mut raw_steps: Vec<WorkPhaseStep> = Vec::new();

    if !turn.work_steps.is_empty() {
        let mut seen_tools: HashSet<&str> = HashSet::new();
        for step in &turn.work_steps {
            match step {
                WorkStep::Thought { id, content } => {
                    if zen || content.trim().is_empty() {
                        continue;
                    }
                    raw_steps.push(WorkPhaseStep::Thought {
                        id: id.clone(),
                        heading: extract_thinking_heading(content),
                        content: content.clone(),
                    });
                }
                WorkStep::Tool { tool_id } => {
                    if let Some(tool) = tool_map.get(tool_id.as_str()) {
                        if is_hidden_internal_tool(tool)
                            || is_dock_owned_subagent_tool(tool)
                            || (zen && tool.status == ToolCallStatus::Completed)
                        {
                            continue;
                        }
                        if seen_tools.insert(tool.id.as_str()) {
                            raw_steps.push(WorkPhaseStep::Tool((*tool).clone()));
                        }
                    }
                }
            }
        }
        // Catch any tools not explicitly indexed in `work_steps` (defensive fallback).
        for tool in &turn.tools {
            if seen_tools.contains(tool.id.as_str())
                || is_hidden_internal_tool(tool)
                || is_dock_owned_subagent_tool(tool)
                || (zen && tool.status == ToolCallStatus::Completed)
            {
                continue;
            }
            raw_steps.push(WorkPhaseStep::Tool(tool.clone()));
        }
    } else {
        if !zen {
            if let Some(thought) = turn
                .thinking
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                raw_steps.push(WorkPhaseStep::Thought {
                    id: format!("thought-{}", turn.id),
                    heading: extract_thinking_heading(thought),
                    content: thought.to_string(),
                });
            }
        }
        for tool in &turn.tools {
            if is_hidden_internal_tool(tool)
                || is_dock_owned_subagent_tool(tool)
                || (zen && tool.status == ToolCallStatus::Completed)
            {
                continue;
            }
            raw_steps.push(WorkPhaseStep::Tool(tool.clone()));
        }
    }

    if raw_steps.is_empty() {
        return Vec::new();
    }

    let mut phases: Vec<WorkPhase> = Vec::new();
    let mut pending: Vec<WorkPhaseStep> = Vec::new();
    let mut pending_has_heading = false;
    let mut pending_has_tools = false;

    let flush = |phases: &mut Vec<WorkPhase>,
                 pending: &mut Vec<WorkPhaseStep>,
                 has_heading: &mut bool,
                 has_tools: &mut bool| {
        if pending.is_empty() {
            return;
        }
        let idx = phases.len();
        let id = if idx == 0 {
            turn.id.clone()
        } else {
            format!("{}::phase-{idx}", turn.id)
        };
        phases.push(WorkPhase {
            id,
            steps: std::mem::take(pending),
        });
        *has_heading = false;
        *has_tools = false;
    };

    for step in raw_steps {
        match &step {
            WorkPhaseStep::Thought { heading, .. } => {
                if !pending.is_empty()
                    && heading.is_some()
                    && (pending_has_tools || pending_has_heading)
                {
                    flush(
                        &mut phases,
                        &mut pending,
                        &mut pending_has_heading,
                        &mut pending_has_tools,
                    );
                }
                if heading.is_some() {
                    pending_has_heading = true;
                }
                pending.push(step);
            }
            WorkPhaseStep::Tool(_) => {
                pending_has_tools = true;
                pending.push(step);
            }
        }
    }
    flush(
        &mut phases,
        &mut pending,
        &mut pending_has_heading,
        &mut pending_has_tools,
    );

    // Drop finished empty heading-only thought phases that have zero tool calls
    // and no body prose.
    let total_phases = phases.len();
    let cleaned: Vec<WorkPhase> = phases
        .into_iter()
        .enumerate()
        .filter(|(idx, phase)| {
            if turn.is_streaming && *idx + 1 == total_phases {
                return true;
            }
            if phase.steps.iter().any(|s| matches!(s, WorkPhaseStep::Tool(_))) {
                return true;
            }
            phase.steps.iter().any(|s| match s {
                WorkPhaseStep::Thought { content, .. } => {
                    !strip_leading_thinking_heading(content).is_empty()
                }
                WorkPhaseStep::Tool(_) => true,
            })
        })
        .map(|(_, phase)| phase)
        .collect();

    if cleaned.len() <= MAX_STANDALONE_WORK_PHASES {
        return cleaned;
    }

    if turn.is_streaming {
        let mut iter = cleaned.into_iter();
        let mut head_steps = Vec::new();
        let mut first_id = turn.id.clone();
        let mut tail = None;
        let len = iter.len();
        for (i, phase) in iter.by_ref().enumerate() {
            if i == 0 {
                first_id = phase.id.clone();
            }
            if i + 1 == len {
                tail = Some(phase);
            } else {
                head_steps.extend(phase.steps);
            }
        }
        let mut out = Vec::with_capacity(2);
        if !head_steps.is_empty() {
            out.push(WorkPhase {
                id: first_id,
                steps: head_steps,
            });
        }
        if let Some(t) = tail {
            out.push(t);
        }
        out
    } else {
        let first_id = cleaned
            .first()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| turn.id.clone());
        let all_steps = cleaned.into_iter().flat_map(|p| p.steps).collect();
        vec![WorkPhase {
            id: first_id,
            steps: all_steps,
        }]
    }
}

fn basename_only(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed).to_string()
}

fn compact_filename(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('/') {
        return trimmed.rsplit('/').next().unwrap_or(trimmed).to_string();
    }
    if trimmed.len() <= 40 {
        trimmed.to_string()
    } else {
        let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() >= 2 {
            format!("…/{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
        } else {
            trimmed.to_string()
        }
    }
}

fn is_policy_redirect(tool: &ToolCallView) -> bool {
    if tool.status != ToolCallStatus::Failed {
        return false;
    }
    let Some(output) = tool.output.as_deref() else {
        return false;
    };
    (output.contains("not allowed here") && output.contains("use the dedicated"))
        || output.contains("read_required")
        || output.contains("Read required before modifying")
}

fn strip_leading_set_boilerplate(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("set ") else {
            return trimmed;
        };
        let mut remainder = rest.trim_start();
        let mut consumed_flag = false;
        loop {
            if let Some(after_o) = remainder.strip_prefix("-o ") {
                let after_o = after_o.trim_start();
                let tok_len = after_o
                    .find(|c: char| c.is_whitespace() || c == ';' || c == '&')
                    .unwrap_or(after_o.len());
                if tok_len == 0 {
                    break;
                }
                consumed_flag = true;
                remainder = after_o[tok_len..].trim_start();
            } else if remainder.starts_with('-') {
                let tok_len = remainder
                    .find(|c: char| c.is_whitespace() || c == ';' || c == '&')
                    .unwrap_or(remainder.len());
                if tok_len <= 1 {
                    break;
                }
                let flag_tok = &remainder[..tok_len];
                consumed_flag = true;
                remainder = remainder[tok_len..].trim_start();
                if flag_tok.ends_with('o') {
                    let opt_len = remainder
                        .find(|c: char| c.is_whitespace() || c == ';' || c == '&')
                        .unwrap_or(remainder.len());
                    if opt_len > 0 {
                        remainder = remainder[opt_len..].trim_start();
                    }
                }
            } else {
                break;
            }
        }
        if !consumed_flag {
            return trimmed;
        }
        if remainder.is_empty() {
            return "";
        }
        if let Some(next) = remainder
            .strip_prefix("&&")
            .or_else(|| remainder.strip_prefix(';'))
        {
            line = next;
            continue;
        }
        return trimmed;
    }
}

fn strip_leading_cd_prefix(line: &str) -> &str {
    let trimmed = line.trim_start();
    let Some(rest) = trimmed.strip_prefix("cd ") else {
        return trimmed;
    };
    let Some(amp_idx) = rest.find("&&") else {
        return trimmed;
    };
    let dir_part = rest[..amp_idx].trim();
    let after = rest[amp_idx + 2..].trim();
    if dir_part.is_empty() || after.is_empty() || dir_part.contains(';') || dir_part.contains('|') {
        return trimmed;
    }
    after
}

/// Produce a concise 1-line command shorthand for `Ran <cmd>` rows:
/// skips leading `#` comments, `set -euo pipefail`, and `cd ... &&` boilerplate,
/// keeping only the first executable command line so heredoc bodies never leak.
pub fn format_command_shorthand(raw_command: &str) -> String {
    let mut chosen: Option<&str> = None;
    for raw_line in raw_command.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        line = strip_leading_set_boilerplate(line).trim();
        if line.is_empty() {
            continue;
        }
        line = strip_leading_cd_prefix(line).trim();
        if !line.is_empty() {
            chosen = Some(line);
            break;
        }
    }
    chosen
        .unwrap_or(raw_command)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn bash_has_human_description(tool: &ToolCallView) -> bool {
    let summary = tool.summary.trim();
    if summary.is_empty() {
        return false;
    }
    match tool.command.as_deref().map(str::trim) {
        Some(cmd) if !cmd.is_empty() => {
            let collapsed_cmd = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
            let collapsed_summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
            collapsed_summary != collapsed_cmd
                && !collapsed_cmd.starts_with(collapsed_summary.trim_end_matches('…'))
        }
        _ => false,
    }
}

fn extract_short_error_reason(tool: &ToolCallView) -> Option<String> {
    let raw = tool.output.as_deref()?.trim();
    if raw.is_empty()
        || raw
            .to_ascii_lowercase()
            .starts_with("[old tool result content cleared")
    {
        return None;
    }
    let mut text = raw.to_string();
    if raw.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) {
            if let Some(code) = parsed
                .pointer("/data/exit_code")
                .or_else(|| parsed.pointer("/exit_code"))
                .and_then(|v| v.as_i64())
                .filter(|&code| code != 0)
            {
                return Some(format!("exit {code}"));
            }
            if let Some(msg) = parsed
                .pointer("/error/message")
                .or_else(|| parsed.get("error").filter(|v| v.is_string()))
                .or_else(|| parsed.get("message"))
                .or_else(|| parsed.pointer("/error/code"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                text = msg.to_string();
            }
        }
    }

    let lower = text.to_ascii_lowercase();
    for needle in ["exited with code ", "exit code: ", "exit code ", "exit: ", "exit "] {
        if let Some(pos) = lower.find(needle) {
            let digits: String = text[pos + needle.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if let Ok(code) = digits.parse::<i32>() {
                if code != 0 {
                    return Some(format!("exit {code}"));
                }
            }
        }
    }
    if lower.contains("outside the workspace")
        || lower.contains("outside workspace")
        || lower.contains("access denied")
    {
        return Some("outside workspace".to_string());
    }
    if lower.contains("file not found")
        || lower.contains("no such file")
        || lower.contains("enoent")
    {
        return Some("not found".to_string());
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return Some("timed out".to_string());
    }
    if lower.contains("permission denied") || lower.contains("not permitted") {
        return Some("permission denied".to_string());
    }
    if lower.contains("old_string not found") || lower.contains("no match") {
        return Some("match not found".to_string());
    }
    if lower.contains("blocked") || lower.contains("not allowed") {
        return Some("blocked".to_string());
    }

    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim().trim_start_matches("Error:").trim())
        .filter(|l| !l.is_empty() && !l.starts_with('{') && !l.starts_with('}'))
        .collect();
    let error_prefixes = [
        "traceback",
        "error",
        "fatal",
        "script error",
        "parse error",
        "syntaxerror",
        "assertionerror",
        "runtimeerror",
        "valueerror",
        "typeerror",
        "keyerror",
        "failed",
        "command failed",
    ];
    let candidate = lines
        .iter()
        .rev()
        .copied()
        .find(|line| {
            let l = line.to_ascii_lowercase();
            error_prefixes.iter().any(|p| l.starts_with(p))
        })
        .or_else(|| (lines.len() == 1).then_some(lines[0]))?;
    if candidate.starts_with('/') || candidate.starts_with('[') {
        return None;
    }
    if candidate.chars().count() > 32 {
        let cut: String = candidate.chars().take(31).collect();
        Some(format!("{cut}…"))
    } else {
        Some(candidate.to_string())
    }
}

fn running_title_for_tool(tool: &ToolCallView) -> String {
    let lower = tool.name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "read" | "read_file" => {
            if let Some(ref p) = tool.file_path {
                format!("Reading {}", compact_filename(p))
            } else {
                "Reading files".to_string()
            }
        }
        "edit" | "write" | "write_file" | "str_replace" | "apply_patch" => {
            if let Some(ref p) = tool.file_path {
                format!("Updating {}", compact_filename(p))
            } else {
                "Updating files".to_string()
            }
        }
        "bash" | "shell" | "terminal" => {
            if bash_has_human_description(tool) {
                let clean = tool.summary.split_whitespace().collect::<Vec<_>>().join(" ");
                if clean.chars().count() > 52 {
                    let cut: String = clean.chars().take(51).collect();
                    format!("{cut}…")
                } else {
                    clean
                }
            } else {
                "Running command".to_string()
            }
        }
        "grep" | "search" => "Searching codebase".to_string(),
        "glob" | "list" | "list_files" | "ls" => "Listing files".to_string(),
        "spawn_agent" | "agent" | "subagent" => "Running subagent".to_string(),
        _ => format!("Running {}", ToolFamily::display_label(&tool.name)),
    }
}

fn derive_natural_settled_title(tools: &[&ToolCallView]) -> String {
    if tools.len() == 1 {
        let single = tools[0];
        if single.family == ToolFamily::Bash && bash_has_human_description(single) {
            let clean = single.summary.split_whitespace().collect::<Vec<_>>().join(" ");
            return if clean.chars().count() > 56 {
                let cut: String = clean.chars().take(55).collect();
                format!("{cut}…")
            } else {
                clean
            };
        }
        let step = format_amp_tool_step(single);
        if step.target.is_empty() {
            return step.verb;
        }
        let target = if step.target.chars().count() > 54 {
            let cut: String = step.target.chars().take(53).collect();
            format!("{cut}…")
        } else {
            step.target
        };
        return format!("{} {target}", step.verb);
    }

    let mut read_files: HashSet<String> = HashSet::new();
    let mut modified_files: Vec<String> = Vec::new();
    let mut modified_seen: HashSet<String> = HashSet::new();
    let mut search_count = 0usize;
    let mut bash_count = 0usize;
    let mut agent_count = 0usize;

    for tc in tools {
        let fname = tc
            .file_path
            .as_deref()
            .map(basename_only)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tc.id.clone());
        match tc.family {
            ToolFamily::Read => {
                read_files.insert(fname);
            }
            ToolFamily::Edit => {
                if tc.status != ToolCallStatus::Failed && modified_seen.insert(fname.clone()) {
                    modified_files.push(fname);
                }
            }
            ToolFamily::Search => search_count += 1,
            ToolFamily::Bash => bash_count += 1,
            ToolFamily::Agent => agent_count += 1,
            ToolFamily::Generic => {}
        }
    }

    if !modified_files.is_empty() {
        let file_phrase = match modified_files.len() {
            1 => format!("Updated {}", modified_files[0]),
            2 => format!("Updated {} and {}", modified_files[0], modified_files[1]),
            n => format!("Updated {n} files"),
        };
        if bash_count > 0 && agent_count > 0 {
            let noun = if agent_count == 1 {
                "subagent"
            } else {
                "subagents"
            };
            return format!("{file_phrase}, ran checks with {agent_count} {noun}");
        }
        if bash_count > 0 {
            let noun = if bash_count == 1 { "a check" } else { "checks" };
            return format!("{file_phrase} and ran {noun}");
        }
        if agent_count > 0 {
            let noun = if agent_count == 1 {
                "subagent"
            } else {
                "subagents"
            };
            return format!("{file_phrase} with {agent_count} {noun}");
        }
        return file_phrase;
    }

    if agent_count > 0 && bash_count == 0 && read_files.is_empty() && search_count == 0 {
        return if agent_count == 1 {
            "Ran 1 subagent".to_string()
        } else {
            format!("Ran {agent_count} subagents")
        };
    }

    if bash_count == 0 && agent_count == 0 && (!read_files.is_empty() || search_count > 0) {
        if !read_files.is_empty() && search_count > 0 {
            let fnoun = if read_files.len() == 1 {
                "file"
            } else {
                "files"
            };
            let snoun = if search_count == 1 {
                "search"
            } else {
                "searches"
            };
            return format!(
                "Explored {} {fnoun} and ran {search_count} {snoun}",
                read_files.len()
            );
        }
        if !read_files.is_empty() {
            let fnoun = if read_files.len() == 1 {
                "file"
            } else {
                "files"
            };
            return format!("Read {} {fnoun}", read_files.len());
        }
        let noun = if search_count == 1 {
            "location"
        } else {
            "locations"
        };
        return format!("Searched {search_count} {noun}");
    }

    if bash_count == tools.len() {
        return format!("Ran {bash_count} commands");
    }

    if bash_count > 0 && agent_count > 0 {
        let anoun = if agent_count == 1 {
            "subagent"
        } else {
            "subagents"
        };
        let cnoun = if bash_count == 1 {
            "command"
        } else {
            "commands"
        };
        return format!("Ran {agent_count} {anoun} and {bash_count} {cnoun}");
    }

    if bash_count > 0 && (!read_files.is_empty() || search_count > 0) {
        let cnoun = if bash_count == 1 {
            "command"
        } else {
            "commands"
        };
        return format!("Explored codebase and ran {bash_count} {cnoun}");
    }

    format!("Completed {} steps", tools.len())
}

/// Derive the quiet Amp-style single-line accordion header for a [`WorkPhase`].
pub fn summarize_work_phase(phase: &WorkPhase, is_streaming: bool) -> WorkPhaseSummary {
    let mut tools: Vec<&ToolCallView> = Vec::new();
    let mut headings: Vec<String> = Vec::new();
    let mut thought_count = 0usize;
    let mut error_count = 0usize;
    let mut agent_count = 0usize;
    let mut running_tool: Option<&ToolCallView> = None;

    for step in &phase.steps {
        match step {
            WorkPhaseStep::Thought { heading, .. } => {
                thought_count += 1;
                if let Some(h) = heading {
                    headings.push(h.clone());
                }
            }
            WorkPhaseStep::Tool(tc) => {
                tools.push(tc);
                if tc.status == ToolCallStatus::Running {
                    running_tool = Some(tc);
                } else if tc.status == ToolCallStatus::Failed && !is_policy_redirect(tc) {
                    error_count += 1;
                }
                if tc.family == ToolFamily::Agent {
                    agent_count += 1;
                }
            }
        }
    }

    let mut unique_headings: Vec<String> = Vec::new();
    for h in &headings {
        if !unique_headings.contains(h) {
            unique_headings.push(h.clone());
        }
    }

    let is_running =
        is_streaming && (running_tool.is_some() || (tools.is_empty() && thought_count > 0));

    let mut single_heading_title = None;
    let title = if is_running {
        let live_title = if let Some(WorkPhaseStep::Thought {
            heading: Some(h), ..
        }) = phase.steps.last()
        {
            h.clone()
        } else if let Some(rt) = running_tool {
            headings
                .last()
                .cloned()
                .unwrap_or_else(|| running_title_for_tool(rt))
        } else if let Some(h) = headings.last() {
            h.clone()
        } else {
            "Thinking".to_string()
        };
        if unique_headings.len() == 1 && live_title == unique_headings[0] {
            single_heading_title = Some(live_title.clone());
        }
        live_title
    } else if tools.is_empty() {
        if unique_headings.len() == 1 {
            single_heading_title = Some(unique_headings[0].clone());
            unique_headings[0].clone()
        } else if let Some(last) = unique_headings.last() {
            last.clone()
        } else {
            "Thought".to_string()
        }
    } else if unique_headings.len() == 1 {
        single_heading_title = Some(unique_headings[0].clone());
        unique_headings[0].clone()
    } else {
        derive_natural_settled_title(&tools)
    };

    WorkPhaseSummary {
        title,
        is_running,
        tool_count: tools.len(),
        thought_count,
        error_count,
        agent_count,
        single_heading_title,
    }
}

/// Format a tool call into an ultra-dense Amp-style 1-line step (`Read app.rs`, `Ran cargo test`).
pub fn format_amp_tool_step(tool: &ToolCallView) -> AmpToolStepLine {
    let lower = tool.name.trim().to_ascii_lowercase();
    let is_running = tool.status == ToolCallStatus::Running;
    let is_redirect = is_policy_redirect(tool);
    let is_error = tool.status == ToolCallStatus::Failed && !is_redirect;
    let error_meta = if is_redirect {
        Some("Redirected".to_string())
    } else if is_error {
        Some(extract_short_error_reason(tool).unwrap_or_else(|| "failed".to_string()))
    } else {
        None
    };

    if tool.family == ToolFamily::Read {
        let target = tool
            .file_path
            .as_deref()
            .map(compact_filename)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tool.summary.clone());
        return AmpToolStepLine {
            verb: "Read".to_string(),
            target,
            meta: error_meta.or_else(|| tool.meta.clone()),
            mono_target: false,
            is_error,
            is_running,
            is_agent: false,
            child_session_id: None,
        };
    }

    if matches!(lower.as_str(), "glob" | "ls" | "list" | "list_files") {
        let target = tool
            .file_path
            .as_deref()
            .map(compact_filename)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tool.summary.clone());
        return AmpToolStepLine {
            verb: "List".to_string(),
            target,
            meta: error_meta.or_else(|| tool.meta.clone()),
            mono_target: false,
            is_error,
            is_running,
            is_agent: false,
            child_session_id: None,
        };
    }

    if matches!(lower.as_str(), "grep" | "search") {
        return AmpToolStepLine {
            verb: "Grep".to_string(),
            target: tool.summary.clone(),
            meta: error_meta.or_else(|| tool.meta.clone()),
            mono_target: false,
            is_error,
            is_running,
            is_agent: false,
            child_session_id: None,
        };
    }

    if tool.family == ToolFamily::Bash {
        let raw_cmd = tool
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let target = match raw_cmd {
            Some(cmd) => format_command_shorthand(cmd),
            None => tool
                .summary
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        };
        return AmpToolStepLine {
            verb: if is_running { "Run" } else { "Ran" }.to_string(),
            target,
            meta: error_meta.or_else(|| tool.meta.clone()),
            mono_target: raw_cmd.is_some(),
            is_error,
            is_running,
            is_agent: false,
            child_session_id: None,
        };
    }

    if tool.family == ToolFamily::Edit {
        let verb = if matches!(lower.as_str(), "write" | "write_file") {
            "Write"
        } else {
            "Edit"
        };
        let target = tool
            .file_path
            .as_deref()
            .map(compact_filename)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tool.summary.clone());
        let diff_meta = match (tool.additions, tool.deletions) {
            (Some(a), Some(d)) if a > 0 && d > 0 => Some(format!("+{a} -{d}")),
            (Some(a), _) if a > 0 => Some(format!("+{a}")),
            (_, Some(d)) if d > 0 => Some(format!("-{d}")),
            _ => tool.meta.clone(),
        };
        return AmpToolStepLine {
            verb: verb.to_string(),
            target,
            meta: error_meta.or(diff_meta),
            mono_target: false,
            is_error,
            is_running,
            is_agent: false,
            child_session_id: None,
        };
    }

    if tool.family == ToolFamily::Agent {
        return AmpToolStepLine {
            verb: "Subagent".to_string(),
            target: clean_subagent_title(&tool.summary, "subagent"),
            meta: error_meta.or_else(|| tool.meta.clone()),
            mono_target: false,
            is_error,
            is_running,
            is_agent: true,
            child_session_id: tool.child_session_id.clone(),
        };
    }

    if lower == "tool_search" {
        let mut words = tool.summary.splitn(2, ' ');
        if let (Some(first), Some(rest)) = (words.next(), words.next()) {
            if !first.is_empty() && !rest.trim().is_empty() && !first.eq_ignore_ascii_case("describe") && !first.eq_ignore_ascii_case("search") {
                return AmpToolStepLine {
                    verb: ToolFamily::display_label(first),
                    target: rest.trim().to_string(),
                    meta: error_meta.or_else(|| tool.meta.clone()),
                    mono_target: true,
                    is_error,
                    is_running,
                    is_agent: false,
                    child_session_id: None,
                };
            }
        }
    }

    AmpToolStepLine {
        verb: ToolFamily::display_label(&tool.name),
        target: tool.summary.clone(),
        meta: error_meta.or_else(|| tool.meta.clone()),
        mono_target: false,
        is_error,
        is_running,
        is_agent: false,
        child_session_id: None,
    }
}

pub fn format_compact_tokens(tokens: usize) -> Option<String> {
    if tokens == 0 {
        return None;
    }
    if tokens < 1_000 {
        return Some(format!("{tokens} tok"));
    }
    if tokens < 10_000 {
        let k = (tokens as f64 / 1_000.0 * 10.0).round() / 10.0;
        let formatted = format!("{k:.1}");
        return Some(format!("{}k tok", formatted.trim_end_matches(".0")));
    }
    Some(format!("{}k tok", (tokens + 500) / 1_000))
}

fn clean_subagent_title(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("Agent:")
        .or_else(|| trimmed.strip_prefix("agent:"))
        .map(str::trim)
        .unwrap_or(trimmed);
    let first_line = stripped.lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        return fallback.to_string();
    }
    if first_line.chars().count() > 88 {
        let cut: String = first_line.chars().take(87).collect();
        format!("{}…", cut.trim_end())
    } else {
        first_line.to_string()
    }
}

fn sort_subagents(items: &mut [DockSubagentItem]) {
    items.sort_by(|left, right| {
        let lr = u8::from(left.status == ChildAgentStatus::Running);
        let rr = u8::from(right.status == ChildAgentStatus::Running);
        // Keep stable creation/spawn order instead of re-shuffling on every tool
        // update so named subagents stay anchored in place.
        let ls = left.started_at_ms.unwrap_or(u64::MAX);
        let rs = right.started_at_ms.unwrap_or(u64::MAX);
        rr.cmp(&lr)
            .then_with(|| ls.cmp(&rs))
            .then_with(|| left.id.cmp(&right.id))
    });
}

fn sort_archived_subagents(items: &mut [DockSubagentItem]) {
    items.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.id.cmp(&right.id))
    });
}

fn extract_fallback_subagents(
    turns: &[ChatTurn],
    parent_session_id: Option<&str>,
) -> Vec<DockSubagentItem> {
    let mut out = Vec::new();
    for turn in turns {
        if turn.role != TurnRole::Assistant {
            continue;
        }
        for tool in &turn.tools {
            if !tool.name.eq_ignore_ascii_case("spawn_agent") {
                continue;
            }
            if let (Some(pid), Some(cid)) = (parent_session_id, tool.child_session_id.as_deref()) {
                if pid == cid {
                    continue;
                }
            }
            let status = match tool.status {
                ToolCallStatus::Running => ChildAgentStatus::Running,
                ToolCallStatus::Completed => ChildAgentStatus::Completed,
                ToolCallStatus::Failed => ChildAgentStatus::Failed,
            };
            let id = tool
                .child_session_id
                .clone()
                .unwrap_or_else(|| format!("tool:{}", tool.id));
            out.push(DockSubagentItem {
                id,
                child_session_id: tool.child_session_id.clone(),
                title: clean_subagent_title(&tool.summary, "write subagent"),
                mode: "write".to_string(),
                model: "inherit".to_string(),
                status,
                current_tool: None,
                tool_calls: 0,
                tokens_used: 0,
                summary: tool.output.clone(),
                started_at_ms: None,
                updated_at: String::new(),
            });
        }
    }
    out
}

/// Build the subagent-only bottom dock model matching Mobile's `buildSessionAgentsDockModel`:
/// - Hard-excludes `parent_session_id` (main Agent never enters the subagent stack)
/// - Partitions settled subagents from earlier turns into `archived_agents`
/// - Returns `None` when a new task starts with no active or current-turn subagents
pub fn build_subagent_dock_model(
    child_agents: &[ChildAgentView],
    turns: &[ChatTurn],
    parent_session_id: Option<&str>,
) -> Option<SubagentDockModel> {
    let mut by_id: HashMap<String, DockSubagentItem> = HashMap::new();

    for child in child_agents {
        if parent_session_id.is_some_and(|pid| pid == child.child_session_id) {
            continue;
        }
        let fallback_label = format!(
            "{} subagent",
            if child.mode.is_empty() {
                "write"
            } else {
                &child.mode
            }
        );
        let raw_title = if !child.title.trim().is_empty() {
            &child.title
        } else {
            &child.task
        };
        by_id.insert(
            child.child_session_id.clone(),
            DockSubagentItem {
                id: child.child_session_id.clone(),
                child_session_id: Some(child.child_session_id.clone()),
                title: clean_subagent_title(raw_title, &fallback_label),
                mode: if child.mode.is_empty() {
                    "write".to_string()
                } else {
                    child.mode.clone()
                },
                model: if child.model.is_empty() {
                    "inherit".to_string()
                } else {
                    child.model.clone()
                },
                status: child.status,
                current_tool: child.current_tool.clone(),
                tool_calls: child.tool_calls,
                tokens_used: child.tokens_used,
                summary: child.summary.clone(),
                started_at_ms: child.started_at_ms,
                updated_at: child.updated_at.clone(),
            },
        );
    }

    let last_user_idx = turns.iter().rposition(|t| t.role == TurnRole::User);
    let (prev_turns, curr_turns) = match last_user_idx {
        Some(idx) => (&turns[..idx], &turns[idx + 1..]),
        None => (&[][..], turns),
    };

    let prev_fallbacks = extract_fallback_subagents(prev_turns, parent_session_id);
    let curr_fallbacks = extract_fallback_subagents(curr_turns, parent_session_id);

    let prev_child_ids: HashSet<String> = prev_fallbacks
        .iter()
        .filter_map(|f| f.child_session_id.clone())
        .collect();
    let curr_child_ids: HashSet<String> = curr_fallbacks
        .iter()
        .filter_map(|f| f.child_session_id.clone())
        .collect();
    let curr_fallback_ids: HashSet<String> = curr_fallbacks.iter().map(|f| f.id.clone()).collect();
    let curr_unlinked_count = curr_fallbacks
        .iter()
        .filter(|f| f.child_session_id.is_none())
        .count();

    for fb in prev_fallbacks.into_iter().chain(curr_fallbacks.into_iter()) {
        if let Some(ref cid) = fb.child_session_id {
            if let Some(existing) = by_id.get_mut(cid) {
                if existing.title.ends_with(" subagent") && !fb.title.ends_with(" subagent") {
                    existing.title = fb.title;
                }
                if existing.summary.is_none() {
                    existing.summary = fb.summary;
                }
                continue;
            }
        }
        if fb.child_session_id.is_none() && !child_agents.is_empty() {
            continue;
        }
        by_id.insert(fb.id.clone(), fb);
    }

    let mut all_agents: Vec<DockSubagentItem> = by_id.into_values().collect();
    if all_agents.is_empty() {
        return None;
    }
    sort_subagents(&mut all_agents);

    let (mut current_agents, mut archived_agents) = if last_user_idx.is_none() {
        (all_agents, Vec::new())
    } else {
        let mut curr = Vec::new();
        let mut arch = Vec::new();
        let mut unmatched = Vec::new();
        for agent in all_agents {
            if agent.status == ChildAgentStatus::Running {
                curr.push(agent);
            } else if agent
                .child_session_id
                .as_ref()
                .is_some_and(|cid| curr_child_ids.contains(cid))
                || (agent.child_session_id.is_none() && curr_fallback_ids.contains(&agent.id))
            {
                curr.push(agent);
            } else if agent
                .child_session_id
                .as_ref()
                .is_some_and(|cid| prev_child_ids.contains(cid))
            {
                arch.push(agent);
            } else {
                unmatched.push(agent);
            }
        }
        let mut remaining_unlinked = if curr_child_ids.is_empty() {
            curr_unlinked_count
        } else {
            0
        };
        for cand in unmatched {
            if remaining_unlinked > 0 {
                curr.push(cand);
                remaining_unlinked -= 1;
            } else {
                arch.push(cand);
            }
        }
        sort_subagents(&mut curr);
        sort_archived_subagents(&mut arch);
        (curr, arch)
    };

    if current_agents.is_empty() {
        return None;
    }

    let total_count = current_agents.len();
    let running_count = current_agents
        .iter()
        .filter(|a| a.status == ChildAgentStatus::Running)
        .count();
    let completed_count = current_agents
        .iter()
        .filter(|a| a.status == ChildAgentStatus::Completed)
        .count();
    let failed_count = current_agents
        .iter()
        .filter(|a| {
            matches!(
                a.status,
                ChildAgentStatus::Failed | ChildAgentStatus::Cancelled
            )
        })
        .count();
    let total_tool_calls: usize = current_agents.iter().map(|a| a.tool_calls).sum();
    let total_tokens: usize = current_agents.iter().map(|a| a.tokens_used).sum();

    let headline = if running_count > 0 {
        if running_count == 1 {
            "1 subagent running".to_string()
        } else {
            format!("{running_count} subagents running")
        }
    } else if failed_count > 0 && completed_count == 0 {
        if failed_count == 1 {
            "1 subagent stopped".to_string()
        } else {
            format!("{failed_count} subagents stopped")
        }
    } else if total_count == 1 {
        "1 subagent complete".to_string()
    } else {
        format!("{completed_count} of {total_count} subagents complete")
    };

    let lead = &current_agents[0];
    let mut sub_parts: Vec<String> = Vec::new();
    if running_count > 0 {
        let running: Vec<&DockSubagentItem> = current_agents
            .iter()
            .filter(|a| a.status == ChildAgentStatus::Running)
            .collect();
        match running.as_slice() {
            [one] => sub_parts.push(one.title.clone()),
            [first, second] => sub_parts.push(format!("{} · {}", first.title, second.title)),
            [first, second, rest @ ..] => {
                sub_parts.push(format!(
                    "{} · {} +{}",
                    first.title,
                    second.title,
                    rest.len()
                ));
            }
            [] => sub_parts.push(lead.title.clone()),
        }
    } else {
        if total_tool_calls > 0 {
            sub_parts.push(if total_tool_calls == 1 {
                "1 tool call".to_string()
            } else {
                format!("{total_tool_calls} tool calls")
            });
        }
        if let Some(tok) = format_compact_tokens(total_tokens) {
            sub_parts.push(tok);
        }
        if failed_count > 0 {
            sub_parts.push(format!("{failed_count} stopped"));
        }
        if sub_parts.is_empty() {
            sub_parts.push(lead.title.clone());
        }
    }

    let counter_label = if running_count > 0 {
        if total_tool_calls > 0 {
            format!("{running_count}/{total_count} · {total_tool_calls} tools")
        } else {
            format!("{running_count}/{total_count}")
        }
    } else {
        format!("{completed_count}/{total_count}")
    };

    let archived_count = archived_agents.len();
    // Ensure consistent ordering before returning.
    sort_subagents(&mut current_agents);
    sort_archived_subagents(&mut archived_agents);

    Some(SubagentDockModel {
        agents: current_agents,
        archived_agents,
        archived_count,
        total_count,
        running_count,
        completed_count,
        failed_count,
        total_tool_calls,
        total_tokens,
        headline,
        subtitle: sub_parts.join(" · "),
        counter_label,
    })
}

/// Extract `![alt](src)` image links from Markdown text (ignoring fenced code blocks).
pub fn extract_markdown_image_refs(markdown: &str) -> Vec<MarkdownImageRef> {
    if !markdown.contains("![") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut in_fence = false;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut cursor = 0usize;
        while let Some(rel) = line[cursor..].find("![") {
            let start = cursor + rel + 2;
            let Some(alt_end_rel) = line[start..].find("](") else {
                break;
            };
            let alt = &line[start..start + alt_end_rel];
            let url_start = start + alt_end_rel + 2;
            let Some(url_end_rel) = line[url_start..].find(')') else {
                break;
            };
            let raw_src = line[url_start..url_start + url_end_rel].trim();
            // Strip optional markdown title (`url "title"`).
            let src = raw_src
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(['<', '>']);
            if !src.is_empty() {
                out.push(MarkdownImageRef {
                    alt: alt.trim().to_string(),
                    src: src.to_string(),
                });
            }
            cursor = url_start + url_end_rel + 1;
        }
    }
    out
}

/// Resolve a Markdown image source (`sandbox:/...`, `file://...`, `/abs/path.png`, relative path,
/// or `/api/files/preview?path=...`) into a canonical workspace filesystem path when applicable.
pub fn resolve_workspace_image_path(src: &str, working_dir: Option<&str>) -> Option<String> {
    let trimmed = src.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
    {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix("sandbox:") {
        let path = rest.strip_prefix("//").unwrap_or(rest);
        if path.starts_with('/') {
            return Some(path.to_string());
        }
        if let Some(wd) = working_dir {
            return Some(format!("{}/{}", wd.trim_end_matches('/'), path));
        }
        return Some(format!("/{path}"));
    }

    if let Some(rest) = trimmed.strip_prefix("file://") {
        if rest.starts_with('/') {
            return Some(rest.to_string());
        }
        return Some(format!("/{rest}"));
    }

    if let Some((_, query)) = trimmed.split_once("/api/files/preview?") {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("path=") {
                return Some(percent_decode_simple(val));
            }
        }
    }

    if trimmed.starts_with('/') {
        return Some(trimmed.to_string());
    }

    if let Some(wd) = working_dir {
        let clean = trimmed.strip_prefix("./").unwrap_or(trimmed);
        return Some(format!("{}/{}", wd.trim_end_matches('/'), clean));
    }

    None
}

fn percent_decode_simple(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_phases_split_on_headed_milestones_and_condense_unheaded_steps() {
        let mut turn = ChatTurn::assistant("t-amp");
        let t1 = ToolCallView::new("c1", "bash", ToolCallStatus::Completed, "pwd");
        let t2 = ToolCallView::new("c2", "write", ToolCallStatus::Completed, "game.js");
        let t3 = ToolCallView::new("c3", "read", ToolCallStatus::Completed, "art.js");
        turn.tools = vec![t1, t2, t3];
        turn.work_steps = vec![
            WorkStep::Tool {
                tool_id: "c1".into(),
            },
            WorkStep::Thought {
                id: "th1".into(),
                content: "**Writing game loop**\nBuilding physics first.".into(),
            },
            WorkStep::Tool {
                tool_id: "c2".into(),
            },
            WorkStep::Tool {
                tool_id: "c3".into(),
            },
            WorkStep::Thought {
                id: "th2".into(),
                content: "**Summarizing results**\nVerified physics and rendering passes.".into(),
            },
        ];

        let phases = build_work_phases(&turn, false);
        assert_eq!(phases.len(), 3, "should split into 3 Amp milestone phases");
        assert_eq!(
            summarize_work_phase(&phases[1], false).title,
            "Writing game loop"
        );
        assert_eq!(
            summarize_work_phase(&phases[2], false).title,
            "Summarizing results"
        );

        // Finished empty heading-only thought phases without tools or body are pruned.
        turn.work_steps.push(WorkStep::Thought {
            id: "th3".into(),
            content: "**Preparing secondary pipeline**".into(),
        });
        assert_eq!(
            build_work_phases(&turn, false).len(),
            3,
            "empty heading-only trailing phase should be dropped"
        );

        // Unheaded consecutive thoughts + tools stay condensed into 1 phase.
        let mut unheaded = ChatTurn::assistant("t-unheaded");
        unheaded.tools = vec![
            ToolCallView::new("u1", "read", ToolCallStatus::Completed, "a.rs"),
            ToolCallView::new("u2", "read", ToolCallStatus::Completed, "b.rs"),
        ];
        unheaded.work_steps = vec![
            WorkStep::Thought {
                id: "th-a".into(),
                content: "Inspecting first file.".into(),
            },
            WorkStep::Tool {
                tool_id: "u1".into(),
            },
            WorkStep::Thought {
                id: "th-b".into(),
                content: "Checking second file.".into(),
            },
            WorkStep::Tool {
                tool_id: "u2".into(),
            },
        ];
        let grouped = build_work_phases(&unheaded, false);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].steps.len(), 4);
    }

    #[test]
    fn subagent_dock_excludes_main_agent_clears_on_new_task_and_archives_prior_turns() {
        let make_child = |id: &str, status: ChildAgentStatus, updated: &str| ChildAgentView {
            child_session_id: id.into(),
            parent_session_id: "parent-main".into(),
            title: format!("Task {id}"),
            task: format!("Task {id}"),
            mode: "write".into(),
            model: "inherit".into(),
            background: true,
            worktree: false,
            status,
            current_tool: (status == ChildAgentStatus::Running).then(|| "edit".into()),
            tool_calls: 4,
            tokens_used: 1200,
            stop_reason: None,
            summary: None,
            started_at_ms: Some(1_000),
            updated_at: updated.into(),
        };

        // Main parent session is never included.
        assert!(build_subagent_dock_model(
            &[make_child(
                "parent-main",
                ChildAgentStatus::Running,
                "2026-11-29T10:00:00Z"
            )],
            &[],
            Some("parent-main"),
        )
        .is_none());

        let mut old_asst = ChatTurn::assistant("a1");
        let mut old_spawn = ToolCallView::new(
            "tc1",
            "spawn_agent",
            ToolCallStatus::Completed,
            "Build art.js",
        );
        old_spawn.child_session_id = Some("child-old".into());
        old_asst.tools.push(old_spawn);

        let turns_new_task = vec![
            ChatTurn::user("u1", "Build game"),
            old_asst.clone(),
            ChatTurn::user("u2", "Explain the score loop"),
        ];

        // Starting a new task without subagents clears the bottom stack.
        assert!(build_subagent_dock_model(
            &[make_child(
                "child-old",
                ChildAgentStatus::Completed,
                "2026-11-29T09:00:00Z"
            )],
            &turns_new_task,
            Some("parent-main"),
        )
        .is_none());

        // New task spawns 1 subagent -> 1/1 active + 1 archived.
        let mut new_asst = ChatTurn::assistant("a2");
        let mut new_spawn =
            ToolCallView::new("tc2", "spawn_agent", ToolCallStatus::Running, "Add audio");
        new_spawn.child_session_id = Some("child-new".into());
        new_asst.tools.push(new_spawn);
        let mut turns_with_new = turns_new_task;
        turns_with_new.push(new_asst);

        let dock = build_subagent_dock_model(
            &[
                make_child(
                    "parent-main",
                    ChildAgentStatus::Running,
                    "2026-11-29T10:05:00Z",
                ),
                make_child(
                    "child-old",
                    ChildAgentStatus::Completed,
                    "2026-11-29T09:00:00Z",
                ),
                make_child(
                    "child-new",
                    ChildAgentStatus::Running,
                    "2026-11-29T10:00:00Z",
                ),
            ],
            &turns_with_new,
            Some("parent-main"),
        )
        .expect("active dock");
        assert_eq!(dock.total_count, 1);
        assert_eq!(
            dock.agents[0].child_session_id.as_deref(),
            Some("child-new")
        );
        assert_eq!(dock.headline, "1 subagent running");
        assert_eq!(dock.archived_count, 1);
        assert_eq!(
            dock.archived_agents[0].child_session_id.as_deref(),
            Some("child-old")
        );
    }

    #[test]
    fn extracts_and_resolves_sandbox_markdown_images() {
        let md = "Preview:\n![Gameplay](sandbox:/mnt/data/Work/game/preview.gif)\n```\n![Ignored](sandbox:/ignored.png)\n```";
        let refs = extract_markdown_image_refs(md);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].alt, "Gameplay");
        assert_eq!(
            resolve_workspace_image_path(&refs[0].src, Some("/mnt/data/Work/game")).as_deref(),
            Some("/mnt/data/Work/game/preview.gif")
        );
    }
}
