//! Lean per-thread task checklist (`thread_tasks`).
//!
//! Provides one crisp, server-backed checklist per thread/session without the
//! ceremony of multi-table workflow state machines.

use std::fmt;
use std::str::FromStr;

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::database::Database;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThreadTaskStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
    Skipped,
}

impl ThreadTaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Skipped => "skipped",
        }
    }
}

impl fmt::Display for ThreadTaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ThreadTaskStatus {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "pending" => Ok(Self::Pending),
            "in_progress" => Ok(Self::InProgress),
            "completed" => Ok(Self::Completed),
            "skipped" => Ok(Self::Skipped),
            other => Err(format!("Unknown thread task status: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadTask {
    pub id: String,
    pub session_id: String,
    pub position: i64,
    pub title: String,
    pub status: ThreadTaskStatus,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct CreateThreadTaskInput {
    pub title: String,
    pub status: ThreadTaskStatus,
    pub position: Option<i64>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateThreadTaskInput {
    pub title: Option<String>,
    pub status: Option<ThreadTaskStatus>,
    pub position: Option<i64>,
    pub notes: Option<Option<String>>,
}

pub struct ThreadTaskStore<'a> {
    db: &'a Database,
}

impl<'a> ThreadTaskStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    pub fn list(&self, session_id: &str) -> Result<Vec<ThreadTask>> {
        let mut stmt = self.db.conn().prepare(
            "SELECT id, session_id, position, title, status, notes, created_at, updated_at
               FROM thread_tasks
              WHERE session_id = ?1
              ORDER BY position ASC, created_at ASC, rowid ASC",
        )?;
        let rows = stmt
            .query_map([session_id], map_thread_task_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get(&self, session_id: &str, task_id: &str) -> Result<Option<ThreadTask>> {
        self.db
            .conn()
            .query_row(
                "SELECT id, session_id, position, title, status, notes, created_at, updated_at
                   FROM thread_tasks
                  WHERE session_id = ?1 AND id = ?2",
                params![session_id, task_id],
                map_thread_task_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn create(&self, session_id: &str, input: CreateThreadTaskInput) -> Result<ThreadTask> {
        let title = input.title.trim();
        ensure!(!title.is_empty(), "Task title must not be empty");
        let position = match input.position {
            Some(pos) => pos,
            None => self.next_position(session_id)?,
        };
        let notes = normalize_notes(input.notes.as_deref());
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        self.db.conn().execute(
            "INSERT INTO thread_tasks (
                id, session_id, position, title, status, notes, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                id,
                session_id,
                position,
                title,
                input.status.as_str(),
                notes,
                now
            ],
        )?;
        self.get(session_id, &id)?
            .context("created thread task should be readable")
    }

    pub fn update(
        &self,
        session_id: &str,
        task_id: &str,
        input: UpdateThreadTaskInput,
    ) -> Result<Option<ThreadTask>> {
        let Some(existing) = self.get(session_id, task_id)? else {
            return Ok(None);
        };
        let title = match input.title {
            Some(new_title) => {
                let trimmed = new_title.trim().to_string();
                ensure!(!trimmed.is_empty(), "Task title must not be empty");
                trimmed
            }
            None => existing.title,
        };
        let status = input.status.unwrap_or(existing.status);
        let position = input.position.unwrap_or(existing.position);
        let notes = match input.notes {
            Some(override_notes) => normalize_notes(override_notes.as_deref()),
            None => existing.notes,
        };
        let now = Utc::now().to_rfc3339();
        self.db.conn().execute(
            "UPDATE thread_tasks
                SET title = ?1,
                    status = ?2,
                    position = ?3,
                    notes = ?4,
                    updated_at = ?5
              WHERE session_id = ?6 AND id = ?7",
            params![
                title,
                status.as_str(),
                position,
                notes,
                now,
                session_id,
                task_id
            ],
        )?;
        self.get(session_id, task_id)
    }

    /// Atomically replace the entire ordered checklist for a session.
    pub fn replace_all(
        &self,
        session_id: &str,
        tasks: Vec<CreateThreadTaskInput>,
    ) -> Result<Vec<ThreadTask>> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM thread_tasks WHERE session_id = ?1",
            [session_id],
        )?;
        for (idx, item) in tasks.into_iter().enumerate() {
            let title = item.title.trim();
            ensure!(!title.is_empty(), "Task title must not be empty");
            let id = Uuid::new_v4().to_string();
            let position = item.position.unwrap_or(idx as i64);
            let notes = normalize_notes(item.notes.as_deref());
            tx.execute(
                "INSERT INTO thread_tasks (
                    id, session_id, position, title, status, notes, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    id,
                    session_id,
                    position,
                    title,
                    item.status.as_str(),
                    notes,
                    now
                ],
            )?;
        }
        tx.commit()?;
        self.list(session_id)
    }

    pub fn delete(&self, session_id: &str, task_id: &str) -> Result<bool> {
        let changed = self.db.conn().execute(
            "DELETE FROM thread_tasks WHERE session_id = ?1 AND id = ?2",
            params![session_id, task_id],
        )?;
        Ok(changed > 0)
    }

    fn next_position(&self, session_id: &str) -> Result<i64> {
        let max_pos: Option<i64> = self.db.conn().query_row(
            "SELECT MAX(position) FROM thread_tasks WHERE session_id = ?1",
            [session_id],
            |row| row.get(0),
        )?;
        Ok(max_pos.map_or(0, |pos| pos + 1))
    }
}

fn map_thread_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadTask> {
    let status_raw: String = row.get(4)?;
    let status = ThreadTaskStatus::from_str(&status_raw).unwrap_or(ThreadTaskStatus::Pending);
    Ok(ThreadTask {
        id: row.get(0)?,
        session_id: row.get(1)?,
        position: row.get(2)?,
        title: row.get(3)?,
        status,
        notes: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn normalize_notes(notes: Option<&str>) -> Option<String> {
    notes
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SessionManager;
    use tempfile::TempDir;

    #[test]
    fn thread_tasks_crud_and_atomic_replace() {
        let temp = TempDir::new().expect("temp dir");
        let db_path = temp.path().join("tasks.db");
        let session_id = SessionManager::new(Database::new(&db_path).expect("db"))
            .create_session("Tasks Test", None, None)
            .expect("session");

        let db = Database::new(&db_path).expect("db");
        let store = ThreadTaskStore::new(&db);

        let t1 = store
            .create(
                &session_id,
                CreateThreadTaskInput {
                    title: "Inspect schema".to_string(),
                    status: ThreadTaskStatus::InProgress,
                    ..Default::default()
                },
            )
            .expect("t1");
        let t2 = store
            .create(
                &session_id,
                CreateThreadTaskInput {
                    title: "Run tests".to_string(),
                    ..Default::default()
                },
            )
            .expect("t2");
        assert_eq!(t1.position, 0);
        assert_eq!(t2.position, 1);

        let updated = store
            .update(
                &session_id,
                &t1.id,
                UpdateThreadTaskInput {
                    status: Some(ThreadTaskStatus::Completed),
                    notes: Some(Some("verified migration 82".to_string())),
                    ..Default::default()
                },
            )
            .expect("update")
            .expect("present");
        assert_eq!(updated.status, ThreadTaskStatus::Completed);
        assert_eq!(updated.notes.as_deref(), Some("verified migration 82"));

        let replaced = store
            .replace_all(
                &session_id,
                vec![CreateThreadTaskInput {
                    title: "Ship Phase 1B".to_string(),
                    status: ThreadTaskStatus::Pending,
                    ..Default::default()
                }],
            )
            .expect("replace");
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].title, "Ship Phase 1B");
        assert!(store.delete(&session_id, &replaced[0].id).expect("delete"));
        assert!(store.list(&session_id).expect("list").is_empty());
    }
}
