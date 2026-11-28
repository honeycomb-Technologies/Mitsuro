//! Cross-thread SQLite FTS5 indexing and ranked snippet search over `messages_fts`.

use anyhow::Result;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::storage::database::Database;

const MAX_INDEXED_MESSAGE_BYTES: usize = 32 * 1024;
const MAX_SEARCH_LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadSearchHit {
    pub message_id: i64,
    pub session_id: String,
    pub session_title: String,
    pub project_id: Option<String>,
    pub project_dir: Option<String>,
    pub role: String,
    pub snippet: String,
    pub created_at: String,
    pub rank: f64,
}

#[derive(Debug, Clone, Default)]
pub struct ThreadSearchQuery<'a> {
    pub query: &'a str,
    pub owner_user_id: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub project_dir: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub limit: usize,
}

/// Extract clean human/code searchable text from stored message content JSON,
/// excluding base64 images and JSON scaffolding so FTS5 queries stay crisp.
pub(crate) fn extract_searchable_message_text(role: &str, content_json: &str) -> Option<String> {
    if !matches!(role, "user" | "assistant") {
        return None;
    }

    let trimmed = content_json.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parts: Vec<String> = Vec::new();
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::String(text)) => push_nonempty(&mut parts, &text),
        Ok(Value::Array(items)) => {
            for item in items {
                extract_block_text(&item, &mut parts);
            }
        }
        Ok(Value::Object(map)) => {
            extract_block_text(&Value::Object(map), &mut parts);
        }
        _ => push_nonempty(&mut parts, trimmed),
    }

    if parts.is_empty() {
        return None;
    }

    let combined = parts.join("\n");
    Some(truncate_utf8_bytes(&combined, MAX_INDEXED_MESSAGE_BYTES))
}

fn extract_block_text(block: &Value, parts: &mut Vec<String>) {
    let Some(obj) = block.as_object() else {
        if let Some(s) = block.as_str() {
            push_nonempty(parts, s);
        }
        return;
    };

    let block_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    match block_type {
        "text" => {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                push_nonempty(parts, text);
            }
        }
        "tool_use" => {
            if let Some(name) = obj.get("name").and_then(Value::as_str) {
                push_nonempty(parts, name);
            }
        }
        "tool_result" => {
            if let Some(output) = obj.get("output").and_then(Value::as_str) {
                if !output.is_empty() {
                    let preview = truncate_utf8_bytes(output, 1024);
                    push_nonempty(parts, &preview);
                }
            }
        }
        // Skip binary/base64 images, documents, and raw thinking signatures
        "image" | "document" | "thinking" | "redacted_thinking" => {}
        _ => {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                push_nonempty(parts, text);
            }
        }
    }
}

fn push_nonempty(parts: &mut Vec<String>, text: &str) {
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_string()
}

/// Upsert one canonical message into `messages_fts` on an existing connection.
pub(crate) fn upsert_message_fts_on_conn(
    conn: &Connection,
    message_id: i64,
    session_id: &str,
    role: &str,
    content_json: &str,
    created_at: &str,
) -> Result<()> {
    let Some(text) = extract_searchable_message_text(role, content_json) else {
        conn.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?
            .execute([message_id])?;
        return Ok(());
    };
    // Index writes can run after the canonical commit. Check that the row
    // still exists in the same statement so a racing deletion cannot leave
    // an orphaned hit. REPLACE uses FTS5's integer rowid lookup.
    conn.prepare_cached(
        "INSERT OR REPLACE INTO messages_fts (rowid, message_id, session_id, role, content_text, created_at)
         SELECT ?1, ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM messages WHERE id=?1)",
    )?.execute(params![message_id, session_id, role, text, created_at])?;
    Ok(())
}

/// Stream source rows in primary-key order. Only the current message (not
/// the corpus or even a page of attachment-heavy messages) is materialized.
pub(crate) fn rebuild_message_fts_on_conn(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM messages_fts", [])?;
    let mut source = conn.prepare(
        "SELECT id, session_id, role, content, created_at FROM messages
         WHERE role IN ('user', 'assistant') ORDER BY id",
    )?;
    let mut rows = source.query([])?;
    while let Some(row) = rows.next()? {
        upsert_message_fts_on_conn(
            conn,
            row.get(0)?,
            row.get_ref(1)?.as_str()?,
            row.get_ref(2)?.as_str()?,
            row.get_ref(3)?.as_str()?,
            row.get_ref(4)?.as_str()?,
        )?;
    }
    Ok(())
}

/// Convert arbitrary user search prose into a safe FTS5 MATCH query.
///
/// Quotes each token as a literal term so punctuation like `-`, `:`, `*`, or
/// unbalanced quotes never trigger SQLite FTS5 syntax errors.
pub(crate) fn safe_fts_match_query(raw: &str) -> Option<String> {
    let terms: Vec<String> = raw
        .split_whitespace()
        .filter_map(|token| {
            let cleaned = token.replace('"', "").trim().to_string();
            if cleaned.is_empty() {
                None
            } else {
                Some(format!("\"{cleaned}\""))
            }
        })
        .take(16)
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" AND "))
    }
}

