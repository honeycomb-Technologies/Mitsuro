use std::path::{Path, PathBuf};

use crate::error::AppError;

pub fn validate_path_within(base: &Path, path: &Path) -> Result<(), AppError> {
    let canonical_base = base
        .canonicalize()
        .map_err(|e| AppError::Internal(format!("Failed to canonicalize base dir: {}", e)))?;

    let check_path = find_existing_ancestor(path)
        .ok_or_else(|| AppError::BadRequest("Invalid path: no existing ancestor".to_string()))?;

    let canonical_check = check_path
        .canonicalize()
        .map_err(|e| AppError::Internal(format!("Failed to canonicalize path: {}", e)))?;

    if canonical_check.starts_with(&canonical_base) {
        return Ok(());
    }

    // Support legitimate top-level symlinks owned directly inside the allowed
    // root (for example `~/Work -> /mnt/data/Work` on Linux desktops with
    // secondary data mounts) without allowing `..` traversal or nested
    // repository symlinks to escape `base`.
    if path_within_base_symlink_targets(&canonical_base, &canonical_check) {
        return Ok(());
    }

    Err(AppError::BadRequest(
        "Path must be within allowed directory".to_string(),
    ))
}

/// Check if `canonical_check` lies inside the canonical target of a direct
/// symlink entry owned inside `canonical_base` (e.g., `/home/user/Work -> /mnt/data/Work`).
fn path_within_base_symlink_targets(canonical_base: &Path, canonical_check: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(canonical_base) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.file_type().is_symlink() {
            continue;
        }
        if let Ok(target) = entry.path().canonicalize() {
            if target.is_dir() && canonical_check.starts_with(&target) {
                return true;
            }
        }
    }
    false
}

pub fn find_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut current = path.to_path_buf();
    loop {
        if current.exists() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::validate_path_within;

    #[test]
    fn rejects_parent_traversal_and_outside_paths() {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = temp.path().join("home");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        assert!(validate_path_within(&base, &outside).is_err());
        assert!(validate_path_within(&base, &base.join("../outside")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn allows_mounted_symlink_inside_base_directory() {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = temp.path().join("home");
        let mount_target = temp.path().join("mnt-data-work");
        let repo = mount_target.join("Mitsuro");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::os::unix::fs::symlink(&mount_target, base.join("Work")).unwrap();

        // Both symlink path (`~/Work/Mitsuro`) and canonical target (`/mnt/data/Work/Mitsuro`)
        // are allowed because `Work` is an explicit symlink inside `base`.
        assert!(validate_path_within(&base, &base.join("Work/Mitsuro")).is_ok());
        assert!(validate_path_within(&base, &repo).is_ok());
        // Sibling outside paths and nested repository escape symlinks remain blocked.
        let sibling = temp.path().join("unrelated");
        std::fs::create_dir_all(&sibling).unwrap();
        assert!(validate_path_within(&base, &sibling).is_err());
        let nested_escape = repo.join("escape");
        std::os::unix::fs::symlink(&sibling, &nested_escape).unwrap();
        assert!(validate_path_within(&base, &nested_escape).is_err());
    }
}
