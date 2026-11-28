//! Threads tool — FTS5 cross-thread search, thread listing, and bounded thread recall.
//!
//! Combines Amp's `find_thread` / `read_thread` and Hermes's `session_search`
//! into one sharp read-only tool backed directly by SQLite `messages_fts`.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::storage::{
    search_threads_fts, Database, MessageStore, SessionManager, ThreadSearchQuery,
};
use crate::tools::parse_params;
use crate::tools::registry::{Tool, ToolContext, ToolResult};

pub struct ThreadsTool;

const DEFAULT_SEARCH_LIMIT: usize = 12;
const MAX_SEARCH_LIMIT: usize = 50;
const DEFAULT_LIST_LIMIT: usize = 25;
const MAX_LIST_LIMIT: usize = 100;
const DEFAULT_READ_LIMIT: usize = 20;
const MAX_READ_LIMIT: usize = 60;
const MAX_MESSAGE_PREVIEW_CHARS: usize = 2_000;

#[derive(Deserialize)]
struct Params {
    action: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    project_dir: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
}

#[async_trait]
impl Tool for ThreadsTool {
    fn name(&self) -> &str {
        "threads"
    }

    fn description(&self) -> &str {
        "Search past conversations with FTS5 full-text recall (`search`), list recent threads (`list`), or read bounded messages from another owned thread (`read`)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["search", "list", "read"],
                    "description": "Operation: 'search' (FTS5 across threads), 'list' (recent threads), or 'read' (messages in a thread)"
                },
                "query": {
                    "type": "string",
                    "description": "Keywords to search across past thread messages (required for action='search')"
                },
                "session_id": {
                    "type": "string",
                    "description": "Thread/session ID (required for action='read'; optional filter for 'search')"
                },
                "project_id": {
                    "type": "string",
                    "description": "Optional project ID filter for action='search'"
                },
                "project_dir": {
                    "type": "string",
                    "description": "Optional working/project directory filter for 'search' or 'list'"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 100,
                    "description": "Maximum results/messages to return"
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Optional message offset for action='read'"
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
        let Some(db_path) = ctx.db_path.as_deref() else {
            return ToolResult::error("threads tool requires database access");
        };
        let db = match Database::new(db_path) {
            Ok(db) => db,
            Err(err) => return ToolResult::error(format!("failed to open database: {err}")),
        };
        let owner = ctx.user_id.as_deref();

        match params.action.as_str() {
            "search" => {
                let Some(query) = params
                    .query
                    .as_deref()
                    .map(str::trim)
                    .filter(|q| !q.is_empty())
                else {
                    return ToolResult::invalid_parameters("'search' requires non-empty query");
                };
                let limit = params
                    .limit
                    .unwrap_or(DEFAULT_SEARCH_LIMIT)
                    .clamp(1, MAX_SEARCH_LIMIT);
                match search_threads_fts(
                    &db,
                    &ThreadSearchQuery {
                        query,
                        owner_user_id: owner,
                        project_id: params
                            .project_id
                            .as_deref()
                            .filter(|s| !s.trim().is_empty()),
                        project_dir: params
                            .project_dir
                            .as_deref()
                            .filter(|s| !s.trim().is_empty()),
                        session_id: params
                            .session_id
                            .as_deref()
                            .filter(|s| !s.trim().is_empty()),
                        limit,
                    },
                ) {
                    Ok(hits) => ToolResult::success_data(json!({
                        "query": query,
                        "hits": hits,
                        "count": hits.len(),
                    })),
                    Err(err) => ToolResult::error(format!("thread search failed: {err}")),
                }
            }
            "list" => {
                let limit = params
                    .limit
                    .unwrap_or(DEFAULT_LIST_LIMIT)
                    .clamp(1, MAX_LIST_LIMIT);
                let manager = SessionManager::new(db);
                let dir_filter = params
                    .project_dir
                    .as_deref()
                    .filter(|s| !s.trim().is_empty());
                let sessions = match manager.list_sessions_for_user(dir_filter, owner) {
                    Ok(list) => list,
                    Err(err) => return ToolResult::error(format!("failed to list threads: {err}")),
                };
                let threads: Vec<Value> = sessions
                    .into_iter()
                    .filter(|s| s.user_id.as_deref() == owner)
                    .take(limit)
                    .map(|s| {
                        json!({
                            "session_id": s.id,
                            "title": s.title,
                            "agent_state": s.agent_state,
                            "working_dir": s.working_dir,
                            "project_dir": s.project_dir,
                            "parent_session_id": s.parent_session_id,
                            "updated_at": s.updated_at.to_rfc3339(),
                        })
                    })
                    .collect();
                ToolResult::success_data(json!({
                    "threads": threads,
                    "count": threads.len(),
                }))
            }
            "read" => {
                let Some(session_id) = params
                    .session_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return ToolResult::invalid_parameters("'read' requires session_id");
                };
                let manager = SessionManager::new(db);
                let session = match manager.get_session(session_id) {
                    Ok(Some(s)) if s.user_id.as_deref() == owner => s,
                    Ok(_) => {
                        return ToolResult::error_with_code(
                            "thread_not_found",
                            format!("Thread '{session_id}' not found"),
                        )
                    }
                    Err(err) => return ToolResult::error(format!("failed to load thread: {err}")),
                };
                let total = MessageStore::new(manager.db())
                    .get_message_count(session_id)
                    .unwrap_or(0);
                let limit = params
                    .limit
                    .unwrap_or(DEFAULT_READ_LIMIT)
                    .clamp(1, MAX_READ_LIMIT);
                let offset = params.offset.unwrap_or_else(|| total.saturating_sub(limit));
                let raw_messages = match MessageStore::new(manager.db())
                    .load_session_messages_paginated(session_id, offset, Some(limit))
                {
                    Ok(msgs) => msgs,
                    Err(err) => {
                        return ToolResult::error(format!("failed to read thread messages: {err}"))
                    }
                };
                let messages: Vec<Value> = raw_messages
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (role, content))| {
                        json!({
                            "index": offset + idx,
                            "role": role,
                            "text": compact_message_text(&content),
                        })
                    })
                    .collect();
                ToolResult::success_data(json!({
                    "session_id": session.id,
                    "title": session.title,
                    "project_dir": session.project_dir,
                    "total_messages": total,
                    "offset": offset,
                    "returned": messages.len(),
                    "messages": messages,
                }))
            }
            other => ToolResult::invalid_parameters(format!(
                "Unknown action '{other}'. Expected: search, list, read"
            )),
        }
    }
}

