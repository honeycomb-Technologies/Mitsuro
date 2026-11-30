use serde::{Deserialize, Serialize};

// ============================================================================
// Git Types
// ============================================================================

#[derive(Deserialize)]
pub struct GitQuery {
    /// Optional path to inspect. If omitted, defaults to current workspace path.
    pub path: Option<String>,
    /// Diff scope (`working_tree` default, or `branch`).
    pub scope: Option<String>,
}

#[derive(Serialize)]
pub struct GitStatusResponse {
    pub in_repo: bool,
    pub repo_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_repo_root: Option<String>,
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub has_remote: bool,
    pub is_unborn_head: bool,
    pub is_linked_worktree: bool,
    pub branch_files: usize,
    pub branch_additions: usize,
    pub branch_deletions: usize,
    pub worktree_additions: usize,
    pub worktree_deletions: usize,
    pub pr_number: Option<u64>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub total_changes: usize,
}

#[derive(Serialize)]
pub struct GitChangedFileResponse {
    pub path: String,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Serialize)]
pub struct GitChangesResponse {
    pub in_repo: bool,
    pub repo_root: Option<String>,
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    pub files: Vec<GitChangedFileResponse>,
    pub truncated: bool,
}

#[derive(Deserialize)]
pub struct GitDiffQuery {
    /// Optional repository path. If omitted, defaults to the current workspace.
    pub path: Option<String>,
    /// Repository-relative file path selected from `/git/changes`.
    pub file: String,
    /// Diff scope (`working_tree` default, or `branch`).
    pub scope: Option<String>,
}

#[derive(Serialize)]
pub struct GitFileDiffResponse {
    pub path: String,
    pub patch: String,
    pub truncated: bool,
    pub binary: bool,
}

#[derive(Serialize)]
pub struct GitBranchResponse {
    pub name: String,
    pub is_current: bool,
    pub upstream: Option<String>,
    pub is_remote: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_out_worktree: Option<String>,
}

#[derive(Serialize)]
pub struct GitBranchesResponse {
    pub repo_root: String,
    pub branches: Vec<GitBranchResponse>,
}

#[derive(Serialize)]
pub struct GitWorktreeResponse {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_current: bool,
    pub is_main: bool,
}

#[derive(Serialize)]
pub struct GitWorktreesResponse {
    pub repo_root: String,
    pub worktrees: Vec<GitWorktreeResponse>,
}

#[derive(Deserialize)]
pub struct GitCheckoutRequest {
    /// Optional path within a repository.
    pub path: Option<String>,
    /// Branch to switch to.
    pub branch: String,
    /// If true, creates a new branch (`git checkout -b`).
    #[serde(default)]
    pub create: bool,
    /// Optional start point used when creating a new branch.
    pub start_point: Option<String>,
}

#[derive(Deserialize)]
pub struct GitInitRequest {
    pub path: Option<String>,
    pub default_branch: Option<String>,
    #[serde(default = "default_true")]
    pub seed_gitignore: bool,
}

#[derive(Serialize)]
pub struct GitInitResponse {
    pub repo_root: String,
    pub branch: String,
    pub already_initialized: bool,
    pub created_gitignore: bool,
    pub status: GitStatusResponse,
}

#[derive(Deserialize)]
pub struct GitFetchRequest {
    pub path: Option<String>,
}

#[derive(Serialize)]
pub struct GitFetchResponse {
    pub fetched: bool,
    pub status: GitStatusResponse,
}

#[derive(Deserialize)]
pub struct GitShipMessageRequest {
    pub path: Option<String>,
    /// Optional current session model so the server uses the same provider's fastest model.
    pub model: Option<String>,
}

#[derive(Serialize)]
pub struct GitShipMessageResponse {
    pub message: String,
    pub generated_by_model: bool,
}

#[derive(Deserialize)]
pub struct GitShipRequest {
    pub path: Option<String>,
    pub message: Option<String>,
    /// `"direct_main"` (default) or `"pull_request"`.
    #[serde(default)]
    pub mode: mitsuro_core::git::GitShipMode,
    #[serde(default = "default_true")]
    pub cleanup_worktree: bool,
    pub files: Option<Vec<String>>,
    /// Optional model hint if `message` is omitted and needs fast-model drafting.
    pub model: Option<String>,
}

#[derive(Serialize)]
pub struct GitShipResponse {
    pub commit_sha: Option<String>,
    pub commit_message: Option<String>,
    pub branch: String,
    pub mode: mitsuro_core::git::GitShipMode,
    pub pushed: bool,
    pub remote_ref: Option<String>,
    pub integrated_into_main: bool,
    pub removed_worktree: Option<String>,
    pub new_working_dir: Option<String>,
    pub pr_url: Option<String>,
    pub pr_number: Option<u64>,
    pub summary: String,
    pub status: GitStatusResponse,
}

#[derive(Deserialize)]
pub struct GitCreateWorktreeRequest {
    pub path: Option<String>,
    /// Human name or slug for the new worktree (`wt/<slug>`).
    pub name: String,
    pub base_ref: Option<String>,
}

#[derive(Serialize)]
pub struct GitCreateWorktreeResponse {
    pub repo_root: String,
    pub worktree_path: String,
    pub branch: String,
    pub base_ref: String,
}

#[derive(Deserialize)]
pub struct GitRemoveWorktreeRequest {
    pub path: Option<String>,
    pub worktree_path: String,
    #[serde(default = "default_true")]
    pub delete_branch: bool,
    #[serde(default)]
    pub force: bool,
}

#[derive(Serialize)]
pub struct GitRemoveWorktreeResponse {
    pub main_repo_root: String,
    pub removed_path: String,
    pub deleted_branch: Option<String>,
}

fn default_true() -> bool {
    true
}
