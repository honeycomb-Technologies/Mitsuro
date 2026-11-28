//! Apply Patch tool - Multi-file patch application with fuzzy line seeking
//!
//! Supports the established patch format:
//! ```text
//! *** Begin Patch
//! *** Update File: path/to/file.rs
//! @@optional context hint
//!  context line (unchanged)
//! -old line to remove
//! +new line to add
//!  more context
//! *** Add File: new/file.rs
//! +first line
//! +second line
//! *** Delete File: obsolete/file.rs
//! *** End Patch
//! ```

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::fs;

use crate::tools::matching;
use crate::tools::registry::Tool;
use crate::tools::{parse_params, ToolContext, ToolResult};

use super::mutation_diagnostics::collect_mutation_warnings;

pub struct ApplyPatchTool;

#[derive(Deserialize)]
struct Params {
    patch: String,
}

#[derive(Debug)]
enum PatchOp {
    Update {
        path: String,
        move_to: Option<String>,
        chunks: Vec<Chunk>,
    },
    Add {
        path: String,
        content: String,
    },
    Delete {
        path: String,
    },
}

#[derive(Debug)]
struct Chunk {
    header: Option<String>,
    context: Vec<ChunkLine>,
    is_eof: bool,
}

#[derive(Debug)]
enum ChunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

enum StagedOp {
    Update {
        display_path: String,
        resolved: PathBuf,
        move_to: Option<(String, PathBuf)>,
        content: String,
    },
    Add {
        display_path: String,
        resolved: PathBuf,
        content: String,
    },
    Delete {
        display_path: String,
        resolved: PathBuf,
    },
}

#[async_trait]
impl Tool for ApplyPatchTool {
    fn name(&self) -> &str {
        "apply_patch"
    }

    fn description(&self) -> &str {
        "Apply an atomic multi-file patch. Supports Update (with optional Move to), Add, and Delete operations with fuzzy line matching, @@ context anchoring, and End of File markers. Validates every file before writing so failed patches leave no partial edits."
    }

