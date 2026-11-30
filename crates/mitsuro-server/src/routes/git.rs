//! Git status, diff, branch, worktree, auto-init, and one-click Ship endpoints.

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};

use super::session_access::{current_user_id, request_workspace_scope};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::{
    GitBranchResponse, GitBranchesResponse, GitChangedFileResponse, GitChangesResponse,
    GitCheckoutRequest, GitCreateWorktreeRequest, GitCreateWorktreeResponse, GitDiffQuery,
    GitFetchRequest, GitFetchResponse, GitFileDiffResponse, GitInitRequest, GitInitResponse,
    GitQuery, GitRemoveWorktreeRequest, GitRemoveWorktreeResponse, GitShipMessageRequest,
    GitShipMessageResponse, GitShipRequest, GitShipResponse, GitStatusResponse,
    GitWorktreeResponse, GitWorktreesResponse,
};
use crate::utils::workspace::resolve_scoped_workspace_path;
use crate::AppState;

/// Build the git router (`/api/git/*`).
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(get_status))
        .route("/changes", get(list_changes))
        .route("/diff", get(get_file_diff))
        .route("/branches", get(list_branches))
        .route(
            "/worktrees",
            get(list_worktrees)
                .post(create_worktree)
                .delete(remove_worktree),
        )
        .route("/checkout", post(checkout_branch))
        .route("/init", post(init_repository))
        .route("/fetch", post(fetch_repository))
        .route("/ship/message", post(draft_ship_message))
        .route("/ship", post(ship_changes))
}

async fn run_git_blocking<T, F>(f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| AppError::Internal(format!("Git task failed: {err}")))?
        .map_err(to_bad_request)
}

async fn list_changes(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<GitQuery>,
) -> Result<Json<GitChangesResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), query.path.as_deref())?;
    let scope = mitsuro_core::git::GitDiffScope::parse(query.scope.as_deref());
    let changes =
        run_git_blocking(move || mitsuro_core::git::changes_with_scope(&path, scope)).await?;
    let Some(changes) = changes else {
        return Ok(Json(GitChangesResponse {
            in_repo: false,
            repo_root: None,
            scope: scope.as_str().to_string(),
            base_ref: None,
            files: Vec::new(),
            truncated: false,
        }));
    };

    Ok(Json(GitChangesResponse {
        in_repo: true,
        repo_root: Some(changes.repo_root.display().to_string()),
        scope: changes.scope.as_str().to_string(),
        base_ref: changes.base_ref,
        files: changes
            .files
            .into_iter()
            .map(|file| GitChangedFileResponse {
                path: file.path,
                status: file.status,
                additions: file.additions,
                deletions: file.deletions,
            })
            .collect(),
        truncated: changes.truncated,
    }))
}

async fn get_file_diff(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<GitDiffQuery>,
) -> Result<Json<GitFileDiffResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), query.path.as_deref())?;
    let file = query.file.clone();
    let scope = mitsuro_core::git::GitDiffScope::parse(query.scope.as_deref());
    let diff =
        run_git_blocking(move || mitsuro_core::git::file_diff_with_scope(&path, &file, scope))
            .await?
            .ok_or_else(|| {
                AppError::BadRequest("Path is not inside a git repository".to_string())
            })?;
    Ok(Json(GitFileDiffResponse {
        path: diff.path,
        patch: diff.patch,
        truncated: diff.truncated,
        binary: diff.binary,
    }))
}

async fn get_status(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<GitQuery>,
) -> Result<Json<GitStatusResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), query.path.as_deref())?;
    let status = run_git_blocking(move || mitsuro_core::git::status(&path)).await?;
    Ok(Json(status.map_or_else(not_in_repo_status, to_status_response)))
}

async fn list_branches(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<GitQuery>,
) -> Result<Json<GitBranchesResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), query.path.as_deref())?;
    let (repo_root, branches) = run_git_blocking(move || {
        let Some(root) = mitsuro_core::git::resolve_repo_root(&path)? else {
            anyhow::bail!("Path is not inside a git repository");
        };
        let branches = mitsuro_core::git::branches(&path)?.unwrap_or_default();
        Ok((root, branches))
    })
    .await?;

    Ok(Json(GitBranchesResponse {
        repo_root: repo_root.display().to_string(),
        branches: branches
            .into_iter()
            .map(|b| GitBranchResponse {
                name: b.name,
                is_current: b.is_current,
                upstream: b.upstream,
                is_remote: b.is_remote,
                checked_out_worktree: b.checked_out_worktree.map(|p| p.display().to_string()),
            })
            .collect(),
    }))
}

