//! Server-owned follow-up input queue (`queued_inputs`) per thread/session.
//!
//! Replaces client-side follow-up queue state with durable, idempotent SQLite
//! persistence so CLI, desktop, and mobile clients observe one authoritative
//! queue across disconnects and reconnects.

use std::fmt;
use std::str::FromStr;

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::database::Database;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedInputStatus {
    Queued,
    Processing,
    Completed,
    Cancelled,
}

impl QueuedInputStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Processing => "processing",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for QueuedInputStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for QueuedInputStatus {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "queued" => Ok(Self::Queued),
            "processing" => Ok(Self::Processing),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(format!("Unknown queued input status: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedInput {
    pub id: String,
    pub session_id: String,
    pub client_turn_id: Option<String>,
    pub content: Value,
    pub status: QueuedInputStatus,
    pub created_at: String,
    pub updated_at: String,
}

pub struct QueuedInputStore<'a> {
    db: &'a Database,
}

impl<'a> QueuedInputStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Durably enqueue a follow-up input. When `client_turn_id` is supplied,
    /// retries with the same `(session_id, client_turn_id)` adopt the original
    /// row idempotently instead of duplicating queued prompts.
    pub fn enqueue(
        &self,
        session_id: &str,
        content: &Value,
        client_turn_id: Option<&str>,
    ) -> Result<QueuedInput> {
        ensure!(!session_id.trim().is_empty(), "session_id must not be empty");
        let client_turn_id = client_turn_id
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let content_json = serde_json::to_string(content)?;
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;

        if let Some(turn_id) = client_turn_id {
            if let Some(existing) = tx
                .query_row(
                    "SELECT id, session_id, client_turn_id, content_json, status, created_at, updated_at
                       FROM queued_inputs
                      WHERE session_id = ?1 AND client_turn_id = ?2",
                    params![session_id, turn_id],
                    map_queued_input_row,
                )
                .optional()?
            {
                tx.commit()?;
                return Ok(existing);
            }
        }

        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO queued_inputs (
                id, session_id, client_turn_id, content_json, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?5)",
            params![id, session_id, client_turn_id, content_json, now],
        )?;
        tx.commit()?;

        self.get(&id)?
            .context("enqueued input should be immediately readable")
    }

    pub fn get(&self, id: &str) -> Result<Option<QueuedInput>> {
        self.db
            .conn()
            .query_row(
                "SELECT id, session_id, client_turn_id, content_json, status, created_at, updated_at
                   FROM queued_inputs
                  WHERE id = ?1",
                [id],
                map_queued_input_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// List pending (`queued` + `processing`) follow-ups in FIFO order.
    pub fn list_active(&self, session_id: &str) -> Result<Vec<QueuedInput>> {
        let mut stmt = self.db.conn().prepare(
            "SELECT id, session_id, client_turn_id, content_json, status, created_at, updated_at
               FROM queued_inputs
              WHERE session_id = ?1
                AND status IN ('queued', 'processing')
              ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt
            .query_map([session_id], map_queued_input_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Atomically claim the oldest `queued` input for a session, transitioning
    /// it to `processing`.
    pub fn dequeue_next(&self, session_id: &str) -> Result<Option<QueuedInput>> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let next = tx
            .query_row(
                "SELECT id, session_id, client_turn_id, content_json, status, created_at, updated_at
                   FROM queued_inputs
                  WHERE session_id = ?1 AND status = 'queued'
                  ORDER BY created_at ASC, rowid ASC
                  LIMIT 1",
                [session_id],
                map_queued_input_row,
            )
            .optional()?;
        let Some(mut item) = next else {
            tx.commit()?;
            return Ok(None);
        };
        tx.execute(
            "UPDATE queued_inputs
                SET status = 'processing', updated_at = ?1
              WHERE id = ?2 AND status = 'queued'",
            params![now, item.id],
        )?;
        tx.commit()?;
        item.status = QueuedInputStatus::Processing;
        item.updated_at = now;
        Ok(Some(item))
    }

    pub fn mark_status(&self, id: &str, status: QueuedInputStatus) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let changed = self.db.conn().execute(
            "UPDATE queued_inputs SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status.as_str(), now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn cancel(&self, session_id: &str, id: &str) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let changed = self.db.conn().execute(
            "UPDATE queued_inputs
                SET status = 'cancelled', updated_at = ?1
              WHERE id = ?2 AND session_id = ?3 AND status = 'queued'",
            params![now, id, session_id],
        )?;
        Ok(changed > 0)
    }
}

fn map_queued_input_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueuedInput> {
    let content_raw: String = row.get(3)?;
    let content = serde_json::from_str(&content_raw).unwrap_or(Value::String(content_raw));
    let status_raw: String = row.get(4)?;
    let status = QueuedInputStatus::from_str(&status_raw).unwrap_or(QueuedInputStatus::Queued);
    Ok(QueuedInput {
        id: row.get(0)?,
        session_id: row.get(1)?,
        client_turn_id: row.get(2)?,
        content,
        status,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SessionManager;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn queued_inputs_are_fifo_and_idempotent_on_client_turn_id() {
        let temp = TempDir::new().expect("temp dir");
        let db_path = temp.path().join("queue.db");
        let session_id = SessionManager::new(Database::new(&db_path).expect("db"))
            .create_session("Queue Test", None, None)
            .expect("session");

        let db = Database::new(&db_path).expect("db");
        let store = QueuedInputStore::new(&db);

        let first = store
            .enqueue(&session_id, &json!({"text": "step 1"}), Some("turn-1"))
            .expect("enqueue 1");
        let duplicate = store
            .enqueue(&session_id, &json!({"text": "step 1 retry"}), Some("turn-1"))
            .expect("enqueue dup");
        assert_eq!(first.id, duplicate.id);
        assert_eq!(duplicate.content, json!({"text": "step 1"}));

        let second = store
            .enqueue(&session_id, &json!({"text": "step 2"}), Some("turn-2"))
            .expect("enqueue 2");

        let active = store.list_active(&session_id).expect("list");
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].id, first.id);
        assert_eq!(active[1].id, second.id);

        let claimed = store
            .dequeue_next(&session_id)
            .expect("dequeue")
            .expect("claimed");
        assert_eq!(claimed.id, first.id);
        assert_eq!(claimed.status, QueuedInputStatus::Processing);

        assert!(store.cancel(&session_id, &second.id).expect("cancel"));
        assert!(store
            .mark_status(&claimed.id, QueuedInputStatus::Completed)
            .expect("complete"));
        assert!(store.list_active(&session_id).expect("empty").is_empty());
    }
}