    fn prompt(&self) -> Option<&str> {
        Some(
            r#"Use for coordinated multi-file changes when you have a complete patch.

Wrap content in *** Begin Patch / *** End Patch lines. Operations: *** Update File: <path> (with optional *** Move to: <new_path> and *** End of File markers), *** Add File: <path>, *** Delete File: <path>. Read pre-existing Update/Delete targets first; files created or changed by file tools this run need no re-read. Use -, +, and space-prefixed lines for removals, additions, and context. All operations are validated before any file is written."#,
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "patch": {
                    "type": "string",
                    "description": "The patch content in the standard format (*** Begin Patch ... *** End Patch)"
                }
            },
            "required": ["patch"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };

        let ops = match parse_patch(&params.patch) {
            Ok(ops) => ops,
            Err(error) => return ToolResult::error_with_code("invalid_patch", error),
        };

        // Stage and validate every operation in memory before mutating disk so
        // a failure in file N never leaves files 1..N-1 half-patched.
        let mut staged = Vec::with_capacity(ops.len());
        let mut errors = Vec::new();
        let mut virtual_contents: HashMap<PathBuf, String> = HashMap::new();
        let mut staged_created: HashSet<PathBuf> = HashSet::new();
        let mut staged_deleted: HashSet<PathBuf> = HashSet::new();

        for op in &ops {
            match op {
                PatchOp::Update {
                    path,
                    move_to,
                    chunks,
                } => match stage_update(
                    path,
                    move_to.as_deref(),
                    chunks,
                    ctx,
                    &mut virtual_contents,
                    &mut staged_created,
                    &mut staged_deleted,
                )
                .await
                {
                    Ok(op) => staged.push(op),
                    Err(e) => errors.push(format!("{}: {}", path, e)),
                },
                PatchOp::Add { path, content } => match stage_add(
                    path,
                    content,
                    ctx,
                    &mut virtual_contents,
                    &mut staged_created,
                    &mut staged_deleted,
                )
                .await
                {
                    Ok(op) => staged.push(op),
                    Err(e) => errors.push(format!("{}: {}", path, e)),
                },
                PatchOp::Delete { path } => match stage_delete(
                    path,
                    ctx,
                    &mut virtual_contents,
                    &mut staged_created,
                    &mut staged_deleted,
                )
                .await
                {
                    Ok(op) => staged.push(op),
                    Err(e) => errors.push(format!("{}: {}", path, e)),
                },
            }
        }

        if !errors.is_empty() {
            return ToolResult::error_with_details(
                "patch_validation_failed",
                "Patch aborted atomically (no files were modified)",
                Some(json!({
                    "files_modified": [],
                    "files_created": [],
                    "files_deleted": [],
                    "errors": errors,
                })),
                None,
            )
            .with_changed(false);
        }

        let mut files_modified = Vec::new();
        let mut files_created = Vec::new();
        let mut files_deleted = Vec::new();
        let mut diagnostic_paths = Vec::new();
        let mut progress_paths = Vec::new();

        for op in staged {
            match op {
                StagedOp::Update {
                    display_path,
                    resolved,
                    move_to,
                    content,
                } => match commit_update(resolved, move_to, &content, ctx).await {
                    Ok((written_path, moved_display)) => {
                        diagnostic_paths.push(written_path.clone());
                        progress_paths.push(written_path);
                        if let Some(dest) = moved_display {
                            files_modified.push(format!("{display_path} -> {dest}"));
                        } else {
                            files_modified.push(display_path);
                        }
                    }
                    Err(e) => errors.push(format!("{}: {}", display_path, e)),
                },
                StagedOp::Add {
                    display_path,
                    resolved,
                    content,
                } => match commit_add(resolved, &content, ctx).await {
                    Ok(written_path) => {
                        diagnostic_paths.push(written_path.clone());
                        progress_paths.push(written_path);
                        files_created.push(display_path);
                    }
                    Err(e) => errors.push(format!("{}: {}", display_path, e)),
                },
                StagedOp::Delete {
                    display_path,
                    resolved,
                } => match commit_delete(resolved, ctx).await {
                    Ok(deleted_path) => {
                        progress_paths.push(deleted_path);
                        files_deleted.push(display_path);
                    }
                    Err(e) => errors.push(format!("{}: {}", display_path, e)),
                },
            }
        }

        if !errors.is_empty() {
            return ToolResult::error_with_details(
                "patch_partial_failure",
                "Patch failed while writing to disk",
                Some(json!({
                    "files_modified": files_modified,
                    "files_created": files_created,
                    "files_deleted": files_deleted,
                    "errors": errors,
                })),
                None,
            )
            .with_changed(
                !files_modified.is_empty()
                    || !files_created.is_empty()
                    || !files_deleted.is_empty(),
            );
        }

        let msg = format!(
            "Applied patch: {} modified, {} created, {} deleted",
            files_modified.len(),
            files_created.len(),
            files_deleted.len()
        );

        let warnings = collect_mutation_warnings(&diagnostic_paths, &ctx.working_dir).await;

        ToolResult::success_data_with(
            json!({
                "message": msg,
                "files_modified": files_modified,
                "files_created": files_created,
                "files_deleted": files_deleted,
            }),
            warnings,
            None,
            None,
        )
        .with_changed(true)
        .with_progress_change_paths(
            &progress_paths,
            ctx.sandbox_root.as_deref().unwrap_or(&ctx.working_dir),
        )
    }
}