/// Search across threads/sessions using `messages_fts` BM25 ranking with strict
/// owner isolation and optional project/session scoping.
pub fn search_threads_fts(
    db: &Database,
    query: &ThreadSearchQuery<'_>,
) -> Result<Vec<ThreadSearchHit>> {
    let Some(match_expr) = safe_fts_match_query(query.query) else {
        return Ok(Vec::new());
    };
    let limit = query.limit.clamp(1, MAX_SEARCH_LIMIT) as i64;
    let mut stmt = db.conn().prepare(
        "SELECT f.message_id,
                f.session_id,
                s.title,
                s.project_id,
                s.project_dir,
                f.role,
                snippet(messages_fts, 3, '«', '»', '…', 24) AS snippet,
                f.created_at,
                bm25(messages_fts) AS rank
           FROM messages_fts f
           JOIN sessions s ON s.id = f.session_id
          WHERE messages_fts MATCH ?1
            AND s.archived_at IS NULL
            AND ((?2 IS NULL AND s.user_id IS NULL) OR s.user_id = ?2)
            AND (?3 IS NULL OR s.project_id = ?3)
            AND (?4 IS NULL OR s.project_dir = ?4 OR s.working_dir = ?4)
            AND (?5 IS NULL OR f.session_id = ?5)
          ORDER BY rank ASC, f.created_at DESC
          LIMIT ?6",
    )?;
    let rows = stmt
        .query_map(
            params![
                match_expr,
                query.owner_user_id,
                query.project_id,
                query.project_dir,
                query.session_id,
                limit
            ],
            |row| {
                Ok(ThreadSearchHit {
                    message_id: row.get(0)?,
                    session_id: row.get(1)?,
                    session_title: row.get(2)?,
                    project_id: row.get(3)?,
                    project_dir: row.get(4)?,
                    role: row.get(5)?,
                    snippet: row.get(6)?,
                    created_at: row.get(7)?,
                    rank: row.get(8)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{MessageStore, SessionManager};
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn upgrades_legacy_fts_rowids_and_keeps_delete_and_retries_keyed() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("fts-upgrade.db");
        {
            let manager = SessionManager::new(Database::new(&path).unwrap());
            let sid = manager
                .create_session_for_user("history", None, None, None)
                .unwrap();
            let db = manager.db();
            let conn = db.conn();
            // Include thousands of messages and gaps in canonical IDs. Simulate
            // an already populated v88 projection with independent rowids.
            conn.execute(
                "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i < 2048)
                INSERT INTO messages(id,session_id,role,content,created_at)
                SELECT i*2,?1,'user','[{\"type\":\"text\",\"text\":\"original\"}]','now' FROM n",
                [sid],
            )
            .unwrap();
            conn.execute_batch(
                "DELETE FROM schema_version WHERE version >= 90;
                INSERT INTO messages_fts(rowid,message_id,session_id,role,content_text,created_at)
                SELECT id/2,id,session_id,role,'stale',created_at FROM messages;",
            )
            .unwrap();
        }
        let db = Database::new(&path).unwrap();
        let conn = db.conn();
        let count = |sql| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(
            count("SELECT COUNT(*) FROM messages_fts WHERE rowid=message_id"),
            2048
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'stale'"),
            0
        );
        let text = r#"[{"type":"text","text":"revised"}]"#;
        for _ in 0..2 {
            upsert_message_fts_on_conn(conn, 2, "sample", "user", text, "now").unwrap();
        }
        assert_eq!(
            count("SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'revised'"),
            1
        );
        conn.execute("DELETE FROM messages WHERE id=2", []).unwrap();
        upsert_message_fts_on_conn(conn, 2, "sample", "user", text, "now").unwrap();
        assert_eq!(
            count("SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'revised'"),
            0
        );
        assert_eq!(count("SELECT COUNT(*) FROM messages_fts"), 2047);
    }

    #[test]
    fn fts5_indexes_and_searches_across_threads_with_owner_isolation() {
        let temp = TempDir::new().expect("temp dir");
        let db_path = temp.path().join("fts.db");
        let setup_db = Database::new(&db_path).expect("db");
        setup_db
            .conn()
            .execute(
                "INSERT INTO users (id, email, license_tier) VALUES ('bob', 'bob@example.com', 'free')",
                [],
            )
            .expect("seed user bob");
        let manager = SessionManager::new(setup_db);
        let s1 = manager
            .create_session_for_user("Liquid Glass Shader", None, Some("/work/mitsuro"), None)
            .expect("s1");
        let s2 = manager
            .create_session_for_user("Other User Thread", None, Some("/work/other"), Some("bob"))
            .expect("s2");

        let db = Database::new(&db_path).expect("db");
        let messages = MessageStore::new(&db);
        messages
            .save_message(
                &s1,
                "user",
                &json!([{"type": "text", "text": "Implement WGSL refraction for Liquid Glass"}])
                    .to_string(),
            )
            .expect("save s1");
        messages
            .save_message(
                &s2,
                "user",
                &json!([{"type": "text", "text": "WGSL refraction private note"}]).to_string(),
            )
            .expect("save s2");

        // Local search finds s1 and never leaks bob's s2
        let hits = search_threads_fts(
            &db,
            &ThreadSearchQuery {
                query: "WGSL refraction",
                owner_user_id: None,
                limit: 10,
                ..Default::default()
            },
        )
        .expect("search local");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, s1);
        assert!(hits[0].snippet.contains("WGSL"));

        // Punctuation/special FTS characters do not error
        let safe_hits = search_threads_fts(
            &db,
            &ThreadSearchQuery {
                query: "refraction-test: \"unclosed",
                owner_user_id: None,
                limit: 10,
                ..Default::default()
            },
        )
        .expect("safe punctuation query");
        assert!(safe_hits.is_empty());

        // Deleting messages removes them from FTS5 via trigger
        messages.delete_session_messages(&s1).expect("delete");
        let after_delete = search_threads_fts(
            &db,
            &ThreadSearchQuery {
                query: "WGSL",
                owner_user_id: None,
                limit: 10,
                ..Default::default()
            },
        )
        .expect("search after delete");
        assert!(after_delete.is_empty());
    }
}
