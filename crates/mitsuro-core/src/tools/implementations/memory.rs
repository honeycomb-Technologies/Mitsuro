//! Memory tool — persistent cross-session knowledge retention.
//!
//! Lets the agent save, update, delete, and list persistent memories
//! that survive across sessions (user preferences, feedback, project
//! context, external references).

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::storage::{
    add_memory_file_entry, is_compaction_flush_memory, is_current_snapshot,
    is_current_snapshot_title, read_memory_file, refresh_current_snapshot,
    remove_memory_file_entry, replace_memory_file_text, set_memory_file_content, AgentMemory,
    Database, MemoryFileScope, MemoryStore, MemoryType,
};
use crate::tools::parse_params;
use crate::tools::registry::{Tool, ToolContext, ToolResult};

pub struct MemoryTool;

#[derive(Deserialize)]
struct Params {
    action: String,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    memory_id: Option<String>,
    #[serde(default)]
    include_content: Option<bool>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    old_text: Option<String>,
}

#[async_trait]
impl Tool for MemoryTool {
    fn name(&self) -> &str {
        "memory"
    }

    fn description(&self) -> &str {
        "Read, add, replace, remove, or compact always-loaded bounded memory files (USER.md, global MEMORY.md, project .mitsuro/MEMORY.md), and manage structured SQLite memories across sessions."
    }

    fn prompt(&self) -> Option<&str> {
        Some(
            r#"Use bounded memory files for concise durable facts that should be present on every turn:
- scope "user" (~/.mitsuro/USER.md, 1400 chars): user role, preferences, communication style, hardware/workflow rules
- scope "global" (~/.mitsuro/MEMORY.md, 2400 chars): machine-wide environment, tool paths, cross-repo conventions
- scope "project" (<project>/.mitsuro/MEMORY.md, 2400 chars): repo build/test commands, architectural traps, conventions

Memory file actions:
- "file_read": Inspect one scope ("user", "global", "project") or "all" with char budget usage
- "file_add": Append one crisp bullet to `scope` (requires scope, content)
- "file_replace": Replace `old_text` with `content` inside `scope` (requires scope, old_text, content)
- "file_remove": Remove lines matching `old_text` from `scope` (requires scope, old_text)
- "file_set": Atomically replace full `scope` file content within char budget (use to compact when nearing 85%)

Structured SQLite memory actions:
- "save": Create a new SQLite memory (requires memory_type, title, content)
- "update": Update an existing SQLite memory (requires memory_id, plus title and/or content)
- "delete": Delete a SQLite memory (requires memory_id)
- "list": List SQLite memory previews (optionally filtered by memory_type)"#,
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "file_read",
                        "file_add",
                        "file_replace",
                        "file_remove",
                        "file_set",
                        "save",
                        "update",
                        "delete",
                        "list"
                    ],
                    "description": "The operation to perform"
                },
                "scope": {
                    "type": "string",
                    "enum": ["user", "global", "project", "all"],
                    "description": "Bounded memory file scope for file_* actions"
                },
                "old_text": {
                    "type": "string",
                    "description": "Target substring for file_replace or line filter for file_remove"
                },
                "memory_type": {
                    "type": "string",
                    "enum": ["user", "feedback", "project", "reference"],
                    "description": "Category of SQLite memory (required for save, optional filter for list)"
                },
                "title": {
                    "type": "string",
                    "description": "Short label for SQLite memory (required for save, optional for update)"
                },
                "content": {
                    "type": "string",
                    "description": "Memory content (entry/replacement/full text for file_* or SQLite save/update)"
                },
                "memory_id": {
                    "type": "string",
                    "description": "SQLite memory ID (required for update and delete)"
                },
                "include_content": {
                    "type": "boolean",
                    "description": "For list only: include full memory content."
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

        // Bounded Hermes memory files work even without a SQLite db handle.
        if params.action.starts_with("file_") {
            return execute_memory_file_action(&params, ctx);
        }

        let Some(db_path) = ctx.db_path.as_deref() else {
            return ToolResult::error("memory tool requires database access");
        };

        let db = match Database::new(db_path) {
            Ok(db) => db,
            Err(err) => {
                return ToolResult::error(format!("failed to open database: {err}"));
            }
        };

        let store = MemoryStore::new(db);
        let project_dir = ctx
            .project_dir
            .as_deref()
            .map(|p| p.to_string_lossy().to_string());
        let user_id = ctx.user_id.as_deref();

        match params.action.as_str() {
            "save" => execute_save(&store, db_path, &params, project_dir.as_deref(), user_id),
            "update" => execute_update(&store, db_path, &params, user_id),
            "delete" => execute_delete(&store, db_path, &params, user_id),
            "list" => execute_list(&store, &params, project_dir.as_deref(), user_id),
            other => ToolResult::invalid_parameters(format!(
                "Unknown action '{}'. Valid actions: file_read, file_add, file_replace, file_remove, file_set, save, update, delete, list",
                other
            )),
        }
    }
}