fn strip_directive_path(line: &str, prefix: &str) -> Option<String> {
    let rest = line.strip_prefix(prefix)?;
    let trimmed = rest.trim();
    let trimmed = trimmed.strip_suffix(" ***").unwrap_or(trimmed).trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_patch(patch: &str) -> Result<Vec<PatchOp>, String> {
    let lines: Vec<&str> = patch.trim().lines().collect();
    if !lines
        .first()
        .is_some_and(|line| is_patch_envelope(line, "*** Begin Patch"))
        || !lines
            .last()
            .is_some_and(|line| is_patch_envelope(line, "*** End Patch"))
    {
        return Err(
            "Patch must start with '*** Begin Patch' and end with '*** End Patch'".to_string(),
        );
    }

    let mut ops = Vec::new();
    let mut i = 1;

    while i < lines.len() {
        let line = lines[i].trim();

        if is_patch_envelope(line, "*** End Patch") {
            break;
        }

        if let Some(path) = strip_directive_path(line, "*** Update File:") {
            i += 1;
            let mut move_to: Option<String> = None;
            if i < lines.len() {
                if let Some(dest) = strip_directive_path(lines[i].trim(), "*** Move to:") {
                    move_to = Some(dest);
                    i += 1;
                }
            }

            let mut chunks = Vec::new();
            let mut current_chunk = Vec::new();
            let mut current_header: Option<String> = None;

            while i < lines.len() {
                let l = lines[i];
                let lt = l.trim();

                if is_patch_envelope(lt, "*** End of File") {
                    if !current_chunk.is_empty() {
                        chunks.push(Chunk {
                            header: current_header.take(),
                            context: std::mem::take(&mut current_chunk),
                            is_eof: true,
                        });
                    } else if let Some(last) = chunks.last_mut() {
                        last.is_eof = true;
                    }
                    i += 1;
                    continue;
                }

                if lt.starts_with("*** ") {
                    break;
                }

                if let Some(after_at) = lt.strip_prefix("@@") {
                    if !current_chunk.is_empty() {
                        chunks.push(Chunk {
                            header: current_header.take(),
                            context: std::mem::take(&mut current_chunk),
                            is_eof: false,
                        });
                    }
                    let hint = after_at.trim();
                    current_header = (!hint.is_empty()).then(|| hint.to_string());
                    i += 1;
                    continue;
                }

                if let Some(rest) = l.strip_prefix('-') {
                    current_chunk.push(ChunkLine::Remove(rest.to_string()));
                } else if let Some(rest) = l.strip_prefix('+') {
                    current_chunk.push(ChunkLine::Add(rest.to_string()));
                } else if let Some(rest) = l.strip_prefix(' ') {
                    current_chunk.push(ChunkLine::Context(rest.to_string()));
                } else if l.is_empty() {
                    current_chunk.push(ChunkLine::Context(String::new()));
                } else {
                    current_chunk.push(ChunkLine::Context(l.to_string()));
                }

                i += 1;
            }

            if !current_chunk.is_empty() {
                chunks.push(Chunk {
                    header: current_header.take(),
                    context: current_chunk,
                    is_eof: false,
                });
            }

            let has_change = chunks.iter().any(|chunk| {
                chunk
                    .context
                    .iter()
                    .any(|line| matches!(line, ChunkLine::Remove(_) | ChunkLine::Add(_)))
            });
            if !has_change && move_to.is_none() {
                return Err(format!(
                    "Update File operation for '{path}' contains no added or removed lines"
                ));
            }
            ops.push(PatchOp::Update {
                path,
                move_to,
                chunks,
            });
        } else if let Some(path) = strip_directive_path(line, "*** Add File:") {
            i += 1;
            let mut content_lines = Vec::new();

            while i < lines.len() {
                let l = lines[i];
                if l.trim().starts_with("*** ") {
                    break;
                }
                if let Some(rest) = l.strip_prefix('+') {
                    content_lines.push(rest.to_string());
                } else {
                    content_lines.push(l.to_string());
                }
                i += 1;
            }

            ops.push(PatchOp::Add {
                path,
                content: content_lines.join("\n"),
            });
        } else if let Some(path) = strip_directive_path(line, "*** Delete File:") {
            i += 1;
            ops.push(PatchOp::Delete { path });
        } else {
            i += 1;
        }
    }

    if ops.is_empty() {
        return Err("No Add, Update, or Delete operations found in patch".to_string());
    }

    Ok(ops)
}

fn is_patch_envelope(line: &str, expected: &str) -> bool {
    let line = line.trim();
    line == expected
        || line
            .strip_suffix(" ***")
            .is_some_and(|line| line == expected)
}

fn is_unified_hunk_range(header: &str) -> bool {
    header.starts_with('-') && header.contains("@@")
}

fn find_anchor_line(lines: &[&str], header: &str, search_cursor: usize) -> Option<usize> {
    let anchor = header.trim();
    if anchor.is_empty() || is_unified_hunk_range(anchor) {
        return None;
    }
    let anchor_norm = matching::normalize_unicode(anchor);

    let matches_line = |line: &str| {
        let trimmed = line.trim();
        trimmed == anchor
            || trimmed.contains(anchor)
            || matching::normalize_unicode(trimmed) == anchor_norm
    };

    for (idx, line) in lines.iter().enumerate().skip(search_cursor) {
        if matches_line(line) {
            return Some(idx);
        }
    }
    for (idx, line) in lines
        .iter()
        .enumerate()
        .take(search_cursor.min(lines.len()))
    {
        if matches_line(line) {
            return Some(idx);
        }
    }
    None
}

async fn stage_update(
    path: &str,
    move_to: Option<&str>,
    chunks: &[Chunk],
    ctx: &ToolContext,
    virtual_contents: &mut HashMap<PathBuf, String>,
    staged_created: &mut HashSet<PathBuf>,
    staged_deleted: &mut HashSet<PathBuf>,
) -> Result<StagedOp, String> {
    let resolved = ctx
        .sandboxed_resolve(path)
        .map_err(|e| format!("Path error: {}", e))?;

    let (resolved, content) = if let Some(staged_content) = virtual_contents.get(&resolved) {
        (resolved, staged_content.clone())
    } else if staged_deleted.contains(&resolved) {
        return Err("File was already deleted earlier in this patch".to_string());
    } else {
        let resolved = ctx
            .require_file_observation(&resolved)
            .map_err(|e| format!("Read-before-patch error: {}", e))?;
        if let Some(staged_content) = virtual_contents.get(&resolved) {
            (resolved, staged_content.clone())
        } else {
            let disk_content = fs::read_to_string(&resolved)
                .await
                .map_err(|e| format!("Failed to read: {}", e))?;
            (resolved, disk_content)
        }
    };

    let move_target = if let Some(dest) = move_to {
        let dest_resolved = ctx
            .sandboxed_resolve_new_path(dest)
            .map_err(|e| format!("Move target path error: {}", e))?;
        let dest_exists_in_state = (dest_resolved.exists()
            && !staged_deleted.contains(&dest_resolved))
            || staged_created.contains(&dest_resolved);
        if dest_resolved != resolved && dest_exists_in_state {
            return Err(format!("Move target '{}' already exists", dest));
        }
        Some((dest.to_string(), dest_resolved))
    } else {
        None
    };

    let final_content = if chunks.is_empty() {
        content.clone()
    } else {
        apply_chunks_to_content(&content, chunks)?
    };

    if final_content == content && move_target.is_none() {
        return Err("Patch produced no file changes".to_string());
    }

    if let Some((_, ref dest_resolved)) = move_target {
        virtual_contents.remove(&resolved);
        staged_deleted.insert(resolved.clone());
        staged_deleted.remove(dest_resolved);
        staged_created.insert(dest_resolved.clone());
        virtual_contents.insert(dest_resolved.clone(), final_content.clone());
    } else {
        virtual_contents.insert(resolved.clone(), final_content.clone());
    }

    Ok(StagedOp::Update {
        display_path: path.to_string(),
        resolved,
        move_to: move_target,
        content: final_content,
    })
}

fn apply_chunks_to_content(content: &str, chunks: &[Chunk]) -> Result<String, String> {
    let line_ending = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let had_trailing_newline = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut search_cursor = 0usize;

    for chunk in chunks {
        let mut seek_pattern: Vec<String> = Vec::new();
        let mut new_lines: Vec<String> = Vec::new();
        for cl in &chunk.context {
            match cl {
                ChunkLine::Context(s) => {
                    seek_pattern.push(s.clone());
                    new_lines.push(s.clone());
                }
                ChunkLine::Remove(s) => {
                    seek_pattern.push(s.clone());
                }
                ChunkLine::Add(s) => {
                    new_lines.push(s.clone());
                }
            }
        }

        let line_refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let anchor_start = chunk
            .header
            .as_deref()
            .and_then(|h| find_anchor_line(&line_refs, h, search_cursor));

        if seek_pattern.is_empty() {
            if new_lines.is_empty() {
                continue;
            }
            let insert_at = if let Some(anchor_idx) = anchor_start {
                (anchor_idx + 1).min(lines.len())
            } else if chunk.is_eof || lines.is_empty() {
                lines.len()
            } else {
                search_cursor.min(lines.len())
            };
            search_cursor = insert_at;
            replacements.push((insert_at, insert_at, new_lines));
            continue;
        }

        let pattern_refs: Vec<&str> = seek_pattern.iter().map(|s| s.as_str()).collect();
        let effective_start = anchor_start.unwrap_or(search_cursor);

        let start =
            matching::seek_sequence(&line_refs, &pattern_refs, effective_start, chunk.is_eof)
                .ok_or_else(|| {
                    format!(
                        "Could not find matching location for chunk starting with: {:?}",
                        seek_pattern.first().unwrap_or(&String::new())
                    )
                })?;

        let end = start + seek_pattern.len();
        search_cursor = end;
        replacements.push((start, end, new_lines));
    }

    // Reject overlapping hunks instead of corrupting the file during splice.
    replacements.sort_by_key(|(start, end, _)| (*start, *end));
    for window in replacements.windows(2) {
        let (prev_start, prev_end, _) = &window[0];
        let (next_start, next_end, _) = &window[1];
        if *prev_end > *next_start
            || (*prev_start == *next_start && *prev_end == *next_end && *prev_start < *prev_end)
        {
            return Err(format!(
                "Overlapping patch hunks detected (lines {prev_start}..{prev_end} and {next_start}..{next_end})"
            ));
        }
    }

    // Apply in reverse order so earlier indices stay valid.
    for (start, end, new_lines) in replacements.into_iter().rev() {
        let end = end.min(lines.len());
        lines.splice(start..end, new_lines);
    }

    let mut final_content = lines.join(line_ending);
    if had_trailing_newline && !final_content.is_empty() && !final_content.ends_with(line_ending) {
        final_content.push_str(line_ending);
    }
    Ok(final_content)
}

async fn stage_add(
    path: &str,
    content: &str,
    ctx: &ToolContext,
    virtual_contents: &mut HashMap<PathBuf, String>,
    staged_created: &mut HashSet<PathBuf>,
    staged_deleted: &mut HashSet<PathBuf>,
) -> Result<StagedOp, String> {
    let resolved = ctx
        .sandboxed_resolve_new_path(path)
        .map_err(|e| format!("Path error: {}", e))?;

    let exists_now = (resolved.exists() && !staged_deleted.contains(&resolved))
        || staged_created.contains(&resolved);
    if exists_now {
        return Err(
            "Add File target already exists; read it and use Update File to modify it".to_string(),
        );
    }

    staged_deleted.remove(&resolved);
    staged_created.insert(resolved.clone());
    virtual_contents.insert(resolved.clone(), content.to_string());

    Ok(StagedOp::Add {
        display_path: path.to_string(),
        resolved,
        content: content.to_string(),
    })
}

async fn stage_delete(
    path: &str,
    ctx: &ToolContext,
    virtual_contents: &mut HashMap<PathBuf, String>,
    staged_created: &mut HashSet<PathBuf>,
    staged_deleted: &mut HashSet<PathBuf>,
) -> Result<StagedOp, String> {
    let resolved = ctx
        .sandboxed_resolve(path)
        .map_err(|e| format!("Path error: {}", e))?;

    let resolved = if staged_created.contains(&resolved) {
        resolved
    } else if staged_deleted.contains(&resolved) {
        return Err("File was already deleted earlier in this patch".to_string());
    } else {
        ctx.require_file_observation(&resolved)
            .map_err(|e| format!("Read-before-patch error: {}", e))?
    };

    virtual_contents.remove(&resolved);
    staged_created.remove(&resolved);
    staged_deleted.insert(resolved.clone());

    Ok(StagedOp::Delete {
        display_path: path.to_string(),
        resolved,
    })
}

async fn commit_update(
    resolved: PathBuf,
    move_to: Option<(String, PathBuf)>,
    content: &str,
    ctx: &ToolContext,
) -> Result<(PathBuf, Option<String>), String> {
    if let Some((dest_display, dest_resolved)) = move_to {
        if let Some(parent) = dest_resolved.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("Failed to create destination directories: {}", e))?;
        }
        fs::write(&dest_resolved, content)
            .await
            .map_err(|e| format!("Failed to write moved file: {}", e))?;
        if dest_resolved != resolved {
            fs::remove_file(&resolved)
                .await
                .map_err(|e| format!("Failed to remove original moved file: {}", e))?;
            ctx.forget_file_observation(&resolved);
        }
        if let Err(error) = ctx.record_file_mutation(&dest_resolved) {
            tracing::warn!(
                path = %dest_resolved.display(),
                error,
                "Moved file but could not record its observation"
            );
        }
        return Ok((dest_resolved, Some(dest_display)));
    }

    fs::write(&resolved, content)
        .await
        .map_err(|e| format!("Failed to write: {}", e))?;
    if let Err(error) = ctx.record_file_mutation(&resolved) {
        tracing::warn!(
            path = %resolved.display(),
            error,
            "Updated file but could not record its observation"
        );
    }
    Ok((resolved, None))
}

