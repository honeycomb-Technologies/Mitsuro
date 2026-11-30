//! Clean git worktree isolation for `spawn_agent(mode="write", worktree=true)`.
//!
//! Creates a detached git worktree under the user's cache/temp directory,
//! inspects diffs after execution, auto-removes clean worktrees, and retains
//! dirty worktrees so the parent or user can inspect/apply changes cleanly.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

const MAX_DIFF_BYTES: usize = 16 * 1024;

/// Summary of git changes produced inside an isolated child worktree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeDiffSummary {
    /// Path to the worktree if retained (contains uncommitted changes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<PathBuf>,
    /// True if changes were made and the worktree was kept for review/merge.
    pub retained: bool,
    pub changed_files: Vec<String>,
    pub diff_stat: String,
    pub diff: String,
}

/// Active detached git worktree owned by one `spawn_agent` child run.
#[derive(Debug)]
pub struct WorktreeHandle {
    repo_root: PathBuf,
    worktree_path: PathBuf,
    working_dir: PathBuf,
    base_sha: String,
}

impl WorktreeHandle {
    /// Create a detached worktree at `HEAD` for the repository containing `working_dir`.
    pub async fn create(working_dir: PathBuf, child_session_id: String) -> Result<Self> {
        tokio::task::spawn_blocking(move || Self::create_blocking(&working_dir, &child_session_id))
            .await
            .context("git worktree creation task panicked")?
    }

    fn create_blocking(working_dir: &Path, child_session_id: &str) -> Result<Self> {
        let canonical_working_dir = working_dir
            .canonicalize()
            .with_context(|| format!("canonicalize working_dir {}", working_dir.display()))?;
        let repo_root_raw = run_git(&canonical_working_dir, &["rev-parse", "--show-toplevel"])
            .context("worktree=true requires a git repository")?;
        let repo_root = PathBuf::from(repo_root_raw.trim())
            .canonicalize()
            .context("canonicalize git repository root")?;

        let base_sha = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"])
            .context("worktree=true requires a repository with at least one commit (HEAD)")?
            .trim()
            .to_string();

        let relative_subdir = canonical_working_dir
            .strip_prefix(&repo_root)
            .ok()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf);

        let worktree_root = worktree_base_dir();
        std::fs::create_dir_all(&worktree_root)
            .with_context(|| format!("create worktree directory {}", worktree_root.display()))?;

        let safe_id: String = child_session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(48)
            .collect();
        let dir_name = if safe_id.is_empty() {
            format!("wt-{}", uuid::Uuid::new_v4())
        } else {
            format!("wt-{safe_id}")
        };
        let worktree_path = worktree_root.join(dir_name);
        if worktree_path.exists() {
            let _ = remove_worktree_blocking(&repo_root, &worktree_path);
        }

        let worktree_str = worktree_path.to_string_lossy().into_owned();
        run_git(
            &repo_root,
            &["worktree", "add", "--detach", &worktree_str, &base_sha],
        )
        .with_context(|| format!("git worktree add {}", worktree_path.display()))?;

        let child_working_dir = match relative_subdir {
            Some(rel) if worktree_path.join(&rel).is_dir() => worktree_path.join(rel),
            _ => worktree_path.clone(),
        };

        Ok(Self {
            repo_root,
            worktree_path,
            working_dir: child_working_dir,
            base_sha,
        })
    }

    pub fn worktree_path(&self) -> &Path {
        &self.worktree_path
    }

    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    /// Inspect changes made in the worktree (both uncommitted files AND commits made
    /// past `base_sha`). Clean worktrees are removed automatically; dirty or committed
    /// worktrees are retained so the parent can inspect or merge the edits without data loss.
    pub async fn inspect_and_finalize(self) -> Result<WorktreeDiffSummary> {
        tokio::task::spawn_blocking(move || self.inspect_and_finalize_blocking())
            .await
            .context("git worktree finalize task panicked")?
    }

    fn inspect_and_finalize_blocking(self) -> Result<WorktreeDiffSummary> {
        // An unreadable worktree is not a clean worktree. Preserve it when
        // git cannot establish that cleanup would be safe.
        let status = run_git(&self.worktree_path, &["status", "--porcelain"])?;
        let mut changed_files: Vec<String> = status
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                if trimmed.len() >= 3 {
                    Some(trimmed[2..].trim().to_string())
                } else {
                    None
                }
            })
            .collect();

        // Also check whether the child agent committed work onto the detached HEAD!
        // Only checking `git status --porcelain` would falsely treat committed work
        // as clean and discard the child's commits.
        let commit_range = format!("{}..HEAD", self.base_sha);
        let committed_count: usize =
            run_git(&self.worktree_path, &["rev-list", "--count", &commit_range])
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
        if committed_count > 0 {
            if let Ok(committed_names) = run_git(
                &self.worktree_path,
                &["diff", "--name-only", &self.base_sha, "HEAD"],
            ) {
                for line in committed_names.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    if !changed_files.iter().any(|existing| existing == line) {
                        changed_files.push(line.to_string());
                    }
                }
            }
        }

        if changed_files.is_empty() && committed_count == 0 {
            if let Err(error) = remove_worktree_blocking(&self.repo_root, &self.worktree_path) {
                tracing::warn!(
                    worktree = %self.worktree_path.display(),
                    %error,
                    "Failed to clean up empty child worktree"
                );
            }
            return Ok(WorktreeDiffSummary {
                worktree_path: None,
                retained: false,
                changed_files: Vec::new(),
                diff_stat: String::new(),
                diff: String::new(),
            });
        }

        let diff_stat = run_git(&self.worktree_path, &["diff", "--stat", &self.base_sha])
            .unwrap_or_default()
            .trim()
            .to_string();
        let raw_diff = run_git(&self.worktree_path, &["diff", &self.base_sha]).unwrap_or_default();
        let diff = truncate_utf8_bytes(&raw_diff, MAX_DIFF_BYTES);

        Ok(WorktreeDiffSummary {
            worktree_path: Some(self.worktree_path),
            retained: true,
            changed_files,
            diff_stat,
            diff,
        })
    }

    /// Force-remove the worktree (used when a child fails before producing work).
    pub async fn remove(self) {
        let repo_root = self.repo_root;
        let worktree_path = self.worktree_path;
        let _ = tokio::task::spawn_blocking(move || {
            let _ = remove_worktree_blocking(&repo_root, &worktree_path);
        })
        .await;
    }
}

