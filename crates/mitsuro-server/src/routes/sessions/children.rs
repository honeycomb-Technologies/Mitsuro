use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    Json,
};
use mitsuro_core::agent::parse_child_completion_text;

use super::{load_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::SessionChildAgentResponse;
use crate::AppState;

struct PersistedChildCompletion {
    mode: String,
    model: String,
    status: String,
    stop_reason: Option<String>,
    tool_calls: usize,
    tokens_used: usize,
    summary: Option<String>,
}

fn parse_persisted_completions(
    raw_messages: &[(String, String)],
) -> HashMap<String, PersistedChildCompletion> {
    let mut completions = HashMap::new();
    for (role, content_json) in raw_messages {
        if role != "user" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(content_json) else {
            continue;
        };
        let Some(blocks) = value.as_array() else {
            continue;
        };
        let text = blocks
            .iter()
            .filter_map(|block| {
                if block.get("type").and_then(|v| v.as_str()) == Some("text") {
                    block.get("text").and_then(|v| v.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let Some(parsed) = parse_child_completion_text(&text) else {
            continue;
        };
        let (status_head, stop_reason) = match parsed.status.split_once('(') {
            Some((head, tail)) => (
                head.trim(),
                Some(tail.trim_end_matches(')').trim().to_string()).filter(|s| !s.is_empty()),
            ),
            None => (parsed.status.trim(), None),
        };
        let status = if parsed.success {
            "completed"
        } else if status_head.eq_ignore_ascii_case("cancelled")
            || stop_reason
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("cancelled"))
        {
            "cancelled"
        } else {
            "failed"
        };
        completions.insert(
            parsed.child_session_id,
            PersistedChildCompletion {
                mode: parsed.mode,
                model: parsed.model,
                status: status.to_string(),
                stop_reason,
                tool_calls: parsed.tool_calls,
                tokens_used: parsed.tokens_used,
                summary: (!parsed.result.is_empty()).then_some(parsed.result),
            },
        );
    }
    completions
}

fn clean_child_title(title: &str) -> String {
    let trimmed = title.trim();
    trimmed
        .strip_prefix("Agent:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

/// Recover persisted `tool_calls` and final assistant summary directly from a
/// child session's own messages when the parent's `[BACKGROUND AGENT COMPLETE]`
/// wake has been pruned by compaction.
fn summarize_persisted_child_messages(
    raw_messages: &[(String, String)],
) -> (usize, Option<String>) {
    let mut tool_calls = 0usize;
    let mut last_summary: Option<String> = None;

    for (role, content_json) in raw_messages {
        if role != "assistant" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(content_json) else {
            continue;
        };
        if let Some(text) = value.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                last_summary = Some(trimmed.to_string());
            }
            continue;
        }
        let Some(blocks) = value.as_array() else {
            continue;
        };
        let mut message_texts = Vec::new();
        for block in blocks {
            match block.get("type").and_then(|v| v.as_str()) {
                Some("tool_use") => tool_calls += 1,
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            message_texts.push(trimmed);
                        }
                    }
                }
                _ => {}
            }
        }
        if !message_texts.is_empty() {
            last_summary = Some(message_texts.join("\n\n"));
        }
    }

    (tool_calls, last_summary)
}

/// List contained delegated child agent sessions belonging to `:id`, merging
/// live in-process registry telemetry with persisted child sessions so clients
/// can render a stacked bottom agent dock and inspect any child transcript.
pub(super) async fn list_session_children(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<Vec<SessionChildAgentResponse>>, AppError> {
    let session_manager = open_session_manager(&state)?;
    let _parent = load_owned_session(&session_manager, &id, user.as_ref())?;

    let persisted_children = session_manager.list_child_sessions(&id)?;
    let raw_parent_messages = session_manager
        .load_session_messages(&id)
        .unwrap_or_default();
    let persisted_completions = parse_persisted_completions(&raw_parent_messages);

    let live_snapshots = state
        .tool_registry
        .child_agent_registry()
        .snapshots_for_parent(&id);
    let active_inputs = state.session_inputs.read().await;

    let mut by_id: HashMap<String, SessionChildAgentResponse> = HashMap::new();
    let mut persisted_by_id: HashMap<String, mitsuro_core::storage::SessionInfo> =
        persisted_children
            .into_iter()
            .map(|session| (session.id.clone(), session))
            .collect();

    for snap in live_snapshots {
        let persisted = persisted_by_id.remove(&snap.child_session_id);
        let completion = persisted_completions.get(&snap.child_session_id);
        let updated_at = persisted
            .as_ref()
            .map(|s| s.updated_at.to_rfc3339())
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        let title = if !snap.title.trim().is_empty() {
            clean_child_title(&snap.title)
        } else {
            persisted
                .as_ref()
                .map(|s| clean_child_title(&s.title))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| clean_child_title(&snap.task))
        };

        by_id.insert(
            snap.child_session_id.clone(),
            SessionChildAgentResponse {
                child_session_id: snap.child_session_id,
                parent_session_id: id.clone(),
                title,
                task: snap.task,
                mode: snap.mode.as_str().to_string(),
                model: snap.model.as_str().to_string(),
                background: snap.background,
                worktree: snap.worktree,
                status: snap.status.as_str().to_string(),
                current_tool: snap.current_tool,
                tool_calls: snap.tool_calls.max(completion.map_or(0, |c| c.tool_calls)),
                tokens_used: snap
                    .tokens_used
                    .max(completion.map_or(0, |c| c.tokens_used)),
                started_at_ms: Some(snap.started_at_ms),
                finished_at_ms: snap.finished_at_ms,
                stop_reason: snap
                    .stop_reason
                    .or_else(|| completion.and_then(|c| c.stop_reason.clone())),
                summary: snap
                    .summary
                    .or_else(|| completion.and_then(|c| c.summary.clone())),
                recent_activity: snap.recent_activity,
                updated_at,
            },
        );
    }

    for (child_id, child) in persisted_by_id {
        let completion = persisted_completions.get(&child_id);
        let is_live_input = active_inputs.contains_key(&child_id);
        let status = if is_live_input {
            "running".to_string()
        } else if let Some(comp) = completion {
            comp.status.clone()
        } else if matches!(child.agent_state.as_str(), "error" | "failed") {
            "failed".to_string()
        } else if matches!(
            child.agent_state.as_str(),
            "streaming" | "thinking" | "tool_executing" | "awaiting_input"
        ) {
            // Persisted row without an active in-process handle after a server
            // restart cannot still be running; mark failed/interrupted rather
            // than spinning forever.
            "failed".to_string()
        } else {
            "completed".to_string()
        };
        let (fallback_tool_calls, fallback_summary) = if completion.is_none()
            || completion.is_some_and(|c| c.tool_calls == 0 || c.summary.is_none())
        {
            session_manager
                .load_session_messages(&child_id)
                .map(|rows| summarize_persisted_child_messages(&rows))
                .unwrap_or((0, None))
        } else {
            (0, None)
        };
        let title = clean_child_title(&child.title);
        by_id.insert(
            child_id.clone(),
            SessionChildAgentResponse {
                child_session_id: child_id,
                parent_session_id: id.clone(),
                title: title.clone(),
                task: title,
                mode: completion
                    .map(|c| c.mode.clone())
                    .unwrap_or_else(|| "write".to_string()),
                model: completion
                    .map(|c| c.model.clone())
                    .or(child.model)
                    .unwrap_or_else(|| "inherit".to_string()),
                background: true,
                worktree: false,
                status,
                current_tool: None,
                tool_calls: completion
                    .map_or(0, |c| c.tool_calls)
                    .max(fallback_tool_calls),
                tokens_used: completion
                    .map(|c| c.tokens_used)
                    .unwrap_or_else(|| child.token_count.unwrap_or(0)),
                started_at_ms: None,
                finished_at_ms: None,
                stop_reason: completion.and_then(|c| c.stop_reason.clone()),
                summary: completion
                    .and_then(|c| c.summary.clone())
                    .or(fallback_summary),
                recent_activity: Vec::new(),
                updated_at: child.updated_at.to_rfc3339(),
            },
        );
    }

    drop(active_inputs);

    let mut items: Vec<SessionChildAgentResponse> = by_id.into_values().collect();
    items.sort_by(|left, right| {
        let left_active = left.status == "running";
        let right_active = right.status == "running";
        right_active
            .cmp(&left_active)
            .then_with(|| {
                if left_active {
                    left.started_at_ms
                        .unwrap_or(u64::MAX)
                        .cmp(&right.started_at_ms.unwrap_or(u64::MAX))
                } else {
                    right.updated_at.cmp(&left.updated_at)
                }
            })
            .then_with(|| left.child_session_id.cmp(&right.child_session_id))
    });

    Ok(Json(items))
}