async fn list_worktrees(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<GitQuery>,
) -> Result<Json<GitWorktreesResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), query.path.as_deref())?;
    let (repo_root, worktrees) = run_git_blocking(move || {
        let Some(root) = mitsuro_core::git::resolve_repo_root(&path)? else {
            anyhow::bail!("Path is not inside a git repository");
        };
        let worktrees = mitsuro_core::git::worktrees(&path)?.unwrap_or_default();
        Ok((root, worktrees))
    })
    .await?;

    Ok(Json(GitWorktreesResponse {
        repo_root: repo_root.display().to_string(),
        worktrees: worktrees
            .into_iter()
            .map(|wt| GitWorktreeResponse {
                path: wt.path.display().to_string(),
                branch: wt.branch,
                head: wt.head,
                is_current: wt.is_current,
                is_main: wt.is_main,
            })
            .collect(),
    }))
}

async fn checkout_branch(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitCheckoutRequest>,
) -> Result<Json<GitStatusResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let branch = req.branch.clone();
    let create = req.create;
    let start_point = req.start_point.clone();

    let status = run_git_blocking(move || {
        mitsuro_core::git::checkout(&path, &branch, create, start_point.as_deref())?;
        mitsuro_core::git::status(&path)?
            .ok_or_else(|| anyhow::anyhow!("Path is not inside a git repository"))
    })
    .await?;

    state.sync_hub.emit_git_changed(
        current_user_id(user.as_ref()).map(ToOwned::to_owned),
        status.repo_root.display().to_string(),
        status.branch.clone(),
        Some("checkout".to_string()),
    );

    Ok(Json(to_status_response(status)))
}

async fn init_repository(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitInitRequest>,
) -> Result<Json<GitInitResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let default_branch = req.default_branch.clone();
    let seed_gitignore = req.seed_gitignore;

    let (outcome, status) = run_git_blocking(move || {
        let outcome =
            mitsuro_core::git::init_repo(&path, default_branch.as_deref(), seed_gitignore)?;
        let status = mitsuro_core::git::status(&outcome.repo_root)?
            .ok_or_else(|| anyhow::anyhow!("Initialized repository status unavailable"))?;
        Ok((outcome, status))
    })
    .await?;

    state.sync_hub.emit_git_changed(
        current_user_id(user.as_ref()).map(ToOwned::to_owned),
        outcome.repo_root.display().to_string(),
        Some(outcome.branch.clone()),
        Some("init".to_string()),
    );

    Ok(Json(GitInitResponse {
        repo_root: outcome.repo_root.display().to_string(),
        branch: outcome.branch,
        already_initialized: outcome.already_initialized,
        created_gitignore: outcome.created_gitignore,
        status: to_status_response(status),
    }))
}

async fn fetch_repository(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitFetchRequest>,
) -> Result<Json<GitFetchResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let (fetched, status) = run_git_blocking(move || {
        let fetched = mitsuro_core::git::fetch(&path)?;
        let status = mitsuro_core::git::status(&path)?
            .ok_or_else(|| anyhow::anyhow!("Path is not inside a git repository"))?;
        Ok((fetched, status))
    })
    .await?;

    state.sync_hub.emit_git_changed(
        current_user_id(user.as_ref()).map(ToOwned::to_owned),
        status.repo_root.display().to_string(),
        status.branch.clone(),
        Some("fetch".to_string()),
    );

    Ok(Json(GitFetchResponse {
        fetched,
        status: to_status_response(status),
    }))
}

async fn draft_ship_message(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitShipMessageRequest>,
) -> Result<Json<GitShipMessageResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let context = run_git_blocking(move || mitsuro_core::git::collect_ship_context(&path)).await?;
    let (message, generated_by_model) = generate_or_fallback_commit_message(
        &state,
        current_user_id(user.as_ref()),
        req.model.as_deref(),
        &context,
    )
    .await;

    Ok(Json(GitShipMessageResponse {
        message,
        generated_by_model,
    }))
}

