//! Native Git tool backed by `git2` (structured status, diff, log, branches, commit).

use std::path::Path;

use async_trait::async_trait;
use git2::{
    BranchType, DiffFormat, DiffOptions, IndexAddOption, Repository, Status, StatusOptions,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::tools::parse_params;
use crate::tools::registry::{Tool, ToolContext, ToolResult};

pub struct GitTool;

const MAX_DIFF_BYTES: usize = 32 * 1024;
const DEFAULT_LOG_LIMIT: usize = 15;
const MAX_LOG_LIMIT: usize = 50;

#[derive(Deserialize)]
struct Params {
    action: String,
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    stage_all: bool,
}

#[async_trait]
impl Tool for GitTool {
    fn name(&self) -> &str {
        "git"
    }

    fn description(&self) -> &str {
        "Structured native Git operations (`status`, `diff`, `log`, `branches`, `commit`) using libgit2 without spawning noisy shell pipelines."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["status", "diff", "log", "branches", "commit"],
                    "description": "Git operation to perform"
                },
                "staged": {
                    "type": "boolean",
                    "description": "For diff: inspect staged index changes instead of working tree changes"
                },
                "path": {
                    "type": "string",
                    "description": "Optional repository-relative path filter for diff"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 50,
                    "description": "Maximum commits to return for action='log' (default 15)"
                },
                "message": {
                    "type": "string",
                    "description": "Commit message (required for action='commit')"
                },
                "paths": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Specific repository-relative paths to stage before committing"
                },
                "stage_all": {
                    "type": "boolean",
                    "description": "For commit: stage all modified/deleted tracked files before committing"
                }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if params.action == "commit" && ctx.plan_mode {
            return ToolResult::error_with_code(
                "plan_mode_blocked",
                "Cannot create git commits while in Plan mode",
            );
        }

        let workdir = ctx.working_dir.clone();
        let result = tokio::task::spawn_blocking(move || run_git_action(&workdir, params)).await;
        match result {
            Ok(tool_result) => tool_result,
            Err(err) => ToolResult::error(format!("git task panicked: {err}")),
        }
    }
}

fn run_git_action(working_dir: &Path, params: Params) -> ToolResult {
    let repo = match Repository::discover(working_dir) {
        Ok(repo) => repo,
        Err(err) => {
            return ToolResult::error_with_code(
                "not_a_git_repository",
                format!(
                    "No git repository found from {}: {err}",
                    working_dir.display()
                ),
            )
        }
    };

    match params.action.as_str() {
        "status" => git_status(&repo),
        "diff" => git_diff(&repo, params.staged, params.path.as_deref()),
        "log" => git_log(&repo, params.limit.unwrap_or(DEFAULT_LOG_LIMIT)),
        "branches" => git_branches(&repo),
        "commit" => git_commit(
            &repo,
            params.message.as_deref(),
            &params.paths,
            params.stage_all,
        ),
        other => ToolResult::invalid_parameters(format!(
            "Unknown git action '{other}'. Expected: status, diff, log, branches, commit"
        )),
    }
}

fn git_status(repo: &Repository) -> ToolResult {
    let head = repo.head().ok();
    let branch = head
        .as_ref()
        .and_then(|h| h.shorthand().map(ToOwned::to_owned));
    let head_sha = head
        .as_ref()
        .and_then(|h| h.peel_to_commit().ok())
        .map(|c| c.id().to_string()[..8].to_string());

    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    let statuses = match repo.statuses(Some(&mut opts)) {
        Ok(s) => s,
        Err(err) => return ToolResult::error(format!("failed to read git status: {err}")),
    };

    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    for entry in statuses.iter() {
        let Some(path) = entry.path() else {
            continue;
        };
        let st = entry.status();
        if st.intersects(
            Status::INDEX_NEW
                | Status::INDEX_MODIFIED
                | Status::INDEX_DELETED
                | Status::INDEX_RENAMED
                | Status::INDEX_TYPECHANGE,
        ) {
            staged.push(path.to_string());
        }
        if st.intersects(
            Status::WT_MODIFIED | Status::WT_DELETED | Status::WT_RENAMED | Status::WT_TYPECHANGE,
        ) {
            unstaged.push(path.to_string());
        }
        if st.contains(Status::WT_NEW) {
            untracked.push(path.to_string());
        }
    }

    let clean = staged.is_empty() && unstaged.is_empty() && untracked.is_empty();
    ToolResult::success_data(json!({
        "branch": branch,
        "head": head_sha,
        "clean": clean,
        "staged": staged,
        "unstaged": unstaged,
        "untracked": untracked,
    }))
}

