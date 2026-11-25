//! Lean streaming child-agent engine (`spawn_agent`).
//!
//! Child agents execute through the exact same streaming `AgenticOrchestrator`
//! loop as the parent session, persisted as linked child sessions in SQLite
//! (`parent_session_id = parent`). There is no duplicate non-streaming loop,
//! no XML report parser, and no localhost SQLite lease-renewal daemon.

mod runner;
mod worktree;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use runner::{prepare_child_session, run_child_agent, ChildRunParams};
pub use worktree::{WorktreeDiffSummary, WorktreeHandle};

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
            "[BACKGROUND AGENT COMPLETE]\nchild_session_id: {}\nmode: {}\nmodel: {}\nstatus: {} ({})\ntool_calls: {}\ntokens_used: {}\n",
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

#[derive(Debug)]
struct ActiveChildEntry {
    parent_session_id: Option<String>,
    cancellation: CancellationToken,
}

#[derive(Debug, Default)]
struct ChildAgentRegistryInner {
    active: HashMap<String, ActiveChildEntry>,
    completion_tx: Option<mpsc::UnboundedSender<ChildCompletionEvent>>,
}

/// Process-local registry tracking running child agents and forwarding
/// background child completion wakes to the host runtime (e.g., `mitsuro-server`).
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

    pub fn has_completion_sender(&self) -> bool {
        self.inner
            .lock()
            .map(|guard| guard.completion_tx.as_ref().is_some_and(|tx| !tx.is_closed()))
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

    pub fn unregister(&self, child_session_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.active.remove(child_session_id);
        }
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
    }
}
