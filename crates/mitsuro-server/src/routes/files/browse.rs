use std::path::{Path, PathBuf};

use axum::{extract::Query, Json};
use tokio::fs;

use super::policy::FilesPolicy;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::{BrowseEntry, BrowseQuery, BrowseResponse};
use crate::utils::paths::validate_path_within;
use crate::utils::workspace::resolve_scoped_workspace_path;

pub(super) async fn browse_directories(
    user: Option<CurrentUser>,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<BrowseResponse>, AppError> {
    let canonical_home = resolve_browse_home(user.as_ref())?;
    let current = resolve_browse_root(&canonical_home, query.path.as_deref())?;

    if !current.is_dir() {
        return Err(AppError::BadRequest(format!(
            "Path is not a directory: {}",
            current.display()
        )));
    }

    let parent = compute_browse_parent(&canonical_home, &current);
    let directories = list_visible_directories(&current, FilesPolicy::default()).await?;

    Ok(Json(BrowseResponse {
        current: current.display().to_string(),
        parent,
        directories,
    }))
}

fn resolve_browse_home(user: Option<&CurrentUser>) -> Result<PathBuf, AppError> {
    let home = user
        .and_then(|u| u.0.home_dir.clone())
        .or_else(dirs::home_dir)
        .ok_or_else(|| AppError::Internal("Could not determine home directory".to_string()))?;

    home.canonicalize()
        .map_err(|e| AppError::Internal(format!("Failed to canonicalize home: {}", e)))
}

fn resolve_browse_root(home: &Path, requested: Option<&str>) -> Result<PathBuf, AppError> {
    let current_path = resolve_scoped_workspace_path(requested, home, home)?;
    if !current_path.exists() {
        return Err(AppError::NotFound(format!(
            "Directory not found: {}",
            current_path.display()
        )));
    }
    let canonical_current = current_path.canonicalize().map_err(|_| {
        AppError::NotFound(format!("Directory not found: {}", current_path.display()))
    })?;

    validate_path_within(home, &canonical_current)?;

    // Preserve logical home-scoped paths (e.g. `/home/user/Work` when `Work` is
    // a symlink to `/mnt/data/Work`) so `parent` navigation returns smoothly to
    // home rather than getting stuck at `/mnt/data`.
    if current_path.starts_with(home) {
        Ok(current_path)
    } else {
        Ok(canonical_current)
    }
}

fn compute_browse_parent(home: &Path, current: &Path) -> Option<String> {
    if current == home {
        return None;
    }
    let parent = current.parent()?;
    if validate_path_within(home, parent).is_ok() {
        Some(parent.display().to_string())
    } else {
        Some(home.display().to_string())
    }
}

async fn list_visible_directories(
    path: &Path,
    policy: FilesPolicy,
) -> Result<Vec<BrowseEntry>, AppError> {
    let mut directories = Vec::new();
    let mut read_dir = fs::read_dir(path)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read directory: {}", e)))?;

    while let Some(entry) = read_dir
        .next_entry()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read entry: {}", e)))?
    {
        let entry_path = entry.path();
        if !entry_path.is_dir() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();
        if policy.browse_hides(&name) {
            continue;
        }

        directories.push(BrowseEntry {
            name,
            path: entry_path.display().to_string(),
        });
    }

    directories.sort_by_key(|directory| directory.name.to_lowercase());
    Ok(directories)
}
