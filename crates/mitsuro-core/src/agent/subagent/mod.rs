//! Lean streaming child-agent engine (`spawn_agent`).
//!
//! Child agents execute through the exact same streaming `AgenticOrchestrator`
//! loop as the parent session, persisted as linked child sessions in SQLite
//! (`parent_session_id = parent`). There is no duplicate non-streaming loop,
//! no XML report parser, and no localhost SQLite lease-renewal daemon.

mod runner;
mod worktree;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use runner::{prepare_child_session, resolve_child_title, run_child_agent, ChildRunParams};
pub use worktree::{WorktreeDiffSummary, WorktreeHandle};

/// Canonical header prefix for parent steering messages emitted when a
/// background child agent finishes.
pub const BACKGROUND_AGENT_COMPLETE_PREFIX: &str = "[BACKGROUND AGENT COMPLETE]";

const MAX_RETAINED_SNAPSHOTS: usize = 64;
const MAX_RECENT_ACTIVITY_LINES: usize = 160;

/// Capability mode for a spawned child agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnAgentMode {
    /// Read-only codebase exploration, search, and architectural review.
    #[default]
    Read,
    /// Full coding tools (edits, patches, bash) bounded by parent permission mode.
    Write,
}

impl SpawnAgentMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// Model / reasoning tier for a spawned child agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnAgentModel {
    /// Inherit the parent session's model and default reasoning profile.
    #[default]
    Inherit,
    /// Fast, low-latency exploration (reduced reasoning effort and tighter turn budget).
    Fast,
    /// Deep architectural analysis / hard debugging (elevated reasoning effort and thinking).
    Oracle,
}

impl SpawnAgentModel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Fast => "fast",
            Self::Oracle => "oracle",
        }
    }
}

/// Request parameters for spawning one child agent.
#[derive(Debug, Clone)]
pub struct SpawnAgentRequest {
    /// Short, stable role/job name displayed in the UI (e.g. "Villa Environment Auditor").
    pub name: Option<String>,
    pub task: String,
    pub mode: SpawnAgentMode,
    pub model: SpawnAgentModel,
    pub worktree: bool,
    pub background: bool,
}

/// Completed output of a child agent run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnAgentOutput {
    pub child_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub mode: SpawnAgentMode,
    pub model: SpawnAgentModel,
    pub success: bool,
    pub stop_reason: String,
    pub response: String,
    pub tool_calls: usize,
    pub tokens_used: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeDiffSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Terminal notification emitted when a `background: true` child finishes,
/// allowing `mitsuro-server` to wake or steer the parent session.
#[derive(Debug, Clone)]
pub struct ChildCompletionEvent {
    pub child_session_id: String,
    pub parent_session_id: String,
    pub user_id: Option<String>,
    pub working_dir: PathBuf,
    pub project_dir: Option<PathBuf>,
    pub mode: SpawnAgentMode,
    pub model: SpawnAgentModel,
    pub success: bool,
    pub stop_reason: String,
    pub summary: String,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub worktree: Option<WorktreeDiffSummary>,
}

impl ChildCompletionEvent {
    /// Render the concise steering message injected into the parent session.
    pub fn to_parent_steering_text(&self) -> String {
        let status = if self.success { "completed" } else { "failed" };
        let mut text = format!(
            "{BACKGROUND_AGENT_COMPLETE_PREFIX}\nchild_session_id: {}\nmode: {}\nmodel: {}\nstatus: {} ({})\ntool_calls: {}\ntokens_used: {}\n",
            self.child_session_id,
            self.mode.as_str(),
            self.model.as_str(),
            status,
            self.stop_reason,
            self.tool_calls,
            self.tokens_used,
        );
        if let Some(worktree) = &self.worktree {
            if let Some(path) = &worktree.worktree_path {
                text.push_str(&format!("worktree_path: {}\n", path.display()));
            }
            if !worktree.changed_files.is_empty() {
                text.push_str(&format!(
                    "changed_files: {}\n",
                    worktree.changed_files.join(", ")
                ));
            }
            if !worktree.diff_stat.is_empty() {
                text.push_str(&format!("diff_stat:\n{}\n", worktree.diff_stat));
            }
        }
        text.push_str("\nResult:\n");
        text.push_str(self.summary.trim());
        text.push_str(
            "\n\nSynthesize these findings into your ongoing work without repeating work already completed by the child.",
        );
        text
    }
}

