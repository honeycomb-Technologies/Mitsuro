//! First-class Git write workflows: repository initialization, session worktrees,
//! remote fetch, and Amp-style one-click Ship (direct to `main` or PR mode).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context, Result};

use super::command::{
    command_error_detail, detect_worktree_topology, has_head, has_remote, ref_exists,
    resolve_default_branch, resolve_repo_root, run_git, short_sha, should_suppress_display,
};
use super::model::{
    GitInitOutcome, GitShipMode, GitShipOutcome, GitShipRequest, GitWorktreeCreateOutcome,
    GitWorktreeRemoveOutcome,
};
use super::pr::resolve_pr_number;
use super::status::worktrees;

const STARTER_GITIGNORE: &str = "\
# OS & editor files
.DS_Store
Thumbs.db

# Environment secrets
.env
.env.local
.env.*.local

# Common build outputs & dependencies
node_modules/
target/
dist/
build/
.mitsuro/worktrees/
";

const MAX_SHIP_CONTEXT_CHARS: usize = 3_600;

/// Initialize a new Git repository with trunk branch `main` (idempotent if already in a repo).
pub fn init_repo(
    path: &Path,
    default_branch: Option<&str>,
    seed_gitignore: bool,
) -> Result<GitInitOutcome> {
    if !path.is_dir() {
        bail!("Directory does not exist: {}", path.display());
    }
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if should_suppress_display(&canonical) {
        bail!("Refusing to initialize a git repository directly in your home directory");
    }

    if let Some(existing_root) = resolve_repo_root(&canonical)? {
        let existing_canon = existing_root
            .canonicalize()
            .unwrap_or_else(|_| existing_root.clone());
        if existing_canon == canonical {
            let branch = current_branch_name(&existing_root).unwrap_or_else(|| {
                resolve_default_branch(&existing_root).unwrap_or_else(|| "main".to_string())
            });
            return Ok(GitInitOutcome {
                repo_root: existing_root,
                branch,
                already_initialized: true,
                created_gitignore: false,
            });
        }
    }

    let branch = sanitize_branch_or_default(default_branch, "main");
    let _ = run_git(&["init", "-b", &branch], &canonical)?;

    let mut created_gitignore = false;
    if seed_gitignore {
        let gitignore_path = canonical.join(".gitignore");
        if !gitignore_path.exists() {
            std::fs::write(&gitignore_path, STARTER_GITIGNORE)
                .with_context(|| format!("Failed to write {}", gitignore_path.display()))?;
            created_gitignore = true;
        }
    }

    Ok(GitInitOutcome {
        repo_root: canonical,
        branch,
        already_initialized: false,
        created_gitignore,
    })
}

/// Best-effort auto-init for newly created project directories (non-fatal helper).
pub fn ensure_project_git_repo(path: &Path, default_branch: Option<&str>) -> Option<GitInitOutcome> {
    if !path.is_dir() {
        return None;
    }
    match init_repo(path, default_branch, true) {
        Ok(outcome) => Some(outcome),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "Auto git init skipped");
            None
        }
    }
}

/// Fetch and prune remotes for the repository at `path` (no-op if no remotes exist).
pub fn fetch(path: &Path) -> Result<bool> {
    let repo_root = require_repo_root(path)?;
    if !has_remote(&repo_root, "origin") {
        return Ok(false);
    }
    let _ = run_git(&["fetch", "--prune", "origin"], &repo_root)?;
    Ok(true)
}