async fn ship_changes(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitShipRequest>,
) -> Result<Json<GitShipResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let explicit_message = req
        .message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let resolved_message = match explicit_message {
        Some(msg) => Some(msg),
        None => {
            let ctx_path = path.clone();
            let context =
                run_git_blocking(move || mitsuro_core::git::collect_ship_context(&ctx_path))
                    .await
                    .unwrap_or_default();
            if context.trim().is_empty() {
                None
            } else {
                let (drafted, _) = generate_or_fallback_commit_message(
                    &state,
                    current_user_id(user.as_ref()),
                    req.model.as_deref(),
                    &context,
                )
                .await;
                Some(drafted)
            }
        }
    };

    let core_req = mitsuro_core::git::GitShipRequest {
        message: resolved_message,
        mode: req.mode,
        cleanup_worktree: req.cleanup_worktree,
        files: req.files,
    };

    let (outcome, status) = run_git_blocking(move || {
        let outcome = mitsuro_core::git::ship(&path, &core_req)?;
        let status_dir = outcome
            .new_working_dir
            .as_deref()
            .unwrap_or(path.as_path());
        let status = mitsuro_core::git::status(status_dir)?
            .ok_or_else(|| anyhow::anyhow!("Shipped repository status unavailable"))?;
        Ok((outcome, status))
    })
    .await?;

    let owner = current_user_id(user.as_ref()).map(ToOwned::to_owned);
    state.sync_hub.emit_git_changed(
        owner.clone(),
        status.repo_root.display().to_string(),
        Some(outcome.branch.clone()),
        Some("ship".to_string()),
    );
    if let Some(ref removed) = outcome.removed_worktree {
        state.sync_hub.emit_git_changed(
            owner,
            removed.display().to_string(),
            Some(outcome.branch.clone()),
            Some("ship_worktree_removed".to_string()),
        );
    }

    Ok(Json(GitShipResponse {
        commit_sha: outcome.commit_sha,
        commit_message: outcome.commit_message,
        branch: outcome.branch,
        mode: outcome.mode,
        pushed: outcome.pushed,
        remote_ref: outcome.remote_ref,
        integrated_into_main: outcome.integrated_into_main,
        removed_worktree: outcome.removed_worktree.map(|p| p.display().to_string()),
        new_working_dir: outcome.new_working_dir.map(|p| p.display().to_string()),
        pr_url: outcome.pr_url,
        pr_number: outcome.pr_number,
        summary: outcome.summary,
        status: to_status_response(status),
    }))
}

async fn create_worktree(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitCreateWorktreeRequest>,
) -> Result<Json<GitCreateWorktreeResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let name = req.name.clone();
    let base_ref = req.base_ref.clone();

    let outcome = run_git_blocking(move || {
        mitsuro_core::git::create_worktree(&path, &name, base_ref.as_deref())
    })
    .await?;

    state.sync_hub.emit_git_changed(
        current_user_id(user.as_ref()).map(ToOwned::to_owned),
        outcome.repo_root.display().to_string(),
        Some(outcome.branch.clone()),
        Some("worktree_created".to_string()),
    );

    Ok(Json(GitCreateWorktreeResponse {
        repo_root: outcome.repo_root.display().to_string(),
        worktree_path: outcome.worktree_path.display().to_string(),
        branch: outcome.branch,
        base_ref: outcome.base_ref,
    }))
}

async fn remove_worktree(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<GitRemoveWorktreeRequest>,
) -> Result<Json<GitRemoveWorktreeResponse>, AppError> {
    let path = resolve_git_path(&state, user.as_ref(), req.path.as_deref())?;
    let wt_path = resolve_git_path(&state, user.as_ref(), Some(&req.worktree_path))?;
    let delete_branch = req.delete_branch;
    let force = req.force;

    let outcome = run_git_blocking(move || {
        mitsuro_core::git::remove_worktree(&path, &wt_path, delete_branch, force)
    })
    .await?;

    state.sync_hub.emit_git_changed(
        current_user_id(user.as_ref()).map(ToOwned::to_owned),
        outcome.main_repo_root.display().to_string(),
        None,
        Some("worktree_removed".to_string()),
    );

    Ok(Json(GitRemoveWorktreeResponse {
        main_repo_root: outcome.main_repo_root.display().to_string(),
        removed_path: outcome.removed_path.display().to_string(),
        deleted_branch: outcome.deleted_branch,
    }))
}