/// Parsed metadata from a persisted/live `[BACKGROUND AGENT COMPLETE]` wake
/// message so UI layers render it as a subagent completion event instead of a
/// user-authored chat bubble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedChildCompletion {
    pub child_session_id: String,
    pub mode: String,
    pub model: String,
    pub status: String,
    pub success: bool,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub result: String,
}

/// Parse a `[BACKGROUND AGENT COMPLETE]` steering payload if present.
pub fn parse_child_completion_text(text: &str) -> Option<ParsedChildCompletion> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix(BACKGROUND_AGENT_COMPLETE_PREFIX)?;
    let mut child_session_id = String::new();
    let mut mode = String::new();
    let mut model = String::new();
    let mut status = String::new();
    let mut tool_calls = 0usize;
    let mut tokens_used = 0usize;

    let (header, body) = match rest.split_once("\nResult:\n") {
        Some((h, b)) => (h, b),
        None => (rest, ""),
    };
    for line in header.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("child_session_id:") {
            child_session_id = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("mode:") {
            mode = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("model:") {
            model = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("status:") {
            status = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("tool_calls:") {
            tool_calls = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("tokens_used:") {
            tokens_used = value.trim().parse().unwrap_or(0);
        }
    }
    let result = body
        .strip_suffix("\n\nSynthesize these findings into your ongoing work without repeating work already completed by the child.")
        .unwrap_or(body)
        .trim()
        .to_string();
    let success = status.starts_with("completed");
    Some(ParsedChildCompletion {
        child_session_id,
        mode,
        model,
        status,
        success,
        tool_calls,
        tokens_used,
        result,
    })
}

/// Live lifecycle status of a spawned child agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildAgentStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl ChildAgentStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// Live observable state for one spawned child agent, used by TUI/server UIs
/// to display active spinners, current tool activity, and clickable live logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildAgentSnapshot {
    pub child_session_id: String,
    pub parent_session_id: Option<String>,
    /// Stable named job/role for this subagent (never mutated by live tool steps).
    #[serde(default)]
    pub title: String,
    pub task: String,
    pub mode: SpawnAgentMode,
    pub model: SpawnAgentModel,
    pub background: bool,
    pub worktree: bool,
    pub status: ChildAgentStatus,
    pub current_tool: Option<String>,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub stop_reason: Option<String>,
    pub summary: Option<String>,
    pub recent_activity: Vec<String>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[derive(Debug)]
struct ActiveChildEntry {
    parent_session_id: Option<String>,
    cancellation: CancellationToken,
}

#[derive(Debug, Default)]
struct ChildAgentRegistryInner {
    active: HashMap<String, ActiveChildEntry>,
    snapshots: HashMap<String, ChildAgentSnapshot>,
    snapshot_order: VecDeque<String>,
    completion_tx: Option<mpsc::UnboundedSender<ChildCompletionEvent>>,
    progress_tx: Option<mpsc::UnboundedSender<ChildAgentSnapshot>>,
}

/// Process-local registry tracking running child agents and forwarding
/// background child completion wakes and live snapshots to the host runtime.
#[derive(Debug, Clone, Default)]
pub struct ChildAgentRegistry {
    inner: Arc<Mutex<ChildAgentRegistryInner>>,
}

impl ChildAgentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_completion_sender(&self, tx: mpsc::UnboundedSender<ChildCompletionEvent>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.completion_tx = Some(tx);
        }
    }

    pub fn set_progress_sender(&self, tx: mpsc::UnboundedSender<ChildAgentSnapshot>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.progress_tx = Some(tx);
        }
    }

    pub fn has_completion_sender(&self) -> bool {
        self.inner
            .lock()
            .map(|guard| {
                guard
                    .completion_tx
                    .as_ref()
                    .is_some_and(|tx| !tx.is_closed())
            })
            .unwrap_or(false)
    }

    pub fn register(
        &self,
        child_session_id: impl Into<String>,
        parent_session_id: Option<String>,
        cancellation: CancellationToken,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.active.insert(
                child_session_id.into(),
                ActiveChildEntry {
                    parent_session_id,
                    cancellation,
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_with_meta(
        &self,
        child_session_id: impl Into<String>,
        parent_session_id: Option<String>,
        title: String,
        task: String,
        mode: SpawnAgentMode,
        model: SpawnAgentModel,
        background: bool,
        worktree: bool,
        cancellation: CancellationToken,
    ) {
        let child_id = child_session_id.into();
        let snapshot = ChildAgentSnapshot {
            child_session_id: child_id.clone(),
            parent_session_id: parent_session_id.clone(),
            title,
            task,
            mode,
            model,
            background,
            worktree,
            status: ChildAgentStatus::Running,
            current_tool: None,
            tool_calls: 0,
            tokens_used: 0,
            started_at_ms: now_unix_ms(),
            finished_at_ms: None,
            stop_reason: None,
            summary: None,
            recent_activity: Vec::new(),
        };
        let tx = if let Ok(mut guard) = self.inner.lock() {
            guard.active.insert(
                child_id.clone(),
                ActiveChildEntry {
                    parent_session_id,
                    cancellation,
                },
            );
            if !guard.snapshots.contains_key(&child_id) {
                guard.snapshot_order.push_back(child_id.clone());
            }
            guard.snapshots.insert(child_id, snapshot.clone());
            while guard.snapshot_order.len() > MAX_RETAINED_SNAPSHOTS {
                if let Some(oldest) = guard.snapshot_order.pop_front() {
                    if !guard.active.contains_key(&oldest) {
                        guard.snapshots.remove(&oldest);
                    } else {
                        guard.snapshot_order.push_back(oldest);
                        break;
                    }
                }
            }
            guard.progress_tx.clone()
        } else {
            None
        };
        if let Some(tx) = tx {
            let _ = tx.send(snapshot);
        }
    }

    pub fn record_activity(
        &self,
        child_session_id: &str,
        current_tool: Option<Option<String>>,
        tool_calls: Option<usize>,
        tokens_used: Option<usize>,
        activity_line: Option<String>,
    ) {
        let updated = if let Ok(mut guard) = self.inner.lock() {
            let snapshot = if let Some(snapshot) = guard.snapshots.get_mut(child_session_id) {
                if let Some(tool) = current_tool {
                    snapshot.current_tool = tool;
                }
                if let Some(calls) = tool_calls {
                    snapshot.tool_calls = calls;
                }
                if let Some(tokens) = tokens_used {
                    snapshot.tokens_used = snapshot.tokens_used.max(tokens);
                }
                if let Some(line) = activity_line {
                    let trimmed = line.trim_end();
                    if !trimmed.is_empty() {
                        if snapshot.recent_activity.len() >= MAX_RECENT_ACTIVITY_LINES {
                            snapshot.recent_activity.remove(0);
                        }
                        snapshot.recent_activity.push(trimmed.to_string());
                    }
                }
                Some(snapshot.clone())
            } else {
                None
            };
            snapshot.map(|snap| (snap, guard.progress_tx.clone()))
        } else {
            None
        };
        if let Some((snapshot, Some(tx))) = updated {
            let _ = tx.send(snapshot);
        }
    }

    pub fn finish(
        &self,
        child_session_id: &str,
        status: ChildAgentStatus,
        stop_reason: String,
        summary: Option<String>,
        tool_calls: usize,
        tokens_used: usize,
    ) {
        let updated = if let Ok(mut guard) = self.inner.lock() {
            guard.active.remove(child_session_id);
            let snapshot = if let Some(snapshot) = guard.snapshots.get_mut(child_session_id) {
                snapshot.status = status;
                snapshot.current_tool = None;
                snapshot.tool_calls = tool_calls;
                snapshot.tokens_used = snapshot.tokens_used.max(tokens_used);
                snapshot.finished_at_ms = Some(now_unix_ms());
                snapshot.stop_reason = Some(stop_reason);
                if let Some(text) = summary {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        snapshot.summary = Some(trimmed.to_string());
                    }
                }
                Some(snapshot.clone())
            } else {
                None
            };
            snapshot.map(|snap| (snap, guard.progress_tx.clone()))
        } else {
            None
        };
        if let Some((snapshot, Some(tx))) = updated {
            let _ = tx.send(snapshot);
        }
    }

    pub fn unregister(&self, child_session_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.active.remove(child_session_id);
        }
    }

    pub fn cancel_child(&self, child_session_id: &str) -> bool {
        let token = self.inner.lock().ok().and_then(|guard| {
            guard
                .active
                .get(child_session_id)
                .map(|e| e.cancellation.clone())
        });
        if let Some(token) = token {
            token.cancel();
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self, child_session_id: &str) -> Option<ChildAgentSnapshot> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.snapshots.get(child_session_id).cloned())
    }

    /// Return snapshots for `parent_session_id`: running children first
    /// (ordered by start time), followed by finished children (newest first).
    pub fn snapshots_for_parent(&self, parent_session_id: &str) -> Vec<ChildAgentSnapshot> {
        let mut items: Vec<ChildAgentSnapshot> = self
            .inner
            .lock()
            .map(|guard| {
                guard
                    .snapshots
                    .values()
                    .filter(|snap| snap.parent_session_id.as_deref() == Some(parent_session_id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        items.sort_by(|left, right| {
            right
                .status
                .is_active()
                .cmp(&left.status.is_active())
                .then_with(|| {
                    if left.status.is_active() {
                        left.started_at_ms.cmp(&right.started_at_ms)
                    } else {
                        right
                            .finished_at_ms
                            .unwrap_or(right.started_at_ms)
                            .cmp(&left.finished_at_ms.unwrap_or(left.started_at_ms))
                    }
                })
                .then_with(|| left.child_session_id.cmp(&right.child_session_id))
        });
        items
    }

    pub fn notify_completion(&self, event: ChildCompletionEvent) -> bool {
        let sender = self
            .inner
            .lock()
            .ok()
            .and_then(|guard| guard.completion_tx.clone());
        sender.is_some_and(|tx| tx.send(event).is_ok())
    }

    /// Cancel every active child spawned by `parent_session_id`.
    pub fn cancel_for_parent(&self, parent_session_id: &str) -> usize {
        let tokens: Vec<CancellationToken> = self
            .inner
            .lock()
            .map(|guard| {
                guard
                    .active
                    .values()
                    .filter(|entry| entry.parent_session_id.as_deref() == Some(parent_session_id))
                    .map(|entry| entry.cancellation.clone())
                    .collect()
            })
            .unwrap_or_default();
        let count = tokens.len();
        for token in tokens {
            token.cancel();
        }
        count
    }

    /// Cancel all active child agents (used during graceful shutdown).
    pub fn cancel_all(&self) -> usize {
        let tokens: Vec<CancellationToken> = self
            .inner
            .lock()
            .map(|guard| {
                guard
                    .active
                    .values()
                    .map(|entry| entry.cancellation.clone())
                    .collect()
            })
            .unwrap_or_default();
        let count = tokens.len();
        for token in tokens {
            token.cancel();
        }
        count
    }

    pub fn active_count(&self) -> usize {
        self.inner
            .lock()
            .map(|guard| guard.active.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_cancels_only_matching_parent_children() {
        let registry = ChildAgentRegistry::new();
        let token_a = CancellationToken::new();
        let token_b = CancellationToken::new();

        registry.register("child-a", Some("parent-1".into()), token_a.clone());
        registry.register("child-b", Some("parent-2".into()), token_b.clone());
        assert_eq!(registry.active_count(), 2);

        assert_eq!(registry.cancel_for_parent("parent-1"), 1);
        assert!(token_a.is_cancelled());
        assert!(!token_b.is_cancelled());

        registry.unregister("child-a");
        assert_eq!(registry.active_count(), 1);
    }

    #[test]
    fn completion_steering_text_includes_worktree_and_summary() {
        let event = ChildCompletionEvent {
            child_session_id: "child-1".into(),
            parent_session_id: "parent-1".into(),
            user_id: None,
            working_dir: PathBuf::from("/tmp/repo"),
            project_dir: Some(PathBuf::from("/tmp/repo")),
            mode: SpawnAgentMode::Write,
            model: SpawnAgentModel::Oracle,
            success: true,
            stop_reason: "completed".into(),
            summary: "Fixed the auth race condition.".into(),
            tool_calls: 4,
            tokens_used: 1200,
            worktree: Some(WorktreeDiffSummary {
                worktree_path: Some(PathBuf::from("/tmp/wt/child-1")),
                retained: true,
                changed_files: vec!["src/auth.rs".into()],
                diff_stat: " src/auth.rs | 10 +++--".into(),
                diff: String::new(),
            }),
        };

        let text = event.to_parent_steering_text();
        assert!(text.contains("[BACKGROUND AGENT COMPLETE]"));
        assert!(text.contains("child-1"));
        assert!(text.contains("src/auth.rs"));
        assert!(text.contains("Fixed the auth race condition."));

        let parsed = parse_child_completion_text(&text).expect("parsed child completion");
        assert_eq!(parsed.child_session_id, "child-1");
        assert_eq!(parsed.mode, "write");
        assert_eq!(parsed.model, "oracle");
        assert!(parsed.success);
        assert_eq!(parsed.tool_calls, 4);
        assert_eq!(parsed.tokens_used, 1200);
        assert_eq!(parsed.result, "Fixed the auth race condition.");
    }

    #[test]
    fn registry_tracks_live_snapshots_and_emits_progress_updates() {
        let registry = ChildAgentRegistry::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        registry.set_progress_sender(tx);

        let token = CancellationToken::new();
        registry.register_with_meta(
            "child-live",
            Some("parent-1".into()),
            "Auth Store Auditor".into(),
            "Audit auth store".into(),
            SpawnAgentMode::Read,
            SpawnAgentModel::Fast,
            true,
            false,
            token,
        );
        let first = rx.try_recv().expect("initial snapshot");
        assert_eq!(first.status, ChildAgentStatus::Running);
        assert_eq!(first.title, "Auth Store Auditor");
        assert_eq!(first.task, "Audit auth store");

        registry.record_activity(
            "child-live",
            Some(Some("read src/auth.rs".into())),
            Some(1),
            Some(500),
            Some("▸ read src/auth.rs".into()),
        );
        let second = rx.try_recv().expect("activity snapshot");
        assert_eq!(second.current_tool.as_deref(), Some("read src/auth.rs"));
        assert_eq!(second.tool_calls, 1);
        assert_eq!(second.tokens_used, 500);
        assert_eq!(second.recent_activity, vec!["▸ read src/auth.rs"]);

        registry.finish(
            "child-live",
            ChildAgentStatus::Completed,
            "completed".into(),
            Some("No issues found.".into()),
            2,
            900,
        );
        let done = rx.try_recv().expect("finished snapshot");
        assert_eq!(done.status, ChildAgentStatus::Completed);
        assert_eq!(done.summary.as_deref(), Some("No issues found."));
        assert_eq!(registry.active_count(), 0);
        assert_eq!(registry.snapshots_for_parent("parent-1").len(), 1);
    }
}