/// Create a named session worktree (`wt/<slug>`) outside the repo root under
/// `~/.mitsuro/worktrees/<repo>-<hash>/<slug>`, copying `.env`/`.env.local` if present.
pub fn create_worktree(
    path: &Path,
    raw_slug: &str,
    base_ref: Option<&str>,
) -> Result<GitWorktreeCreateOutcome> {
    let repo_root = require_repo_root(path)?;
    if !has_head(&repo_root) {
        bail!("Create an initial commit (or ship once) before creating a parallel worktree");
    }

    let slug = sanitize_worktree_slug(raw_slug);
    if slug.is_empty() {
        bail!("Worktree name must contain letters or numbers");
    }
    let branch = format!("wt/{slug}");

    let (_, main_root_opt) = detect_worktree_topology(&repo_root);
    let main_root = main_root_opt.unwrap_or_else(|| repo_root.clone());

    let resolved_base = base_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            for cand in ["origin/main", "origin/master", "main", "master", "HEAD"] {
                if ref_exists(&main_root, cand) {
                    return Some(cand.to_string());
                }
            }
            None
        })
        .unwrap_or_else(|| "HEAD".to_string());

    let base_dir = session_worktrees_root(&main_root);
    std::fs::create_dir_all(&base_dir)
        .with_context(|| format!("Failed to create worktree parent {}", base_dir.display()))?;
    let worktree_path = base_dir.join(&slug);
    if worktree_path.exists() {
        bail!(
            "A worktree named '{}' already exists at {}",
            slug,
            worktree_path.display()
        );
    }

    let wt_str = worktree_path.to_string_lossy().into_owned();
    if ref_exists(&main_root, &format!("refs/heads/{branch}")) {
        let _ = run_git(&["worktree", "add", &wt_str, &branch], &main_root)?;
    } else {
        let _ = run_git(
            &["worktree", "add", "-b", &branch, &wt_str, &resolved_base],
            &main_root,
        )?;
    }

    // Copy untracked local env files so dev servers & tests work immediately in the worktree.
    for env_name in [".env", ".env.local"] {
        let src = main_root.join(env_name);
        let dst = worktree_path.join(env_name);
        if src.is_file() && !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }

    Ok(GitWorktreeCreateOutcome {
        repo_root: main_root,
        worktree_path,
        branch,
        base_ref: resolved_base,
    })
}

/// Safely remove a linked worktree (refuses to remove the main checkout or a worktree
/// with uncommitted changes / unshipped commits unless `force` is true).
pub fn remove_worktree(
    path: &Path,
    worktree_path: &Path,
    delete_branch: bool,
    force: bool,
) -> Result<GitWorktreeRemoveOutcome> {
    let repo_root = require_repo_root(path)?;
    let all = worktrees(&repo_root)?.unwrap_or_default();
    let main_repo_root = all
        .iter()
        .find(|w| w.is_main)
        .map(|w| w.path.clone())
        .unwrap_or_else(|| repo_root.clone());

    let target_canon = worktree_path
        .canonicalize()
        .unwrap_or_else(|_| worktree_path.to_path_buf());
    let target_wt = all
        .iter()
        .find(|w| w.path.canonicalize().unwrap_or_else(|_| w.path.clone()) == target_canon)
        .ok_or_else(|| {
            anyhow!(
                "Path {} is not a registered worktree of this repository",
                worktree_path.display()
            )
        })?;

    if target_wt.is_main {
        bail!("Cannot remove the primary repository checkout");
    }

    if !force && target_wt.path.is_dir() {
        let porcelain = run_git(&["status", "--porcelain"], &target_wt.path)?;
        if !String::from_utf8_lossy(&porcelain.stdout).trim().is_empty() {
            bail!("Worktree has uncommitted changes. Ship or commit them first, or force-remove.");
        }
        if let Some(ref wt_branch) = target_wt.branch {
            let trunk = resolve_default_branch(&main_repo_root)
                .unwrap_or_else(|| "main".to_string());
            let compare_ref = if ref_exists(&main_repo_root, &format!("origin/{trunk}")) {
                format!("origin/{trunk}")
            } else if ref_exists(&main_repo_root, &trunk) {
                trunk
            } else {
                String::new()
            };
            if !compare_ref.is_empty() {
                if let Ok(unmerged) = run_git(
                    &[
                        "rev-list",
                        "--count",
                        &format!("{compare_ref}..{wt_branch}"),
                    ],
                    &main_repo_root,
                ) {
                    let count: usize = String::from_utf8_lossy(&unmerged.stdout)
                        .trim()
                        .parse()
                        .unwrap_or(0);
                    if count > 0 {
                        bail!(
                            "Worktree branch '{}' has {} unshipped commit(s). Ship to main first or force-remove.",
                            wt_branch,
                            count
                        );
                    }
                }
            }
        }
    }

    let path_str = target_wt.path.to_string_lossy().into_owned();
    if force {
        let _ = run_git(&["worktree", "remove", "--force", &path_str], &main_repo_root)?;
    } else {
        let _ = run_git(&["worktree", "remove", &path_str], &main_repo_root)?;
    }
    let _ = run_git(&["worktree", "prune"], &main_repo_root);

    let mut deleted_branch = None;
    if delete_branch {
        if let Some(ref br) = target_wt.branch {
            let trunk = resolve_default_branch(&main_repo_root);
            if trunk.as_deref() != Some(br.as_str()) && br != "main" && br != "master" {
                let flag = if force { "-D" } else { "-d" };
                if run_git(&["branch", flag, br], &main_repo_root).is_ok() {
                    deleted_branch = Some(br.clone());
                }
            }
        }
    }

    Ok(GitWorktreeRemoveOutcome {
        main_repo_root,
        removed_path: target_wt.path.clone(),
        deleted_branch,
    })
}