fn git_diff(repo: &Repository, staged: bool, path: Option<&str>) -> ToolResult {
    let mut opts = DiffOptions::new();
    if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) {
        opts.pathspec(p);
    }

    let diff = if staged {
        let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))
    } else {
        repo.diff_index_to_workdir(None, Some(&mut opts))
    };

    let diff = match diff {
        Ok(d) => d,
        Err(err) => return ToolResult::error(format!("failed to compute git diff: {err}")),
    };

    let stats = diff.stats().ok();
    let mut patch = String::new();
    let mut truncated = false;
    let _ = diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
        if patch.len() >= MAX_DIFF_BYTES {
            truncated = true;
            return false;
        }
        if matches!(line.origin(), '+' | '-' | ' ') {
            patch.push(line.origin());
        }
        if let Ok(content) = std::str::from_utf8(line.content()) {
            patch.push_str(content);
        }
        true
    });

    ToolResult::success_data(json!({
        "staged": staged,
        "files_changed": stats.as_ref().map(|s| s.files_changed()).unwrap_or(0),
        "insertions": stats.as_ref().map(|s| s.insertions()).unwrap_or(0),
        "deletions": stats.as_ref().map(|s| s.deletions()).unwrap_or(0),
        "truncated": truncated,
        "diff": patch,
    }))
}

fn git_log(repo: &Repository, limit: usize) -> ToolResult {
    let limit = limit.clamp(1, MAX_LOG_LIMIT);
    let mut revwalk = match repo.revwalk() {
        Ok(rw) => rw,
        Err(err) => return ToolResult::error(format!("failed to open revwalk: {err}")),
    };
    if revwalk.push_head().is_err() {
        return ToolResult::success_data(json!({ "commits": [], "count": 0 }));
    }

    let mut commits = Vec::new();
    for oid in revwalk.take(limit).flatten() {
        if let Ok(commit) = repo.find_commit(oid) {
            let full = commit.id().to_string();
            commits.push(json!({
                "sha": &full[..8.min(full.len())],
                "author": commit.author().name().unwrap_or("unknown"),
                "timestamp": commit.time().seconds(),
                "summary": commit.summary().unwrap_or(""),
            }));
        }
    }
    ToolResult::success_data(json!({
        "commits": commits,
        "count": commits.len(),
    }))
}

fn git_branches(repo: &Repository) -> ToolResult {
    let iter = match repo.branches(Some(BranchType::Local)) {
        Ok(iter) => iter,
        Err(err) => return ToolResult::error(format!("failed to list branches: {err}")),
    };
    let mut current = None;
    let mut branches = Vec::new();
    for item in iter.flatten() {
        let (branch, _) = item;
        if let Ok(Some(name)) = branch.name() {
            if branch.is_head() {
                current = Some(name.to_string());
            }
            branches.push(name.to_string());
        }
    }
    branches.sort();
    ToolResult::success_data(json!({
        "current": current,
        "branches": branches,
        "count": branches.len(),
    }))
}

