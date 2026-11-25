//! Always-loaded bounded markdown memory files (Hermes compounding loop).
//!
//! Three lean files are injected directly into every turn when non-empty:
//! - `~/.mitsuro/USER.md` (1,400 chars) — user profile, style, working habits
//! - `~/.mitsuro/MEMORY.md` (2,400 chars) — machine-wide environment & preferences
//! - `<project>/.mitsuro/MEMORY.md` (2,400 chars) — project commands, traps, conventions
//!
//! Hard character budgets keep prompt cache hit rates high and force periodic
//! distillation (`set_content` / `replace_text`) instead of unbounded drift.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths;

pub const USER_MEMORY_MAX_CHARS: usize = 1_400;
pub const GLOBAL_MEMORY_MAX_CHARS: usize = 2_400;
pub const PROJECT_MEMORY_MAX_CHARS: usize = 2_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFileScope {
    User,
    Global,
    Project,
}

impl MemoryFileScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "user" => Ok(Self::User),
            "global" => Ok(Self::Global),
            "project" => Ok(Self::Project),
            other => bail!("Invalid memory file scope '{other}'. Expected: user, global, project"),
        }
    }

    pub fn max_chars(self) -> usize {
        match self {
            Self::User => USER_MEMORY_MAX_CHARS,
            Self::Global => GLOBAL_MEMORY_MAX_CHARS,
            Self::Project => PROJECT_MEMORY_MAX_CHARS,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::User => "User Profile (USER.md)",
            Self::Global => "Global Memory (~/.mitsuro/MEMORY.md)",
            Self::Project => "Project Memory (.mitsuro/MEMORY.md)",
        }
    }

    pub fn resolve_path(self, project_dir: Option<&Path>) -> Result<PathBuf> {
        match self {
            Self::User => Ok(paths::user_memory_path()),
            Self::Global => Ok(paths::global_memory_path()),
            Self::Project => {
                let root = project_dir
                    .context("project memory file requires an active project_dir")?;
                Ok(paths::project_memory_path(root))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFileSnapshot {
    pub scope: MemoryFileScope,
    pub path: String,
    pub content: String,
    pub char_count: usize,
    pub max_chars: usize,
    pub percent_full: u8,
    pub exists: bool,
}

pub fn read_memory_file(
    scope: MemoryFileScope,
    project_dir: Option<&Path>,
) -> Result<MemoryFileSnapshot> {
    let path = scope.resolve_path(project_dir)?;
    let max_chars = scope.max_chars();
    let (exists, raw) = match fs::read_to_string(&path) {
        Ok(content) => (true, content),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (false, String::new()),
        Err(err) => {
            return Err(err)
                .with_context(|| format!("reading memory file {}", path.display()));
        }
    };
    let trimmed = raw.trim().to_string();
    let char_count = trimmed.chars().count();
    let percent_full = ((char_count.saturating_mul(100)) / max_chars.max(1)).min(100) as u8;
    Ok(MemoryFileSnapshot {
        scope,
        path: path.to_string_lossy().to_string(),
        content: trimmed,
        char_count,
        max_chars,
        percent_full,
        exists,
    })
}

/// Append a concise bullet/entry to a bounded memory file, deduplicating exact
/// line matches and refusing writes that exceed the scope's character budget.
pub fn add_memory_file_entry(
    scope: MemoryFileScope,
    project_dir: Option<&Path>,
    entry: &str,
) -> Result<MemoryFileSnapshot> {
    let cleaned = entry.trim();
    ensure!(!cleaned.is_empty(), "Memory entry must not be empty");
    let formatted = if cleaned.starts_with("- ") || cleaned.starts_with("* ") || cleaned.starts_with('#') {
        cleaned.to_string()
    } else {
        format!("- {cleaned}")
    };

    let current = read_memory_file(scope, project_dir)?;
    let normalized_target = normalize_line(&formatted);
    if current
        .content
        .lines()
        .any(|line| normalize_line(line) == normalized_target)
    {
        return Ok(current);
    }

    let next = if current.content.is_empty() {
        formatted
    } else {
        format!("{}\n{}", current.content, formatted)
    };
    let next_chars = next.chars().count();
    let max_chars = scope.max_chars();
    if next_chars > max_chars {
        bail!(
            "Memory file '{}' would reach {next_chars}/{max_chars} chars (over budget). Condense or prune existing entries using file_replace, file_remove, or file_set first.",
            scope.as_str()
        );
    }

    write_atomic(&scope.resolve_path(project_dir)?, &next)?;
    read_memory_file(scope, project_dir)
}

/// Replace an exact substring inside a memory file while enforcing budget.
pub fn replace_memory_file_text(
    scope: MemoryFileScope,
    project_dir: Option<&Path>,
    old_text: &str,
    new_text: &str,
) -> Result<MemoryFileSnapshot> {
    let old_trimmed = old_text.trim();
    ensure!(!old_trimmed.is_empty(), "old_text must not be empty");
    let current = read_memory_file(scope, project_dir)?;
    ensure!(
        current.content.contains(old_trimmed),
        "Could not find target text in '{}' memory file",
        scope.as_str()
    );

    let updated = current
        .content
        .replacen(old_trimmed, new_text.trim(), 1)
        .trim()
        .to_string();
    let updated_chars = updated.chars().count();
    let max_chars = scope.max_chars();
    ensure!(
        updated_chars <= max_chars,
        "Updated memory file '{}' would reach {updated_chars}/{max_chars} chars (over budget).",
        scope.as_str()
    );

    write_atomic(&scope.resolve_path(project_dir)?, &updated)?;
    read_memory_file(scope, project_dir)
}

/// Remove every line matching `match_text` (case-insensitive substring) from a memory file.
pub fn remove_memory_file_entry(
    scope: MemoryFileScope,
    project_dir: Option<&Path>,
    match_text: &str,
) -> Result<(MemoryFileSnapshot, usize)> {
    let needle = match_text.trim().to_ascii_lowercase();
    ensure!(!needle.is_empty(), "match_text must not be empty");
    let current = read_memory_file(scope, project_dir)?;
    let mut kept = Vec::new();
    let mut removed = 0usize;
    for line in current.content.lines() {
        if line.to_ascii_lowercase().contains(&needle) {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    let next = kept.join("\n").trim().to_string();
    if removed > 0 {
        write_atomic(&scope.resolve_path(project_dir)?, &next)?;
    }
    Ok((read_memory_file(scope, project_dir)?, removed))
}

/// Replace the complete content of a memory file (used for Hermes self-compaction).
pub fn set_memory_file_content(
    scope: MemoryFileScope,
    project_dir: Option<&Path>,
    content: &str,
) -> Result<MemoryFileSnapshot> {
    let trimmed = content.trim();
    let char_count = trimmed.chars().count();
    let max_chars = scope.max_chars();
    ensure!(
        char_count <= max_chars,
        "Memory file '{}' content is {char_count}/{max_chars} chars (over budget). Condense to <= {max_chars} chars.",
        scope.as_str()
    );
    write_atomic(&scope.resolve_path(project_dir)?, trimmed)?;
    read_memory_file(scope, project_dir)
}

/// Build the always-injected Hermes memory-files prompt section.
///
/// Global files (`USER.md` and `~/.mitsuro/MEMORY.md`) are only loaded in
/// single-tenant owner mode (`user_id.is_none()`) so multi-tenant sessions
/// never read host-owner global memory.
pub fn build_hermes_memory_files_prompt(
    project_dir: Option<&Path>,
    user_id: Option<&str>,
) -> String {
    let mut blocks = Vec::new();
    let scopes: &[MemoryFileScope] = if user_id.is_none() {
        &[
            MemoryFileScope::User,
            MemoryFileScope::Global,
            MemoryFileScope::Project,
        ]
    } else {
        &[MemoryFileScope::Project]
    };

    for &scope in scopes {
        let Ok(snapshot) = read_memory_file(scope, project_dir) else {
            continue;
        };
        if snapshot.content.is_empty() {
            continue;
        }
        let body = if snapshot.char_count > snapshot.max_chars {
            let truncated: String = snapshot.content.chars().take(snapshot.max_chars).collect();
            format!("{truncated}\n[TRUNCATED AT {} CHAR BUDGET — compact via memory(action=\"file_set\")]", snapshot.max_chars)
        } else {
            snapshot.content
        };
        blocks.push(format!(
            "## {} [{}/{} chars, {}%]\n{}",
            scope.label(),
            snapshot.char_count,
            snapshot.max_chars,
            snapshot.percent_full,
            body
        ));
    }

    if blocks.is_empty() {
        return String::new();
    }

    format!(
        "[BOUNDED MEMORY FILES]\nAlways-loaded persistent notes. Keep them crisp and under budget via `memory` (`file_add`, `file_replace`, `file_remove`, `file_set`). Compact entries when a file nears 85% capacity.\n{}\n[/BOUNDED MEMORY FILES]",
        blocks.join("\n\n")
    )
}

fn normalize_line(line: &str) -> String {
    line.trim()
        .trim_start_matches("- ")
        .trim_start_matches("* ")
        .trim()
        .to_ascii_lowercase()
}

fn write_atomic(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating memory directory {}", parent.display()))?;
    }
    let tmp = path.with_extension("md.tmp");
    let payload = if content.is_empty() {
        String::new()
    } else {
        format!("{content}\n")
    };
    fs::write(&tmp, payload)
        .with_context(|| format!("writing temporary memory file {}", tmp.display()))?;
    fs::rename(&tmp, path)
        .with_context(|| format!("committing memory file {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn memory_files_enforce_budgets_dedupe_replace_remove_and_compact() {
        let project = TempDir::new().expect("project dir");

        // Add & deduplicate
        let s1 = add_memory_file_entry(
            MemoryFileScope::Project,
            Some(project.path()),
            "Run cargo test with -j 4 -- --test-threads=4",
        )
        .expect("add 1");
        assert!(s1.exists);
        assert!(s1.content.contains("- Run cargo test with -j 4"));

        let s_dup = add_memory_file_entry(
            MemoryFileScope::Project,
            Some(project.path()),
            "- run cargo test with -j 4 -- --test-threads=4",
        )
        .expect("dedupe");
        assert_eq!(s_dup.content.lines().count(), 1);

        // Replace
        let s2 = replace_memory_file_text(
            MemoryFileScope::Project,
            Some(project.path()),
            "-j 4",
            "-j 4 --offline",
        )
        .expect("replace");
        assert!(s2.content.contains("-j 4 --offline"));

        // Prompt injection renders project memory block with capacity telemetry
        let prompt = build_hermes_memory_files_prompt(Some(project.path()), Some("tenant-1"));
        assert!(prompt.contains("[BOUNDED MEMORY FILES]"));
        assert!(prompt.contains("Project Memory (.mitsuro/MEMORY.md)"));
        assert!(prompt.contains("-j 4 --offline"));

        // Over-budget write fails cleanly
        let huge = "x".repeat(PROJECT_MEMORY_MAX_CHARS + 50);
        let err = add_memory_file_entry(MemoryFileScope::Project, Some(project.path()), &huge)
            .expect_err("over budget must fail");
        assert!(err.to_string().contains("over budget"));

        // Self-compaction via set_memory_file_content succeeds within budget
        let compacted = set_memory_file_content(
            MemoryFileScope::Project,
            Some(project.path()),
            "- Compact rule: offline -j 4 tests",
        )
        .expect("compact");
        assert_eq!(compacted.content, "- Compact rule: offline -j 4 tests");

        // Remove entry
        let (after_remove, removed) =
            remove_memory_file_entry(MemoryFileScope::Project, Some(project.path()), "offline")
                .expect("remove");
        assert_eq!(removed, 1);
        assert!(after_remove.content.is_empty());
    }
}