/// Collect a compact, bounded diff summary for drafting a commit message via a fast model.
pub fn collect_ship_context(path: &Path) -> Result<String> {
    let repo_root = require_repo_root(path)?;
    let mut parts = Vec::new();

    if let Some(branch) = current_branch_name(&repo_root) {
        parts.push(format!("Branch: {branch}"));
    }

    let status_out = run_git(&["status", "--short", "--untracked-files=all"], &repo_root)?;
    let status_text = String::from_utf8_lossy(&status_out.stdout).trim().to_string();
    if !status_text.is_empty() {
        parts.push(format!("Changed files:\n{status_text}"));
    }

    if has_head(&repo_root) {
        if let Ok(stat) = run_git(&["diff", "--stat", "HEAD"], &repo_root) {
            let text = String::from_utf8_lossy(&stat.stdout).trim().to_string();
            if !text.is_empty() {
                parts.push(format!("Diff stat:\n{text}"));
            }
        }
        if let Ok(diff) = run_git(&["diff", "--unified=1", "HEAD"], &repo_root) {
            let text = String::from_utf8_lossy(&diff.stdout).trim().to_string();
            if !text.is_empty() {
                let snippet: String = text.chars().take(1800).collect();
                parts.push(format!("Diff excerpt:\n{snippet}"));
            }
        }
        // Include unpushed commit subjects if working tree is clean.
        if status_text.is_empty() {
            let trunk = resolve_default_branch(&repo_root).unwrap_or_else(|| "main".to_string());
            let base = if ref_exists(&repo_root, &format!("origin/{trunk}")) {
                format!("origin/{trunk}")
            } else {
                trunk
            };
            if let Ok(log) = run_git(&["log", "--oneline", "-n", "10", &format!("{base}..HEAD")], &repo_root) {
                let text = String::from_utf8_lossy(&log.stdout).trim().to_string();
                if !text.is_empty() {
                    parts.push(format!("Unpushed commits:\n{text}"));
                }
            }
        }
    }

    let joined = parts.join("\n\n");
    Ok(joined.chars().take(MAX_SHIP_CONTEXT_CHARS).collect())
}