fn execute_memory_file_action(params: &Params, ctx: &ToolContext) -> ToolResult {
    let project_dir = ctx.project_dir.as_deref();
    let is_local_owner = ctx.user_id.is_none();

    if params.action == "file_read" {
        let requested = params.scope.as_deref().unwrap_or("all");
        if requested.eq_ignore_ascii_case("all") {
            let mut files = Vec::new();
            let scopes: &[MemoryFileScope] = if is_local_owner {
                &[
                    MemoryFileScope::User,
                    MemoryFileScope::Global,
                    MemoryFileScope::Project,
                ]
            } else {
                &[MemoryFileScope::Project]
            };
            for &scope in scopes {
                if let Ok(snapshot) = read_memory_file(scope, project_dir) {
                    files.push(snapshot);
                }
            }
            return ToolResult::success_data(json!({ "files": files }));
        }
        let scope = match MemoryFileScope::parse(requested) {
            Ok(scope) => scope,
            Err(err) => return ToolResult::invalid_parameters(err.to_string()),
        };
        if !is_local_owner && !matches!(scope, MemoryFileScope::Project) {
            return ToolResult::error_with_code(
                "forbidden_scope",
                "Global/user memory files are only accessible in single-tenant local mode",
            );
        }
        return match read_memory_file(scope, project_dir) {
            Ok(snapshot) => ToolResult::success_data(json!(snapshot)),
            Err(err) => ToolResult::error(err.to_string()),
        };
    }

    let Some(scope_raw) = params.scope.as_deref() else {
        return ToolResult::invalid_parameters(format!("'{}' requires scope", params.action));
    };
    let scope = match MemoryFileScope::parse(scope_raw) {
        Ok(scope) => scope,
        Err(err) => return ToolResult::invalid_parameters(err.to_string()),
    };
    if !is_local_owner && !matches!(scope, MemoryFileScope::Project) {
        return ToolResult::error_with_code(
            "forbidden_scope",
            "Global/user memory files are only writable in single-tenant local mode",
        );
    }

    match params.action.as_str() {
        "file_add" => {
            let Some(content) = params.content.as_deref() else {
                return ToolResult::invalid_parameters("'file_add' requires content");
            };
            match add_memory_file_entry(scope, project_dir, content) {
                Ok(snapshot) => ToolResult::success_data(json!(snapshot)),
                Err(err) => ToolResult::error_with_code("memory_file_error", err.to_string()),
            }
        }
        "file_replace" => {
            let Some(old_text) = params.old_text.as_deref() else {
                return ToolResult::invalid_parameters("'file_replace' requires old_text");
            };
            let Some(content) = params.content.as_deref() else {
                return ToolResult::invalid_parameters("'file_replace' requires content");
            };
            match replace_memory_file_text(scope, project_dir, old_text, content) {
                Ok(snapshot) => ToolResult::success_data(json!(snapshot)),
                Err(err) => ToolResult::error_with_code("memory_file_error", err.to_string()),
            }
        }
        "file_remove" => {
            let Some(old_text) = params.old_text.as_deref() else {
                return ToolResult::invalid_parameters("'file_remove' requires old_text");
            };
            match remove_memory_file_entry(scope, project_dir, old_text) {
                Ok((snapshot, removed)) => ToolResult::success_data(json!({
                    "removed_lines": removed,
                    "file": snapshot,
                })),
                Err(err) => ToolResult::error_with_code("memory_file_error", err.to_string()),
            }
        }
        "file_set" => {
            let Some(content) = params.content.as_deref() else {
                return ToolResult::invalid_parameters("'file_set' requires content");
            };
            match set_memory_file_content(scope, project_dir, content) {
                Ok(snapshot) => ToolResult::success_data(json!(snapshot)),
                Err(err) => ToolResult::error_with_code("memory_file_error", err.to_string()),
            }
        }
        other => ToolResult::invalid_parameters(format!("Unknown memory file action '{other}'")),
    }
}