fn git_commit(
    repo: &Repository,
    message: Option<&str>,
    paths: &[String],
    stage_all: bool,
) -> ToolResult {
    let Some(message) = message.map(str::trim).filter(|m| !m.is_empty()) else {
        return ToolResult::invalid_parameters("'commit' requires a non-empty message");
    };

    let mut index = match repo.index() {
        Ok(idx) => idx,
        Err(err) => return ToolResult::error(format!("failed to open git index: {err}")),
    };

    if stage_all {
        if let Err(err) = index.update_all(["*"], None) {
            return ToolResult::error(format!("failed to stage modified files: {err}"));
        }
    }
    if !paths.is_empty() {
        if let Err(err) = index.add_all(paths.iter(), IndexAddOption::DEFAULT, None) {
            return ToolResult::error(format!("failed to stage paths: {err}"));
        }
    }
    if stage_all || !paths.is_empty() {
        if let Err(err) = index.write() {
            return ToolResult::error(format!("failed to write git index: {err}"));
        }
    }

    let tree_oid = match index.write_tree() {
        Ok(oid) => oid,
        Err(err) => return ToolResult::error(format!("failed to write git tree: {err}")),
    };
    let tree = match repo.find_tree(tree_oid) {
        Ok(tree) => tree,
        Err(err) => return ToolResult::error(format!("failed to find tree: {err}")),
    };

    let parent_commit = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    if let Some(ref parent) = parent_commit {
        if parent.tree_id() == tree_oid {
            return ToolResult::error_with_code(
                "nothing_to_commit",
                "Nothing staged to commit (index tree matches HEAD)",
            );
        }
    }

    let sig = match repo.signature() {
        Ok(sig) => sig,
        Err(err) => {
            return ToolResult::error_with_code(
                "missing_git_identity",
                format!("Configure git user.name and user.email first: {err}"),
            )
        }
    };

    let parents: Vec<&git2::Commit<'_>> = parent_commit.iter().collect();
    match repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents) {
        Ok(oid) => {
            let full = oid.to_string();
            ToolResult::success_data(json!({
                "sha": &full[..8.min(full.len())],
                "full_sha": full,
                "message": message,
            }))
        }
        Err(err) => ToolResult::error(format!("git commit failed: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::GitTool;
    use crate::tools::registry::{Tool, ToolContext};
    use git2::{Repository, Signature};
    use serde_json::{json, Value};
    use tempfile::TempDir;

    #[tokio::test]
    async fn git_tool_status_diff_commit_and_log_work() {
        let temp = TempDir::new().expect("temp");
        let repo = Repository::init(temp.path()).expect("init");
        {
            let mut cfg = repo.config().expect("cfg");
            cfg.set_str("user.name", "Mitsuro Test").unwrap();
            cfg.set_str("user.email", "test@mitsuro.dev").unwrap();
        }
        std::fs::write(temp.path().join("hello.txt"), "hello\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("hello.txt")).unwrap();
            idx.write().unwrap();
            let tree_id = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = Signature::now("Mitsuro Test", "test@mitsuro.dev").unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "Initial commit", &tree, &[])
                .unwrap();
        }

        std::fs::write(temp.path().join("hello.txt"), "hello world\n").unwrap();
        let ctx = ToolContext {
            working_dir: temp.path().to_path_buf(),
            ..Default::default()
        };

        let status = GitTool.execute(json!({"action": "status"}), &ctx).await;
        assert!(!status.is_error, "{}", status.output);
        let status_json: Value = serde_json::from_str(&status.output).unwrap();
        assert_eq!(status_json["data"]["clean"], false);
        assert_eq!(status_json["data"]["unstaged"][0], "hello.txt");

        let diff = GitTool.execute(json!({"action": "diff"}), &ctx).await;
        assert!(!diff.is_error);
        let diff_json: Value = serde_json::from_str(&diff.output).unwrap();
        assert!(diff_json["data"]["diff"]
            .as_str()
            .unwrap()
            .contains("+hello world"));

        let commit = GitTool
            .execute(
                json!({
                    "action": "commit",
                    "message": "Update greeting",
                    "paths": ["hello.txt"]
                }),
                &ctx,
            )
            .await;
        assert!(!commit.is_error, "{}", commit.output);

        let log = GitTool
            .execute(json!({"action": "log", "limit": 5}), &ctx)
            .await;
        assert!(!log.is_error);
        let log_json: Value = serde_json::from_str(&log.output).unwrap();
        assert_eq!(log_json["data"]["count"], 2);
        assert_eq!(log_json["data"]["commits"][0]["summary"], "Update greeting");
    }
}