/// Ship changes: commit any dirty files, integrate onto `main` (default) or push a PR branch,
/// and optionally clean up a linked worktree in one atomic workflow.
pub fn ship(path: &Path, req: &GitShipRequest) -> Result<GitShipOutcome> {
    let repo_root = require_repo_root(path)?;
    let current_branch = current_branch_name(&repo_root)
        .ok_or_else(|| anyhow!("Detached HEAD — check out a branch or worktree before shipping"))?;
    let trunk_branch =
        resolve_default_branch(&repo_root).unwrap_or_else(|| current_branch.clone());
    let (is_linked_worktree, main_root_opt) = detect_worktree_topology(&repo_root);
    let main_repo_root = main_root_opt.unwrap_or_else(|| repo_root.clone());
    let origin_exists = has_remote(&repo_root, "origin");

    // 1. Stage and commit if there are uncommitted changes.
    let status_out = run_git(&["status", "--porcelain"], &repo_root)?;
    let has_dirty = !String::from_utf8_lossy(&status_out.stdout).trim().is_empty();
    let mut commit_message_used = None;
    if has_dirty {
        let msg = req
            .message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("Commit message is required when shipping uncommitted changes"))?
            .to_string();
        stage_files(&repo_root, req.files.as_deref())?;
        // Verify something is actually staged after optional file filtering.
        let staged_check = run_git(&["diff", "--cached", "--name-only"], &repo_root)?;
        if String::from_utf8_lossy(&staged_check.stdout).trim().is_empty() {
            bail!("No matching changes to commit");
        }
        let _ = run_git(&["commit", "-m", &msg], &repo_root)?;
        commit_message_used = Some(msg);
    }

    if !has_head(&repo_root) {
        bail!("Nothing to ship yet — no commits or changes found");
    }
    let commit_sha = current_short_sha(&repo_root);

    // 2. PullRequest mode: push feature/worktree branch and open/reuse PR via `gh`.
    if req.mode == GitShipMode::PullRequest {
        if !origin_exists {
            bail!("Pull Request mode requires an 'origin' remote");
        }
        if current_branch == trunk_branch || current_branch == "main" || current_branch == "master"
        {
            bail!(
                "You are on '{}'. Use Ship to main, or create a worktree first to open a PR.",
                current_branch
            );
        }
        let _ = run_git(&["push", "-u", "origin", &current_branch], &repo_root)?;
        let (pr_url, pr_number) = ensure_github_pr(
            &repo_root,
            &current_branch,
            commit_message_used.as_deref(),
        )?;
        let summary = match pr_number {
            Some(num) => format!("Pushed {} and opened PR #{}", current_branch, num),
            None => format!("Pushed {} and opened pull request", current_branch),
        };
        return Ok(GitShipOutcome {
            commit_sha,
            commit_message: commit_message_used,
            branch: current_branch.clone(),
            mode: GitShipMode::PullRequest,
            pushed: true,
            remote_ref: Some(format!("origin/{current_branch}")),
            integrated_into_main: false,
            removed_worktree: None,
            new_working_dir: None,
            pr_url,
            pr_number,
            summary,
        });
    }

    // 3. DirectMain mode:
    // Case A: Already on trunk (`main` / `master`)
    if current_branch == trunk_branch {
        if !origin_exists {
            return Ok(GitShipOutcome {
                commit_sha,
                commit_message: commit_message_used,
                branch: current_branch.clone(),
                mode: GitShipMode::DirectMain,
                pushed: false,
                remote_ref: None,
                integrated_into_main: true,
                removed_worktree: None,
                new_working_dir: None,
                pr_url: None,
                pr_number: None,
                summary: format!("Committed locally on {current_branch} (no remote configured)"),
            });
        }

        let _ = run_git(&["fetch", "--prune", "origin"], &repo_root)?;
        let remote_ref = format!("origin/{trunk_branch}");
        if ref_exists(&repo_root, &remote_ref) && commits_between(&repo_root, "HEAD", &remote_ref) > 0 {
            if let Err(err) = run_git(&["pull", "--rebase", "--autostash", "origin", &trunk_branch], &repo_root) {
                let _ = run_git(&["rebase", "--abort"], &repo_root);
                bail!("Could not rebase onto {remote_ref} cleanly: {err}");
            }
        }
        let _ = run_git(&["push", "-u", "origin", &trunk_branch], &repo_root)?;
        let final_sha = current_short_sha(&repo_root).or(commit_sha);
        return Ok(GitShipOutcome {
            commit_sha: final_sha,
            commit_message: commit_message_used,
            branch: trunk_branch.clone(),
            mode: GitShipMode::DirectMain,
            pushed: true,
            remote_ref: Some(remote_ref),
            integrated_into_main: true,
            removed_worktree: None,
            new_working_dir: None,
            pr_url: None,
            pr_number: None,
            summary: format!("Shipped to {trunk_branch}"),
        });
    }

    // Case B: Shipping from a feature branch or linked worktree directly into `trunk_branch` (`main`).
    // Protect the primary checkout from ever being clobbered.
    if is_linked_worktree {
        let main_status = run_git(&["status", "--porcelain"], &main_repo_root)?;
        if !String::from_utf8_lossy(&main_status.stdout).trim().is_empty() {
            bail!(
                "Primary checkout at {} has uncommitted changes. Commit or stash them before shipping this worktree to {}.",
                main_repo_root.display(),
                trunk_branch
            );
        }
    }

    if origin_exists {
        let _ = run_git(&["fetch", "--prune", "origin"], &main_repo_root)?;
    }

    // Ensure local trunk_branch exists and is up to date with origin/trunk_branch.
    let remote_trunk = format!("origin/{trunk_branch}");
    if is_linked_worktree {
        let main_current = current_branch_name(&main_repo_root);
        if main_current.as_deref() != Some(trunk_branch.as_str()) {
            let _ = run_git(&["checkout", &trunk_branch], &main_repo_root)?;
        }
        if origin_exists && ref_exists(&main_repo_root, &remote_trunk) {
            let _ = run_git(&["merge", "--ff-only", &remote_trunk], &main_repo_root)?;
        }
    } else if origin_exists && ref_exists(&repo_root, &remote_trunk) {
        // Fast-forward local trunk ref to origin/trunk before rebasing.
        let _ = run_git(
            &["branch", "-f", &trunk_branch, &remote_trunk],
            &repo_root,
        );
    }

    // Rebase feature/worktree branch linearly onto trunk_branch.
    if let Err(err) = run_git(&["rebase", &trunk_branch], &repo_root) {
        let _ = run_git(&["rebase", "--abort"], &repo_root);
        bail!("Rebase onto '{trunk_branch}' hit conflicts: {err}");
    }

    // Fast-forward trunk_branch to our rebased tip.
    if is_linked_worktree {
        let _ = run_git(&["merge", "--ff-only", &current_branch], &main_repo_root)?;
    } else {
        let _ = run_git(&["checkout", &trunk_branch], &repo_root)?;
        let _ = run_git(&["merge", "--ff-only", &current_branch], &repo_root)?;
    }

    // Push trunk_branch if origin exists.
    let pushed = if origin_exists {
        let _ = run_git(&["push", "-u", "origin", &trunk_branch], &main_repo_root)?;
        true
    } else {
        false
    };

    let final_sha = current_short_sha(&main_repo_root).or(commit_sha);

    // Optional atomic worktree & branch cleanup!
    let mut removed_worktree = None;
    let mut new_working_dir = None;
    if is_linked_worktree && req.cleanup_worktree {
        let wt_str = repo_root.to_string_lossy().into_owned();
        if run_git(&["worktree", "remove", &wt_str], &main_repo_root).is_ok() {
            let _ = run_git(&["worktree", "prune"], &main_repo_root);
            let _ = run_git(&["branch", "-d", &current_branch], &main_repo_root);
            removed_worktree = Some(repo_root.clone());
            new_working_dir = Some(main_repo_root.clone());
        }
    } else if !is_linked_worktree {
        // Clean up merged short-lived branch when we switched back to main.
        if current_branch.starts_with("wt/") {
            let _ = run_git(&["branch", "-d", &current_branch], &repo_root);
        }
    }

    let summary = if pushed {
        if removed_worktree.is_some() {
            format!("Shipped {current_branch} to {trunk_branch} and cleaned up worktree")
        } else {
            format!("Shipped {current_branch} to {trunk_branch}")
        }
    } else {
        format!("Merged {current_branch} into local {trunk_branch} (no remote configured)")
    };

    Ok(GitShipOutcome {
        commit_sha: final_sha,
        commit_message: commit_message_used,
        branch: trunk_branch.clone(),
        mode: GitShipMode::DirectMain,
        pushed,
        remote_ref: pushed.then(|| remote_trunk),
        integrated_into_main: true,
        removed_worktree,
        new_working_dir,
        pr_url: None,
        pr_number: None,
        summary,
    })
}