fn execute_save(
    store: &MemoryStore,
    db_path: &std::path::Path,
    params: &Params,
    project_dir: Option<&str>,
    user_id: Option<&str>,
) -> ToolResult {
    let Some(type_str) = params.memory_type.as_deref() else {
        return ToolResult::invalid_parameters("'save' requires memory_type");
    };
    let Ok(memory_type) = type_str.parse::<MemoryType>() else {
        return ToolResult::invalid_parameters(format!(
            "Invalid memory_type '{}'. Valid types: user, feedback, project, reference",
            type_str
        ));
    };
    let Some(title) = params.title.as_deref().filter(|t| !t.is_empty()) else {
        return ToolResult::invalid_parameters("'save' requires a non-empty title");
    };
    if is_current_snapshot_title(title) {
        return ToolResult::invalid_parameters("Current Snapshot is managed automatically");
    }
    let Some(content) = params.content.as_deref().filter(|c| !c.is_empty()) else {
        return ToolResult::invalid_parameters("'save' requires non-empty content");
    };

    let saved = store.save(memory_type, title, content, project_dir, user_id);

    match saved {
        Ok(memory) => {
            if let Err(err) = refresh_current_snapshot(db_path, project_dir, user_id) {
                return ToolResult::error(format!(
                    "memory saved but snapshot refresh failed: {err}"
                ));
            }

            ToolResult::success_data(json!({
                "id": memory.id,
                "memory_type": memory.memory_type.as_str(),
                "title": memory.title,
                "content": memory.content,
                "project_dir": memory.project_dir,
                "created_at": memory.created_at,
            }))
        }
        Err(err) => ToolResult::error(format!("failed to save memory: {err}")),
    }
}

fn execute_update(
    store: &MemoryStore,
    db_path: &std::path::Path,
    params: &Params,
    user_id: Option<&str>,
) -> ToolResult {
    let Some(id) = params.memory_id.as_deref().filter(|i| !i.is_empty()) else {
        return ToolResult::invalid_parameters("'update' requires memory_id");
    };

    let title = params.title.as_deref().filter(|t| !t.is_empty());
    let content = params.content.as_deref().filter(|c| !c.is_empty());

    if title.is_none() && content.is_none() {
        return ToolResult::invalid_parameters(
            "'update' requires at least one of title or content",
        );
    }

    let Some(existing) = store.get(id).ok().flatten() else {
        return ToolResult::error(format!(
            "failed to update memory: memory '{}' not found",
            id
        ));
    };
    if is_current_snapshot(&existing) {
        return ToolResult::invalid_parameters("Current Snapshot is managed automatically");
    }
    if !can_mutate_memory(&existing, user_id) {
        return ToolResult::error(format!(
            "failed to update memory: memory '{}' not found",
            id
        ));
    }
    if title.is_some_and(is_current_snapshot_title) {
        return ToolResult::invalid_parameters("Current Snapshot is managed automatically");
    }

    match store.update(id, title, content) {
        Ok(()) => {
            if let Err(err) = refresh_current_snapshot(
                db_path,
                existing.project_dir.as_deref(),
                existing.user_id.as_deref(),
            ) {
                return ToolResult::error(format!(
                    "memory updated but snapshot refresh failed: {err}"
                ));
            }

            ToolResult::success_data(json!({
                "id": id,
                "updated": true,
            }))
        }
        Err(err) => ToolResult::error(format!("failed to update memory: {err}")),
    }
}