fn worktree_base_dir() -> PathBuf {
    crate::paths::config_dir()
        .join("worktrees")
        .join("subagents")
}

fn remove_worktree_blocking(repo_root: &Path, worktree_path: &Path) -> Result<()> {
    let path_str = worktree_path.to_string_lossy().into_owned();
    let result = run_git(repo_root, &["worktree", "remove", "--force", &path_str]);
    if worktree_path.exists() {
        let _ = std::fs::remove_dir_all(worktree_path);
        let _ = run_git(repo_root, &["worktree", "prune"]);
    }
    result.map(|_| ())
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .with_context(|| format!("spawn git {}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "git {} failed ({}): {}",
            args.join(" "),
            output.status,
            stderr
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... [diff truncated at {} bytes]", &value[..end], end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_git_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        run_git(dir.path(), &["init"]).expect("git init");
        run_git(dir.path(), &["config", "user.email", "test@mitsuro.local"]).expect("git email");
        run_git(dir.path(), &["config", "user.name", "Mitsuro Test"]).expect("git name");
        std::fs::write(dir.path().join("hello.txt"), "hello\n").expect("write file");
        run_git(dir.path(), &["add", "."]).expect("git add");
        run_git(dir.path(), &["commit", "-m", "initial"]).expect("git commit");
        dir
    }

    #[tokio::test]
    async fn clean_worktree_is_removed_on_finalize() {
        let repo = init_temp_git_repo();
        let handle = WorktreeHandle::create(repo.path().to_path_buf(), "clean-test".into())
            .await
            .expect("create worktree");
        let wt_path = handle.worktree_path().to_path_buf();
        assert!(wt_path.is_dir());

        let summary = handle.inspect_and_finalize().await.expect("finalize");
        assert!(!summary.retained);
        assert!(summary.worktree_path.is_none());
        assert!(summary.changed_files.is_empty());
        assert!(!wt_path.exists());
    }

    #[tokio::test]
    async fn dirty_worktree_is_retained_with_diff_summary() {
        let repo = init_temp_git_repo();
        let handle = WorktreeHandle::create(repo.path().to_path_buf(), "dirty-test".into())
            .await
            .expect("create worktree");
        let wt_path = handle.worktree_path().to_path_buf();
        std::fs::write(wt_path.join("hello.txt"), "hello\nworld\n").expect("modify file");

        let summary = handle.inspect_and_finalize().await.expect("finalize");
        assert!(summary.retained);
        assert_eq!(summary.worktree_path.as_deref(), Some(wt_path.as_path()));
        assert_eq!(summary.changed_files, vec!["hello.txt".to_string()]);
        assert!(summary.diff.contains("+world"));

        // Clean up retained test worktree
        let _ = remove_worktree_blocking(repo.path(), &wt_path);
    }

    #[tokio::test]
    async fn committed_worktree_is_retained_and_never_discarded() {
        let repo = init_temp_git_repo();
        let handle = WorktreeHandle::create(repo.path().to_path_buf(), "committed-test".into())
            .await
            .expect("create worktree");
        let wt_path = handle.worktree_path().to_path_buf();
        std::fs::write(wt_path.join("hello.txt"), "hello\ncommitted\n").expect("modify file");
        run_git(&wt_path, &["add", "."]).expect("git add");
        run_git(&wt_path, &["commit", "-m", "subagent commit"]).expect("git commit");

        let summary = handle.inspect_and_finalize().await.expect("finalize");
        assert!(
            summary.retained,
            "committed subagent worktree must never be deleted as clean"
        );
        assert!(wt_path.exists());
        assert_eq!(summary.changed_files, vec!["hello.txt".to_string()]);
        assert!(summary.diff.contains("+committed"));

        let _ = remove_worktree_blocking(repo.path(), &wt_path);
    }
}