fn require_repo_root(path: &Path) -> Result<PathBuf> {
    let root = resolve_repo_root(path)?
        .ok_or_else(|| anyhow!("Path is not inside a git repository: {}", path.display()))?;
    if should_suppress_display(&root) {
        bail!("Git operations are disabled directly in your home directory");
    }
    Ok(root)
}

fn current_branch_name(repo_root: &Path) -> Option<String> {
    let out = run_git(&["symbolic-ref", "--short", "HEAD"], repo_root).ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn current_short_sha(repo_root: &Path) -> Option<String> {
    let out = run_git(&["rev-parse", "HEAD"], repo_root).ok()?;
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!sha.is_empty()).then(|| short_sha(&sha))
}

fn commits_between(repo_root: &Path, from: &str, to: &str) -> usize {
    run_git(&["rev-list", "--count", &format!("{from}..{to}")], repo_root)
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0)
}

fn stage_files(repo_root: &Path, files: Option<&[String]>) -> Result<()> {
    match files {
        Some(list) if !list.is_empty() => {
            let mut args = vec!["add", "--"];
            for file in list {
                let p = Path::new(file);
                if file.trim().is_empty()
                    || p.is_absolute()
                    || p.components()
                        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
                {
                    bail!("Invalid repository-relative file path: {file}");
                }
                args.push(file.as_str());
            }
            let _ = run_git(&args, repo_root)?;
        }
        _ => {
            let _ = run_git(&["add", "-A"], repo_root)?;
        }
    }
    Ok(())
}