fn compact_message_text(content_json: &str) -> String {
    let extracted = match serde_json::from_str::<Value>(content_json) {
        Ok(Value::String(s)) => s,
        Ok(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| {
                let obj = block.as_object()?;
                match obj.get("type").and_then(Value::as_str) {
                    Some("text") => obj
                        .get("text")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    Some("tool_use") => obj
                        .get("name")
                        .and_then(Value::as_str)
                        .map(|n| format!("[tool:{n}]")),
                    Some("tool_result") => Some("[tool_result]".to_string()),
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => content_json.to_string(),
    };
    let mut chars = extracted.chars();
    let preview: String = chars.by_ref().take(MAX_MESSAGE_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}… [truncated]")
    } else {
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::ThreadsTool;
    use crate::storage::{Database, MessageStore, SessionManager};
    use crate::tools::registry::{Tool, ToolContext};
    use serde_json::{json, Value};
    use tempfile::TempDir;

    #[tokio::test]
    async fn threads_tool_searches_lists_and_reads_owned_threads() {
        let temp = TempDir::new().expect("temp");
        let db_path = temp.path().join("threads.db");
        let manager = SessionManager::new(Database::new(&db_path).expect("db"));
        let sid = manager
            .create_session("Rune SDF Shader", None, Some("/work/mitsuro"))
            .expect("session");
        MessageStore::new(manager.db())
            .save_message(
                &sid,
                "user",
                &json!([{"type": "text", "text": "Tune specular fresnel falloff on Liquid Glass"}])
                    .to_string(),
            )
            .expect("save msg");

        let ctx = ToolContext {
            working_dir: temp.path().to_path_buf(),
            db_path: Some(db_path),
            ..Default::default()
        };

        let search = ThreadsTool
            .execute(
                json!({"action": "search", "query": "fresnel falloff"}),
                &ctx,
            )
            .await;
        assert!(!search.is_error, "{}", search.output);
        let search_json: Value = serde_json::from_str(&search.output).unwrap();
        assert_eq!(search_json["data"]["count"], 1);
        assert_eq!(search_json["data"]["hits"][0]["session_id"], sid);

        let list = ThreadsTool.execute(json!({"action": "list"}), &ctx).await;
        assert!(!list.is_error);
        let list_json: Value = serde_json::from_str(&list.output).unwrap();
        assert_eq!(list_json["data"]["count"], 1);

        let read = ThreadsTool
            .execute(json!({"action": "read", "session_id": sid}), &ctx)
            .await;
        assert!(!read.is_error, "{}", read.output);
        let read_json: Value = serde_json::from_str(&read.output).unwrap();
        assert_eq!(read_json["data"]["returned"], 1);
        assert!(read_json["data"]["messages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("fresnel"));
    }
}