async fn commit_add(
    resolved: PathBuf,
    content: &str,
    ctx: &ToolContext,
) -> Result<PathBuf, String> {
    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Failed to create directories: {}", e))?;
    }

    fs::write(&resolved, content)
        .await
        .map_err(|e| format!("Failed to write new file: {}", e))?;
    if let Err(error) = ctx.record_file_mutation(&resolved) {
        tracing::warn!(
            path = %resolved.display(),
            error,
            "Added file but could not record its observation"
        );
    }

    Ok(resolved)
}

async fn commit_delete(resolved: PathBuf, ctx: &ToolContext) -> Result<PathBuf, String> {
    fs::remove_file(&resolved)
        .await
        .map_err(|e| format!("Failed to delete: {}", e))?;
    ctx.forget_file_observation(&resolved);

    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update_patch(path: &std::path::Path) -> String {
        format!(
            "*** Begin Patch\n*** Update File: {}\n-old\n+new\n*** End Patch",
            path.display()
        )
    }

    fn delete_patch(path: &std::path::Path) -> String {
        format!(
            "*** Begin Patch\n*** Delete File: {}\n*** End Patch",
            path.display()
        )
    }

    fn add_patch(path: &std::path::Path) -> String {
        format!(
            "*** Begin Patch\n*** Add File: {}\n+created\n*** End Patch",
            path.display()
        )
    }

    #[tokio::test]
    async fn update_file_requires_prior_observation() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("sample.txt");
        fs::write(&file_path, "old\n")
            .await
            .expect("test file should write");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ApplyPatchTool
            .execute(json!({ "patch": update_patch(&file_path) }), &ctx)
            .await;

        assert!(result.is_error);
        assert!(result.output.contains("Read-before-patch error"));
        let content = fs::read_to_string(&file_path)
            .await
            .expect("file should remain readable");
        assert_eq!(content, "old\n");
    }

    #[tokio::test]
    async fn update_file_succeeds_after_prior_observation() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("sample.txt");
        fs::write(&file_path, "old\n")
            .await
            .expect("test file should write");
        let canonical = file_path
            .canonicalize()
            .expect("test file should canonicalize");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(canonical);

        let result = ApplyPatchTool
            .execute(json!({ "patch": update_patch(&file_path) }), &ctx)
            .await;

        assert!(
            !result.is_error,
            "unexpected patch error: {}",
            result.output
        );
        let content = fs::read_to_string(&file_path)
            .await
            .expect("updated file should read");
        assert_eq!(content, "new\n");
    }

    #[tokio::test]
    async fn add_then_update_needs_no_redundant_read() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("sample.txt");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let added = ApplyPatchTool
            .execute(json!({ "patch": add_patch(&file_path) }), &ctx)
            .await;
        assert!(!added.is_error, "unexpected add error: {}", added.output);

        let updated = ApplyPatchTool
            .execute(
                json!({
                    "patch": format!(
                        "*** Begin Patch\n*** Update File: {}\n-created\n+updated\n*** End Patch",
                        file_path.display()
                    )
                }),
                &ctx,
            )
            .await;

        assert!(
            !updated.is_error,
            "unexpected update error: {}",
            updated.output
        );
        assert_eq!(
            fs::read_to_string(&file_path)
                .await
                .expect("updated file should read"),
            "updated"
        );
    }

    #[tokio::test]
    async fn delete_file_requires_prior_observation() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("delete.txt");
        fs::write(&file_path, "remove me\n")
            .await
            .expect("test file should write");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ApplyPatchTool
            .execute(json!({ "patch": delete_patch(&file_path) }), &ctx)
            .await;

        assert!(result.is_error);
        assert!(file_path.exists());
    }

    #[tokio::test]
    async fn delete_invalidates_observation_for_a_recreated_path() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("delete.txt");
        fs::write(&file_path, "old\n")
            .await
            .expect("test file should write");
        let canonical = file_path
            .canonicalize()
            .expect("test file should canonicalize");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(canonical.clone());

        let deleted = ApplyPatchTool
            .execute(json!({ "patch": delete_patch(&file_path) }), &ctx)
            .await;
        assert!(
            !deleted.is_error,
            "unexpected delete error: {}",
            deleted.output
        );
        assert!(!ctx.has_file_observation(&canonical));

        fs::write(&file_path, "old\n")
            .await
            .expect("external recreation should write");
        let update = ApplyPatchTool
            .execute(json!({ "patch": update_patch(&file_path) }), &ctx)
            .await;

        assert!(update.is_error);
        assert!(update.output.contains("Read-before-patch error"));
    }

    #[tokio::test]
    async fn add_file_rejects_existing_target_without_overwrite() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("existing.txt");
        fs::write(&file_path, "existing\n")
            .await
            .expect("test file should write");
        let canonical = file_path
            .canonicalize()
            .expect("test file should canonicalize");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(canonical);

        let result = ApplyPatchTool
            .execute(json!({ "patch": add_patch(&file_path) }), &ctx)
            .await;

        assert!(result.is_error);
        assert!(result.output.contains("Add File target already exists"));
        let content = fs::read_to_string(&file_path)
            .await
            .expect("existing file should read");
        assert_eq!(content, "existing\n");
    }

    #[test]
    fn parser_normalizes_duplicated_envelope_markers() {
        let provider_variant =
            "*** Begin Patch ***\n*** Add File: sample.txt\n+hello\n*** End Patch ***";
        assert!(parse_patch(provider_variant).is_ok());
    }

    #[test]
    fn parser_rejects_unrelated_envelope_text() {
        let malformed = "BEGIN PATCH\n*** Add File: sample.txt\n+hello\nEND PATCH";
        assert!(parse_patch(malformed).is_err());
    }

    #[test]
    fn parser_rejects_context_only_update_as_a_false_success() {
        let no_op = "*** Begin Patch\n*** Update File: sample.txt\n unchanged\n*** End Patch";
        assert!(parse_patch(no_op).is_err());
    }

    #[test]
    fn parser_preserves_every_line_in_a_multiline_update() {
        let patch = "*** Begin Patch\n*** Update File: sample.txt\n-old one\n-old two\n+new one\n+new two\n*** End Patch";
        let ops = parse_patch(patch).expect("valid patch should parse");
        let PatchOp::Update { chunks, .. } = &ops[0] else {
            panic!("expected update operation");
        };
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].context.len(), 4);
    }

    #[tokio::test]
    async fn multi_file_patch_is_atomic_when_second_file_fails() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let first = temp_dir.path().join("first.txt");
        let second = temp_dir.path().join("second.txt");
        fs::write(&first, "alpha\n").await.unwrap();
        fs::write(&second, "beta\n").await.unwrap();
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(first.canonicalize().unwrap());
        ctx.record_file_observation(second.canonicalize().unwrap());

        let patch = format!(
            "*** Begin Patch\n*** Update File: {}\n-alpha\n+ALPHA\n*** Update File: {}\n-missing_line\n+BETA\n*** End Patch",
            first.display(),
            second.display()
        );
        let result = ApplyPatchTool
            .execute(json!({ "patch": patch }), &ctx)
            .await;

        assert!(result.is_error);
        let parsed: Value = serde_json::from_str(&result.output).unwrap();
        assert_eq!(parsed["error"]["code"], "patch_validation_failed");
        assert_eq!(parsed["changed"], json!(false));
        assert_eq!(fs::read_to_string(&first).await.unwrap(), "alpha\n");
        assert_eq!(fs::read_to_string(&second).await.unwrap(), "beta\n");
    }

    #[tokio::test]
    async fn update_file_supports_move_to_and_updates_observations() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let src = temp_dir.path().join("old_name.txt");
        let dst = temp_dir.path().join("nested/new_name.txt");
        fs::write(&src, "hello\nworld\n").await.unwrap();
        let src_canonical = src.canonicalize().unwrap();
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(src_canonical.clone());

        let patch = format!(
            "*** Begin Patch\n*** Update File: {}\n*** Move to: {}\n hello\n-world\n+mitsuro\n*** End Patch",
            src.display(),
            dst.display()
        );
        let result = ApplyPatchTool
            .execute(json!({ "patch": patch }), &ctx)
            .await;

        assert!(!result.is_error, "unexpected move error: {}", result.output);
        assert!(!src.exists());
        assert_eq!(fs::read_to_string(&dst).await.unwrap(), "hello\nmitsuro\n");
        assert!(!ctx.has_file_observation(&src_canonical));
        assert!(ctx.has_file_observation(&dst.canonicalize().unwrap()));
    }

    #[tokio::test]
    async fn end_of_file_marker_and_context_header_anchor_ambiguous_hunks() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file = temp_dir.path().join("anchors.rs");
        fs::write(
            &file,
            "fn first() {\n    let x = 1;\n}\n\nfn second() {\n    let x = 1;\n}\n\n// tail\nlet end = 0;\n",
        )
        .await
        .unwrap();
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(file.canonicalize().unwrap());

        let patch = format!(
            "*** Begin Patch ***\n*** Update File: {} ***\n@@ fn second()\n-    let x = 1;\n+    let x = 2;\n@@\n-let end = 0;\n+let end = 9;\n*** End of File\n*** End Patch ***",
            file.display()
        );
        let result = ApplyPatchTool
            .execute(json!({ "patch": patch }), &ctx)
            .await;

        assert!(
            !result.is_error,
            "unexpected anchor error: {}",
            result.output
        );
        let updated = fs::read_to_string(&file).await.unwrap();
        assert_eq!(
            updated,
            "fn first() {\n    let x = 1;\n}\n\nfn second() {\n    let x = 2;\n}\n\n// tail\nlet end = 9;\n"
        );
    }

    #[tokio::test]
    async fn pure_addition_hunk_and_crlf_line_endings_work() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let empty = temp_dir.path().join("empty.txt");
        let crlf = temp_dir.path().join("win.txt");
        fs::write(&empty, "").await.unwrap();
        fs::write(&crlf, "one\r\ntwo\r\n").await.unwrap();
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };
        ctx.record_file_observation(empty.canonicalize().unwrap());
        ctx.record_file_observation(crlf.canonicalize().unwrap());

        let patch = format!(
            "*** Begin Patch\n*** Update File: {}\n+first line\n*** Update File: {}\n one\n-two\n+TWO\n*** End Patch",
            empty.display(),
            crlf.display()
        );
        let result = ApplyPatchTool
            .execute(json!({ "patch": patch }), &ctx)
            .await;

        assert!(
            !result.is_error,
            "unexpected patch error: {}",
            result.output
        );
        assert_eq!(fs::read_to_string(&empty).await.unwrap(), "first line");
        assert_eq!(fs::read_to_string(&crlf).await.unwrap(), "one\r\nTWO\r\n");
    }
}