fn ensure_github_pr(
    repo_root: &Path,
    branch: &str,
    commit_message: Option<&str>,
) -> Result<(Option<String>, Option<u64>)> {
    // Check if a PR already exists for this branch.
    if let Ok(view) = Command::new("gh")
        .args(["pr", "view", branch, "--json", "url,number"])
        .current_dir(repo_root)
        .output()
    {
        if view.status.success() {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&view.stdout) {
                let url = val.get("url").and_then(|v| v.as_str()).map(ToOwned::to_owned);
                let num = val.get("number").and_then(|v| v.as_u64());
                if url.is_some() || num.is_some() {
                    return Ok((url, num));
                }
            }
        }
    }

    let mut cmd = Command::new("gh");
    cmd.arg("pr").arg("create").arg("--head").arg(branch);
    if let Some(msg) = commit_message.and_then(|m| m.lines().next()).map(str::trim).filter(|s| !s.is_empty()) {
        cmd.arg("--title").arg(msg).arg("--body").arg("");
    } else {
        cmd.arg("--fill");
    }
    let output = cmd
        .current_dir(repo_root)
        .output()
        .context("Failed to execute `gh pr create` — ensure GitHub CLI (`gh`) is installed and signed in")?;
    if !output.status.success() {
        let detail = command_error_detail(&output.stdout, &output.stderr);
        bail!("gh pr create failed: {detail}");
    }
    let url = String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find(|line| line.trim().starts_with("http"))
        .map(|s| s.trim().to_string());
    let number = url
        .as_deref()
        .and_then(|u| u.rsplit('/').next())
        .and_then(|seg| seg.parse::<u64>().ok())
        .or_else(|| resolve_pr_number(repo_root, Some(branch)));
    Ok((url, number))
}

fn sanitize_branch_or_default(raw: Option<&str>, fallback: &str) -> String {
    let cleaned = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| {
            !s.contains("..")
                && !s.starts_with('-')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.'))
        });
    cleaned.unwrap_or(fallback).to_string()
}

fn sanitize_worktree_slug(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    slug.trim_matches('-').to_string()
}