fn execute_delete(
    store: &MemoryStore,
    db_path: &std::path::Path,
    params: &Params,
    user_id: Option<&str>,
) -> ToolResult {
    let Some(id) = params.memory_id.as_deref().filter(|i| !i.is_empty()) else {
        return ToolResult::invalid_parameters("'delete' requires memory_id");
    };

    let Some(existing) = store.get(id).ok().flatten() else {
        return ToolResult::error(format!(
            "failed to delete memory: memory '{}' not found",
            id
        ));
    };
    if is_current_snapshot(&existing) {
        return ToolResult::invalid_parameters("Current Snapshot is managed automatically");
    }
    if !can_mutate_memory(&existing, user_id) {
        return ToolResult::error(format!(
            "failed to delete memory: memory '{}' not found",
            id
        ));
    }

    match store.delete(id) {
        Ok(()) => {
            if let Err(err) = refresh_current_snapshot(
                db_path,
                existing.project_dir.as_deref(),
                existing.user_id.as_deref(),
            ) {
                return ToolResult::error(format!(
                    "memory deleted but snapshot refresh failed: {err}"
                ));
            }

            ToolResult::success_data(json!({
                "id": id,
                "deleted": true,
            }))
        }
        Err(err) => ToolResult::error(format!("failed to delete memory: {err}")),
    }
}

fn can_mutate_memory(memory: &crate::storage::AgentMemory, user_id: Option<&str>) -> bool {
    let owner_matches = match user_id {
        Some(uid) => memory.user_id.as_deref() == Some(uid),
        None => memory.user_id.is_none(),
    };
    owner_matches && MemoryStore::visible_to_standard_reader(memory)
}

const MEMORY_LIST_PREVIEW_CHARS: usize = 280;

fn execute_list(
    store: &MemoryStore,
    params: &Params,
    project_dir: Option<&str>,
    user_id: Option<&str>,
) -> ToolResult {
    let type_filter = if let Some(type_str) = params.memory_type.as_deref() {
        match type_str.parse::<MemoryType>() {
            Ok(memory_type) => Some(memory_type),
            Err(_) => {
                return ToolResult::invalid_parameters(format!(
                    "Invalid memory_type '{}'. Valid types: user, feedback, project, reference",
                    type_str
                ))
            }
        }
    } else {
        None
    };
    let mut memories = store.list_for_standard_reader(project_dir, user_id);
    if let Some(memory_type) = type_filter {
        memories.retain(|memory| memory.memory_type == memory_type);
    }

    let include_content = params.include_content.unwrap_or(false);
    let entries: Vec<Value> = memories
        .iter()
        .filter(|memory| !is_current_snapshot(memory))
        .filter(|memory| !is_compaction_flush_memory(memory))
        .map(|memory| memory_list_entry(memory, include_content))
        .collect();

    ToolResult::success_data(json!({
        "count": entries.len(),
        "memories": entries,
        "content_included": include_content,
    }))
}