async fn generate_or_fallback_commit_message(
    state: &AppState,
    user_id: Option<&str>,
    model_hint: Option<&str>,
    diff_context: &str,
) -> (String, bool) {
    let base_client = match model_hint.map(str::trim).filter(|m| !m.is_empty()) {
        Some(model) => state
            .resolve_ai_client_for_user(Some(model), user_id)
            .await
            .or_else(|| state.ai_client.clone()),
        None => state
            .resolve_ai_client_for_user(None, user_id)
            .await
            .or_else(|| state.ai_client.clone()),
    };

    if let Some(fallback_client) = base_client {
        let provider = fallback_client.provider_id();
        let (_, by_provider) = state.model_registry.get_organized_models(&[provider]).await;
        let provider_models = by_provider
            .into_iter()
            .find(|(p, _)| *p == provider)
            .map(|(_, models)| models)
            .unwrap_or_default();

        let fast_client = match mitsuro_core::ai::select_fast_title_model(
            fallback_client.resolved_model(),
            &provider_models,
        ) {
            Some(fast_meta) if fast_meta.key() != fallback_client.resolved_model().key => state
                .resolve_ai_client_for_key_for_user(&fast_meta.key(), user_id)
                .await
                .unwrap_or_else(|| Arc::clone(&fallback_client)),
            _ => Arc::clone(&fallback_client),
        };

        if let Some(generated) =
            mitsuro_core::ai::generate_commit_message(&fast_client, diff_context).await
        {
            return (generated, true);
        }
    }

    (mitsuro_core::ai::derive_commit_message(diff_context), false)
}

fn to_bad_request(err: anyhow::Error) -> AppError {
    AppError::BadRequest(err.to_string())
}

fn resolve_git_path(
    state: &AppState,
    user: Option<&CurrentUser>,
    requested: Option<&str>,
) -> Result<PathBuf, AppError> {
    let workspace_scope = request_workspace_scope(state, user);
    resolve_scoped_workspace_path(
        requested,
        &workspace_scope.base_dir,
        &workspace_scope.allowed_root,
    )
}

fn not_in_repo_status() -> GitStatusResponse {
    GitStatusResponse {
        in_repo: false,
        repo_root: None,
        main_repo_root: None,
        branch: None,
        default_branch: None,
        head: None,
        upstream: None,
        has_remote: false,
        is_unborn_head: false,
        is_linked_worktree: false,
        branch_files: 0,
        branch_additions: 0,
        branch_deletions: 0,
        worktree_additions: 0,
        worktree_deletions: 0,
        pr_number: None,
        ahead: 0,
        behind: 0,
        staged: 0,
        modified: 0,
        untracked: 0,
        conflicted: 0,
        total_changes: 0,
    }
}

fn to_status_response(status: mitsuro_core::git::GitStatusSummary) -> GitStatusResponse {
    let total_changes = status.total_changes();
    GitStatusResponse {
        in_repo: true,
        repo_root: Some(status.repo_root.display().to_string()),
        main_repo_root: status.main_repo_root.map(|p| p.display().to_string()),
        branch: status.branch,
        default_branch: status.default_branch,
        head: status.head,
        upstream: status.upstream,
        has_remote: status.has_remote,
        is_unborn_head: status.is_unborn_head,
        is_linked_worktree: status.is_linked_worktree,
        branch_files: status.branch_files,
        branch_additions: status.branch_additions,
        branch_deletions: status.branch_deletions,
        worktree_additions: status.worktree_additions,
        worktree_deletions: status.worktree_deletions,
        pr_number: status.pr_number,
        ahead: status.ahead,
        behind: status.behind,
        staged: status.staged,
        modified: status.modified,
        untracked: status.untracked,
        conflicted: status.conflicted,
        total_changes,
    }
}