fn session_worktrees_root(main_repo_root: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    main_repo_root.to_string_lossy().hash(&mut hasher);
    let hash = format!("{:08x}", (hasher.finish() & 0xffff_ffff) as u32);
    let repo_name = main_repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_worktree_slug)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "repo".to_string());
    crate::paths::config_dir()
        .join("worktrees")
        .join(format!("{repo_name}-{hash}"))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::git::{changes_with_scope, status, GitDiffScope};

    fn configure_test_identity(dir: &Path) {
        let _ = run_git(&["config", "user.email", "test@mitsuro.local"], dir);
        let _ = run_git(&["config", "user.name", "Mitsuro Test"], dir);
    }

    fn new_isolated_tempdir() -> TempDir {
        TempDir::new_in("/tmp").unwrap_or_else(|_| TempDir::new().expect("tempdir"))
    }

    #[test]
    fn init_repo_creates_main_branch_and_unborn_changes_do_not_error() {
        let tmp = new_isolated_tempdir();
        let outcome = init_repo(tmp.path(), None, true).expect("init_repo");
        assert_eq!(outcome.branch, "main");
        assert!(!outcome.already_initialized);
        assert!(outcome.created_gitignore);
        assert!(tmp.path().join(".gitignore").is_file());

        std::fs::write(tmp.path().join("hello.txt"), "hi\n").expect("write");
        let st = status(tmp.path()).expect("status").expect("in repo");
        assert!(st.is_unborn_head);
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.dirty_files, 2); // .gitignore + hello.txt

        // Unborn HEAD must NOT crash `/api/git/changes`.
        let ch = changes_with_scope(tmp.path(), GitDiffScope::WorkingTree)
            .expect("unborn changes")
            .expect("in repo");
        assert!(ch.files.iter().any(|f| f.path == "hello.txt"));

        // Second init_repo call is idempotent.
        let second = init_repo(tmp.path(), None, true).expect("idempotent init");
        assert!(second.already_initialized);
    }

    #[test]
    fn direct_ship_to_main_pushes_to_bare_origin_and_clears_working_tree() {
        let remote = new_isolated_tempdir();
        let _ = run_git(&["init", "--bare", "-b", "main"], remote.path()).expect("bare init");

        let work = new_isolated_tempdir();
        init_repo(work.path(), Some("main"), true).expect("init");
        configure_test_identity(work.path());
        let _ = run_git(
            &["remote", "add", "origin", &remote.path().to_string_lossy()],
            work.path(),
        )
        .expect("add remote");

        std::fs::write(work.path().join("app.txt"), "v1\n").expect("write");
        let shipped = ship(
            work.path(),
            &GitShipRequest {
                message: Some("feat: initial ship".into()),
                mode: GitShipMode::DirectMain,
                cleanup_worktree: true,
                files: None,
            },
        )
        .expect("ship");
        assert!(shipped.pushed);
        assert!(shipped.integrated_into_main);
        assert_eq!(shipped.branch, "main");
        assert_eq!(shipped.remote_ref.as_deref(), Some("origin/main"));

        // Immediately after ship: WorkingTree AND Branch changes are both 0!
        let wt_changes = changes_with_scope(work.path(), GitDiffScope::WorkingTree)
            .expect("wt changes")
            .expect("repo");
        assert!(wt_changes.files.is_empty());
        let br_changes = changes_with_scope(work.path(), GitDiffScope::Branch)
            .expect("br changes")
            .expect("repo");
        assert!(br_changes.files.is_empty());

        let st = status(work.path()).expect("status").expect("repo");
        assert_eq!(st.ahead, 0);
        assert_eq!(st.dirty_files, 0);
        assert!(st.has_remote);
    }

    #[test]
    fn worktree_lifecycle_ships_to_main_and_cleans_up_automatically() {
        let remote = new_isolated_tempdir();
        let _ = run_git(&["init", "--bare", "-b", "main"], remote.path()).expect("bare init");

        let work = new_isolated_tempdir();
        init_repo(work.path(), Some("main"), true).expect("init");
        configure_test_identity(work.path());
        let _ = run_git(
            &["remote", "add", "origin", &remote.path().to_string_lossy()],
            work.path(),
        )
        .expect("add remote");
        std::fs::write(work.path().join("base.txt"), "base\n").expect("write");
        ship(
            work.path(),
            &GitShipRequest {
                message: Some("chore: seed".into()),
                mode: GitShipMode::DirectMain,
                cleanup_worktree: true,
                files: None,
            },
        )
        .expect("initial ship");

        // Create a linked session worktree.
        let wt = create_worktree(work.path(), "HUD Polish!", None).expect("create_worktree");
        assert_eq!(wt.branch, "wt/hud-polish");
        assert!(wt.worktree_path.is_dir());

        let wt_st = status(&wt.worktree_path).expect("wt status").expect("repo");
        assert!(wt_st.is_linked_worktree);
        assert_eq!(wt_st.branch.as_deref(), Some("wt/hud-polish"));

        // Edit in the worktree and ship straight to main with auto-cleanup.
        std::fs::write(wt.worktree_path.join("hud.txt"), "polished\n").expect("write hud");
        let shipped = ship(
            &wt.worktree_path,
            &GitShipRequest {
                message: Some("feat: polish HUD".into()),
                mode: GitShipMode::DirectMain,
                cleanup_worktree: true,
                files: None,
            },
        )
        .expect("ship worktree to main");

        assert!(shipped.pushed);
        assert!(shipped.integrated_into_main);
        assert_eq!(shipped.branch, "main");
        assert!(shipped.removed_worktree.is_some());
        assert_eq!(
            shipped.new_working_dir.as_deref(),
            Some(work.path().canonicalize().unwrap().as_path())
        );
        assert!(!wt.worktree_path.exists());
        assert!(work.path().join("hud.txt").is_file());
    }
}
