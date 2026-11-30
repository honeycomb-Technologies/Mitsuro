use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Diff scope for `/api/git/changes` and `/api/git/diff`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitDiffScope {
    /// Uncommitted changes (index + working tree vs `HEAD`, plus untracked files).
    /// Clears immediately once committed/shipped.
    #[default]
    WorkingTree,
    /// Unpushed / branch changes relative to upstream or `merge-base(HEAD, main)`.
    Branch,
}

impl GitDiffScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkingTree => "working_tree",
            Self::Branch => "branch",
        }
    }

    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("branch" | "unpushed") => Self::Branch,
            _ => Self::WorkingTree,
        }
    }
}

/// How `/api/git/ship` integrates and publishes changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitShipMode {
    /// Commit and push directly to the trunk branch (`main`/`master`), integrating
    /// and optionally cleaning up a linked worktree in one step.
    #[default]
    DirectMain,
    /// Commit, push the current feature/worktree branch, and open or reuse a GitHub PR.
    PullRequest,
}

/// Condensed repository status for UI surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusSummary {
    pub repo_root: PathBuf,
    pub main_repo_root: Option<PathBuf>,
    pub branch: Option<String>,
    pub default_branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub has_remote: bool,
    pub is_unborn_head: bool,
    pub is_linked_worktree: bool,
    /// Files changed in branch diff (typically merge-base..HEAD).
    pub branch_files: usize,
    /// Added lines in branch diff.
    pub branch_additions: usize,
    /// Deleted lines in branch diff.
    pub branch_deletions: usize,
    /// Added lines in the current uncommitted tracked diff.
    pub worktree_additions: usize,
    /// Deleted lines in the current uncommitted tracked diff.
    pub worktree_deletions: usize,
    /// Current branch PR number (if discoverable).
    pub pr_number: Option<u64>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicted: usize,
    /// Exact count of unique dirty paths (never double-counts `MM` files).
    pub dirty_files: usize,
}

impl GitStatusSummary {
    pub fn total_changes(&self) -> usize {
        self.dirty_files
    }
}

/// Branch metadata (local or remote-only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranchSummary {
    pub name: String,
    pub is_current: bool,
    pub upstream: Option<String>,
    pub is_remote: bool,
    /// Worktree path if this branch is currently checked out in a linked/main worktree.
    pub checked_out_worktree: Option<PathBuf>,
}

/// Worktree metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeSummary {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_current: bool,
    pub is_main: bool,
}

/// A changed file relative to the selected diff scope used by the Changes surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChangedFileSummary {
    pub path: String,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
}

/// Repository changes available for file-by-file inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChangesSummary {
    pub repo_root: PathBuf,
    pub scope: GitDiffScope,
    pub base_ref: Option<String>,
    pub files: Vec<GitChangedFileSummary>,
    pub truncated: bool,
}

/// A bounded patch for a single changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileDiff {
    pub path: String,
    pub patch: String,
    pub truncated: bool,
    pub binary: bool,
}

/// Result of initializing a repository (`git init -b main`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitInitOutcome {
    pub repo_root: PathBuf,
    pub branch: String,
    pub already_initialized: bool,
    pub created_gitignore: bool,
}

/// Result of creating a session worktree (`wt/<slug>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeCreateOutcome {
    pub repo_root: PathBuf,
    pub worktree_path: PathBuf,
    pub branch: String,
    pub base_ref: String,
}

/// Result of removing a linked worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeRemoveOutcome {
    pub main_repo_root: PathBuf,
    pub removed_path: PathBuf,
    pub deleted_branch: Option<String>,
}

/// Request payload for `git::ship`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitShipRequest {
    pub message: Option<String>,
    pub mode: GitShipMode,
    pub cleanup_worktree: bool,
    pub files: Option<Vec<String>>,
}

/// Result of shipping changes to `main` or opening a PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitShipOutcome {
    pub commit_sha: Option<String>,
    pub commit_message: Option<String>,
    pub branch: String,
    pub mode: GitShipMode,
    pub pushed: bool,
    pub remote_ref: Option<String>,
    pub integrated_into_main: bool,
    pub removed_worktree: Option<PathBuf>,
    pub new_working_dir: Option<PathBuf>,
    pub pr_url: Option<String>,
    pub pr_number: Option<u64>,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct BranchDiffSummary {
    pub(super) files: usize,
    pub(super) additions: usize,
    pub(super) deletions: usize,
}
