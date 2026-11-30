//! Lightweight git helpers shared by server and clients.

mod changes;
mod command;
mod model;
mod ops;
mod pr;
mod status;
#[cfg(test)]
mod tests;

pub use changes::{
    changes, changes_with_scope, file_diff, file_diff_with_scope, project_changes,
    project_changes_with_scope, project_file_diff, project_file_diff_with_scope,
};
pub use command::{checkout, resolve_repo_root, should_suppress_display};
pub use model::{
    GitBranchSummary, GitChangedFileSummary, GitChangesSummary, GitDiffScope, GitFileDiff,
    GitInitOutcome, GitShipMode, GitShipOutcome, GitShipRequest, GitStatusSummary,
    GitWorktreeCreateOutcome, GitWorktreeRemoveOutcome, GitWorktreeSummary,
};
pub use ops::{
    collect_ship_context, create_worktree, ensure_project_git_repo, fetch, init_repo,
    remove_worktree, ship,
};
pub use status::{branches, status, worktrees};