#[cfg(test)]
mod tests {
    use crate::routes::test_support::current_user;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    use tokio::sync::{Mutex, RwLock};

    use mitsuro_core::agent::{AgentCancellation, UserHookManager};
    use mitsuro_core::ai::models::create_model_registry;
    use mitsuro_core::mcp::McpManager;
    use mitsuro_core::process::ProcessRegistry;
    use mitsuro_core::skills::SkillsManager;
    use mitsuro_core::storage::credentials::CredentialStore;
    use mitsuro_core::storage::Database;
    use mitsuro_core::tools::registry::ToolRegistry;

    use super::resolve_git_path;
    use crate::error::AppError;
    use crate::AppState;

    fn create_test_state() -> (AppState, PathBuf) {
        let temp_dir =
            std::env::temp_dir().join(format!("mitsuro-server-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir should exist");
        let db_path = temp_dir.join("mitsuro.db");
        Database::new(&db_path).expect("database should initialize");
        let working_dir = temp_dir.join("workspace");
        std::fs::create_dir_all(&working_dir).expect("workspace should exist");

        (
            AppState {
                server_port: 3000,
                db_pool: mitsuro_core::storage::DatabasePool::new(&db_path).expect("db pool"),
                db_path: Arc::new(db_path),
                working_dir: Arc::new(working_dir.clone()),
                ai_client: None,
                tool_registry: Arc::new(ToolRegistry::new()),
                process_registry: Arc::new(ProcessRegistry::new()),
                model_registry: create_model_registry(),
                credential_store: Arc::new(RwLock::new(CredentialStore::default())),
                mcp_manager: Arc::new(McpManager::new(working_dir.clone())),
                hook_manager: Arc::new(RwLock::new(UserHookManager::new())),
                skills_manager: Arc::new(RwLock::new(SkillsManager::with_defaults(&working_dir))),
                cancellation: AgentCancellation::new(),
                session_locks: Arc::new(RwLock::new(HashMap::new())),
                session_inputs: Arc::new(RwLock::new(HashMap::new())),
                session_presence: Arc::new(RwLock::new(HashMap::new())),
                session_control_leases: Arc::new(RwLock::new(
                    crate::control_leases::SessionControlLeaseRegistry::default(),
                )),
                agent_streams: Arc::new(RwLock::new(
                    crate::agent_streams::AgentStreamHub::default(),
                )),
                sync_hub: Arc::new(crate::sync_hub::SyncHub::default()),
                remote_access: Arc::new(RwLock::new(crate::remote_access::RemoteAccessConfig {
                    enabled: true,
                    token: "test-token".to_string(),
                })),
                device_access: Default::default(),
                active_agent_streams: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                peak_rss_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                peak_virtual_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                push_service: None,
                oauth_flows: Arc::new(Mutex::new(HashMap::new())),
                scheduler: crate::scheduler::SchedulerService::new(),
                terminal_manager: Arc::new(crate::routes::terminals::TerminalManager::production()),
                browser_runtime: Arc::new(crate::routes::browser::AtlasRuntime::default()),
                file_preview_grants: Arc::new(crate::routes::files::FilePreviewGrantStore::default()),
            },
            temp_dir,
        )
    }

    #[tokio::test]
    async fn resolve_git_path_rejects_paths_outside_user_root() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let outside_root = temp_dir.join("outside");
        std::fs::create_dir_all(&user_root).expect("user root should exist");
        std::fs::create_dir_all(&outside_root).expect("outside root should exist");

        let result = resolve_git_path(
            &state,
            Some(&current_user("alice", &user_root)),
            Some(outside_root.to_string_lossy().as_ref()),
        );

        assert!(matches!(result, Err(AppError::BadRequest(_))));
    }

    #[tokio::test]
    async fn resolve_git_path_allows_relative_paths_within_user_root() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let repo_dir = user_root.join("repo");
        std::fs::create_dir_all(&repo_dir).expect("repo dir should exist");

        let result = resolve_git_path(
            &state,
            Some(&current_user("alice", &user_root)),
            Some("repo"),
        );
        let path = match result {
            Ok(path) => path,
            Err(_) => panic!("git path should resolve"),
        };

        assert_eq!(path, repo_dir);
    }
}