fn memory_list_entry(memory: &AgentMemory, include_content: bool) -> Value {
    let compact = memory
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let content_chars = compact.chars().count();
    let preview = truncate_preview(&compact, MEMORY_LIST_PREVIEW_CHARS);
    let truncated = content_chars > MEMORY_LIST_PREVIEW_CHARS;

    let mut entry = json!({
        "id": memory.id,
        "memory_type": memory.memory_type.as_str(),
        "title": memory.title,
        "content_preview": preview,
        "content_chars": content_chars,
        "truncated": truncated,
        "project_dir": memory.project_dir,
        "updated_at": memory.updated_at,
    });

    if include_content {
        entry["content"] = json!(memory.content);
    }

    entry
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut truncated = text.chars().take(max_chars).collect::<String>();
    truncated.push_str("...");
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::registry::ToolContext;
    use tempfile::TempDir;

    fn test_ctx() -> (ToolContext, TempDir) {
        let temp_dir = TempDir::new().expect("temp dir");
        let db_path = temp_dir.path().join("mitsuro.db");
        // Ensure database exists with schema
        let _ = Database::new(&db_path).expect("database");
        let ctx = ToolContext {
            db_path: Some(db_path),
            ..Default::default()
        };
        (ctx, temp_dir)
    }

    #[tokio::test]
    async fn save_and_list_round_trip() {
        let (ctx, _tmp) = test_ctx();

        let save_result = MemoryTool
            .execute(
                json!({
                    "action": "save",
                    "memory_type": "user",
                    "title": "Preferred language",
                    "content": "Rust"
                }),
                &ctx,
            )
            .await;
        assert!(!save_result.is_error, "save failed: {}", save_result.output);

        let list_result = MemoryTool.execute(json!({ "action": "list" }), &ctx).await;
        assert!(!list_result.is_error);
        let parsed: Value = serde_json::from_str(&list_result.output).unwrap();
        assert_eq!(parsed["data"]["count"], 1);
        assert_eq!(parsed["data"]["memories"][0]["title"], "Preferred language");
    }

    #[tokio::test]
    async fn save_requires_type_title_content() {
        let (ctx, _tmp) = test_ctx();

        let result = MemoryTool
            .execute(
                json!({ "action": "save", "title": "X", "content": "Y" }),
                &ctx,
            )
            .await;
        assert!(result.is_error);

        let result = MemoryTool
            .execute(
                json!({ "action": "save", "memory_type": "user", "content": "Y" }),
                &ctx,
            )
            .await;
        assert!(result.is_error);

        let result = MemoryTool
            .execute(
                json!({ "action": "save", "memory_type": "user", "title": "X" }),
                &ctx,
            )
            .await;
        assert!(result.is_error);
    }

    #[tokio::test]
    async fn update_and_delete() {
        let (ctx, _tmp) = test_ctx();

        let save_result = MemoryTool
            .execute(
                json!({
                    "action": "save",
                    "memory_type": "feedback",
                    "title": "Testing",
                    "content": "Use mocks"
                }),
                &ctx,
            )
            .await;
        let parsed: Value = serde_json::from_str(&save_result.output).unwrap();
        let id = parsed["data"]["id"].as_str().unwrap().to_string();

        let update_result = MemoryTool
            .execute(
                json!({
                    "action": "update",
                    "memory_id": id,
                    "content": "Use integration tests instead of mocks"
                }),
                &ctx,
            )
            .await;
        assert!(!update_result.is_error);

        let delete_result = MemoryTool
            .execute(json!({ "action": "delete", "memory_id": id }), &ctx)
            .await;
        assert!(!delete_result.is_error);

        let list_result = MemoryTool.execute(json!({ "action": "list" }), &ctx).await;
        let parsed: Value = serde_json::from_str(&list_result.output).unwrap();
        assert_eq!(parsed["data"]["count"], 0);
    }

    #[tokio::test]
    async fn update_and_delete_require_matching_user_scope() {
        let (mut alice_ctx, _tmp) = test_ctx();
        let db_path = alice_ctx.db_path.clone();
        alice_ctx.user_id = Some("alice".to_string());
        let bob_ctx = ToolContext {
            db_path,
            user_id: Some("bob".to_string()),
            ..Default::default()
        };

        let save_result = MemoryTool
            .execute(
                json!({
                    "action": "save",
                    "memory_type": "feedback",
                    "title": "Private",
                    "content": "Alice only"
                }),
                &alice_ctx,
            )
            .await;
        let parsed: Value = serde_json::from_str(&save_result.output).unwrap();
        let id = parsed["data"]["id"].as_str().unwrap().to_string();

        let update_result = MemoryTool
            .execute(
                json!({
                    "action": "update",
                    "memory_id": id,
                    "content": "Bob cannot change this"
                }),
                &bob_ctx,
            )
            .await;
        assert!(update_result.is_error);

        let delete_result = MemoryTool
            .execute(json!({ "action": "delete", "memory_id": id }), &bob_ctx)
            .await;
        assert!(delete_result.is_error);

        let list_result = MemoryTool
            .execute(json!({ "action": "list" }), &alice_ctx)
            .await;
        let parsed: Value = serde_json::from_str(&list_result.output).unwrap();
        assert_eq!(parsed["data"]["count"], 1);
        assert_eq!(
            parsed["data"]["memories"][0]["content_preview"],
            "Alice only"
        );
        assert!(parsed["data"]["memories"][0].get("content").is_none());
    }

    #[tokio::test]
    async fn list_returns_previews_by_default_and_full_content_on_request() {
        let (ctx, _tmp) = test_ctx();
        let long_content = "alpha ".repeat(120);
        let save_result = MemoryTool
            .execute(
                json!({
                    "action": "save",
                    "memory_type": "project",
                    "title": "Long Architecture",
                    "content": long_content
                }),
                &ctx,
            )
            .await;
        assert!(!save_result.is_error, "save failed: {}", save_result.output);

        let list_result = MemoryTool.execute(json!({ "action": "list" }), &ctx).await;
        let parsed: Value = serde_json::from_str(&list_result.output).unwrap();
        let memory = &parsed["data"]["memories"][0];
        assert!(memory.get("content").is_none());
        assert!(memory["content_preview"].as_str().unwrap().len() < long_content.len());
        assert_eq!(memory["truncated"], true);

        let full_result = MemoryTool
            .execute(json!({ "action": "list", "include_content": true }), &ctx)
            .await;
        let parsed: Value = serde_json::from_str(&full_result.output).unwrap();
        assert_eq!(parsed["data"]["content_included"], true);
        assert_eq!(
            parsed["data"]["memories"][0]["content"].as_str(),
            Some(long_content.as_str())
        );
    }

    #[tokio::test]
    async fn list_hides_compaction_flush_memory() {
        let (ctx, _tmp) = test_ctx();
        let db_path = ctx.db_path.as_ref().expect("db path");
        let store = MemoryStore::new(Database::new(db_path).expect("database"));
        store
            .save(
                MemoryType::Project,
                &format!("{}1", crate::storage::COMPACTION_FLUSH_TITLE_PREFIX),
                "full old transcript",
                None,
                None,
            )
            .expect("flush should save");

        let list_result = MemoryTool
            .execute(json!({ "action": "list", "include_content": true }), &ctx)
            .await;
        let parsed: Value = serde_json::from_str(&list_result.output).unwrap();
        assert_eq!(parsed["data"]["count"], 0);
    }

    #[tokio::test]
    async fn list_hides_current_snapshot_memory() {
        let (ctx, _tmp) = test_ctx();
        let db_path = ctx.db_path.as_ref().expect("db path");
        let store = MemoryStore::new(Database::new(db_path).expect("database"));
        store
            .save(
                MemoryType::Project,
                crate::storage::CURRENT_SNAPSHOT_TITLE,
                "snapshot",
                None,
                None,
            )
            .expect("snapshot should save");

        let list_result = MemoryTool.execute(json!({ "action": "list" }), &ctx).await;
        let parsed: Value = serde_json::from_str(&list_result.output).unwrap();
        assert_eq!(parsed["data"]["count"], 0);
    }

    #[tokio::test]
    async fn memory_file_actions_read_add_replace_compact_and_remove() {
        let project = tempfile::tempdir().expect("project dir");
        let ctx = ToolContext {
            working_dir: project.path().to_path_buf(),
            project_dir: Some(project.path().to_path_buf()),
            ..Default::default()
        };

        let added = MemoryTool
            .execute(
                json!({
                    "action": "file_add",
                    "scope": "project",
                    "content": "Always cap cargo jobs to 4"
                }),
                &ctx,
            )
            .await;
        assert!(!added.is_error, "{}", added.output);

        let read = MemoryTool
            .execute(json!({"action": "file_read", "scope": "project"}), &ctx)
            .await;
        assert!(!read.is_error);
        assert!(read.output.contains("Always cap cargo jobs to 4"));

        let replaced = MemoryTool
            .execute(
                json!({
                    "action": "file_replace",
                    "scope": "project",
                    "old_text": "cap cargo jobs to 4",
                    "content": "pass -j 4 -- --test-threads=4"
                }),
                &ctx,
            )
            .await;
        assert!(!replaced.is_error, "{}", replaced.output);

        let compacted = MemoryTool
            .execute(
                json!({
                    "action": "file_set",
                    "scope": "project",
                    "content": "- Use -j 4"
                }),
                &ctx,
            )
            .await;
        assert!(!compacted.is_error, "{}", compacted.output);

        let removed = MemoryTool
            .execute(
                json!({
                    "action": "file_remove",
                    "scope": "project",
                    "old_text": "-j 4"
                }),
                &ctx,
            )
            .await;
        assert!(!removed.is_error, "{}", removed.output);
    }
}
