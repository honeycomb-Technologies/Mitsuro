//! Unified durable wait / alarm store (`session_waits`).
//!
//! Consolidates restart-safe session wakes across timers (`sleepUntil`),
//! background `spawn_agent` child runs, detached shell processes, and external
//! webhooks onto one SQLite table so waiting sessions release in-memory tasks
//! and still resume reliably across restarts.

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::database::Database;

/// What event a persisted session wait is waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionWaitKind {
    Timer,
    ChildRun,
    Process,
    Webhook,
}

impl SessionWaitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timer => "timer",
            Self::ChildRun => "child_run",
            Self::Process => "process",
            Self::Webhook => "webhook",
        }
    }

    pub fn from_db(raw: &str) -> Result<Self> {
        match raw {
            "timer" => Ok(Self::Timer),
            "child_run" => Ok(Self::ChildRun),
            "process" => Ok(Self::Process),
            "webhook" => Ok(Self::Webhook),
            other => anyhow::bail!("unknown session wait kind: {other}"),
        }
    }
}

/// Lifecycle status of a durable session wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionWaitStatus {
    Pending,
    Fired,
    Cancelled,
    Expired,
}

impl SessionWaitStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Fired => "fired",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    pub fn from_db(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "fired" => Ok(Self::Fired),
            "cancelled" => Ok(Self::Cancelled),
            "expired" => Ok(Self::Expired),
            other => anyhow::bail!("unknown session wait status: {other}"),
        }
    }
}

/// Persisted row in `session_waits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionWait {
    pub wait_id: String,
    pub session_id: String,
    pub kind: SessionWaitKind,
    pub target_id: Option<String>,
    pub wake_at: Option<String>,
    pub payload_json: String,
    pub status: SessionWaitStatus,
    pub fired_at: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input to register a durable wait.
#[derive(Debug, Clone)]
pub struct CreateSessionWaitInput {
    pub session_id: String,
    pub kind: SessionWaitKind,
    pub target_id: Option<String>,
    pub wake_at: Option<DateTime<Utc>>,
    pub payload_json: Option<String>,
}

pub struct SessionWaitStore<'a> {
    db: &'a Database,
}

impl<'a> SessionWaitStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Register a durable wait for `session_id`. When `target_id` is set and a
    /// matching `pending` wait already exists for `(session_id, kind, target_id)`,
    /// returns the existing row idempotently.
    pub fn register(&self, input: CreateSessionWaitInput) -> Result<SessionWait> {
        ensure!(
            !input.session_id.trim().is_empty(),
            "session_id is required for session wait"
        );
        if input.kind == SessionWaitKind::Timer {
            ensure!(
                input.wake_at.is_some(),
                "timer waits require a wake_at timestamp"
            );
        }

        let payload_json = input
            .payload_json
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("{}");
        serde_json::from_str::<serde_json::Value>(payload_json)
            .context("session wait payload_json must be valid JSON")?;

        let now = Utc::now().to_rfc3339();
        let wake_at_str = input.wake_at.map(|dt| dt.to_rfc3339());
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;

        if let Some(target_id) = input.target_id.as_deref().filter(|t| !t.trim().is_empty()) {
            let existing = tx
                .query_row(
                    "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                            status, fired_at, error, created_at, updated_at
                       FROM session_waits
                      WHERE session_id = ?1
                        AND kind = ?2
                        AND target_id = ?3
                        AND status = 'pending'
                      LIMIT 1",
                    params![input.session_id, input.kind.as_str(), target_id],
                    row_to_wait,
                )
                .optional()?;
            if let Some(existing) = existing {
                tx.commit()?;
                return Ok(existing);
            }
        }

        let wait_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO session_waits (
                wait_id, session_id, kind, target_id, wake_at, payload_json,
                status, fired_at, error, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', NULL, NULL, ?7, ?7)",
            params![
                wait_id,
                input.session_id,
                input.kind.as_str(),
                input.target_id,
                wake_at_str,
                payload_json,
                now,
            ],
        )?;
        tx.commit()?;

        Ok(SessionWait {
            wait_id,
            session_id: input.session_id,
            kind: input.kind,
            target_id: input.target_id,
            wake_at: wake_at_str,
            payload_json: payload_json.to_string(),
            status: SessionWaitStatus::Pending,
            fired_at: None,
            error: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn get(&self, wait_id: &str) -> Result<Option<SessionWait>> {
        self.db
            .conn()
            .query_row(
                "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                        status, fired_at, error, created_at, updated_at
                   FROM session_waits
                  WHERE wait_id = ?1",
                [wait_id],
                row_to_wait,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_for_session(
        &self,
        session_id: &str,
        pending_only: bool,
    ) -> Result<Vec<SessionWait>> {
        let sql = if pending_only {
            "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                    status, fired_at, error, created_at, updated_at
               FROM session_waits
              WHERE session_id = ?1 AND status = 'pending'
              ORDER BY created_at ASC"
        } else {
            "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                    status, fired_at, error, created_at, updated_at
               FROM session_waits
              WHERE session_id = ?1
              ORDER BY created_at DESC"
        };
        let mut stmt = self.db.conn().prepare(sql)?;
        let rows = stmt.query_map([session_id], row_to_wait)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Atomically claim due `timer` waits whose `wake_at <= now` and mark them
    /// `fired` so competing scheduler ticks cannot double-wake the same alarm.
    pub fn claim_due_timers(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<SessionWait>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now_str = now.to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let mut due: Vec<SessionWait> = {
            let mut stmt = tx.prepare(
                "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                        status, fired_at, error, created_at, updated_at
                   FROM session_waits
                  WHERE status = 'pending'
                    AND kind = 'timer'
                    AND wake_at IS NOT NULL
                    AND wake_at <= ?1
                  ORDER BY wake_at ASC
                  LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![now_str, limit as i64], row_to_wait)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        for wait in &mut due {
            tx.execute(
                "UPDATE session_waits
                    SET status = 'fired', fired_at = ?1, updated_at = ?1
                  WHERE wait_id = ?2 AND status = 'pending'",
                params![now_str, wait.wait_id],
            )?;
            wait.status = SessionWaitStatus::Fired;
            wait.fired_at = Some(now_str.clone());
            wait.updated_at = now_str.clone();
        }
        tx.commit()?;
        Ok(due)
    }

    /// Atomically fire all `pending` waits matching `(kind, target_id)` (for
    /// `child_run`, `process`, or `webhook` target completions).
    pub fn complete_by_target(
        &self,
        kind: SessionWaitKind,
        target_id: &str,
        payload_override: Option<&str>,
    ) -> Result<Vec<SessionWait>> {
        if let Some(payload) = payload_override {
            serde_json::from_str::<serde_json::Value>(payload)
                .context("payload_override must be valid JSON")?;
        }
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let mut matches: Vec<SessionWait> = {
            let mut stmt = tx.prepare(
                "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                        status, fired_at, error, created_at, updated_at
                   FROM session_waits
                  WHERE kind = ?1 AND target_id = ?2 AND status = 'pending'
                  ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map(params![kind.as_str(), target_id], row_to_wait)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        for wait in &mut matches {
            if let Some(payload) = payload_override {
                tx.execute(
                    "UPDATE session_waits
                        SET status = 'fired', payload_json = ?1, fired_at = ?2, updated_at = ?2
                      WHERE wait_id = ?3 AND status = 'pending'",
                    params![payload, now, wait.wait_id],
                )?;
                wait.payload_json = payload.to_string();
            } else {
                tx.execute(
                    "UPDATE session_waits
                        SET status = 'fired', fired_at = ?1, updated_at = ?1
                      WHERE wait_id = ?2 AND status = 'pending'",
                    params![now, wait.wait_id],
                )?;
            }
            wait.status = SessionWaitStatus::Fired;
            wait.fired_at = Some(now.clone());
            wait.updated_at = now.clone();
        }
        tx.commit()?;
        Ok(matches)
    }

    /// Atomically fire one pending wait owned by `session_id` (used for webhook
    /// callbacks and manual alarm delivery).
    pub fn fire_wait(
        &self,
        session_id: &str,
        wait_id: &str,
        payload_override: Option<&str>,
    ) -> Result<Option<SessionWait>> {
        if let Some(payload) = payload_override {
            serde_json::from_str::<serde_json::Value>(payload)
                .context("payload_override must be valid JSON")?;
        }
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                        status, fired_at, error, created_at, updated_at
                   FROM session_waits
                  WHERE wait_id = ?1 AND session_id = ?2 AND status = 'pending'",
                params![wait_id, session_id],
                row_to_wait,
            )
            .optional()?;
        let Some(mut wait) = existing else {
            tx.commit()?;
            return Ok(None);
        };

        if let Some(payload) = payload_override {
            tx.execute(
                "UPDATE session_waits
                    SET status = 'fired', payload_json = ?1, fired_at = ?2, updated_at = ?2
                  WHERE wait_id = ?3 AND status = 'pending'",
                params![payload, now, wait_id],
            )?;
            wait.payload_json = payload.to_string();
        } else {
            tx.execute(
                "UPDATE session_waits
                    SET status = 'fired', fired_at = ?1, updated_at = ?1
                  WHERE wait_id = ?2 AND status = 'pending'",
                params![now, wait_id],
            )?;
        }
        tx.commit()?;
        wait.status = SessionWaitStatus::Fired;
        wait.fired_at = Some(now.clone());
        wait.updated_at = now;
        Ok(Some(wait))
    }

    pub fn cancel_wait(&self, session_id: &str, wait_id: &str) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let changed = self.db.conn().execute(
            "UPDATE session_waits
                SET status = 'cancelled', updated_at = ?1
              WHERE wait_id = ?2 AND session_id = ?3 AND status = 'pending'",
            params![now, wait_id, session_id],
        )?;
        Ok(changed == 1)
    }

    /// Expire pending `process` waits left behind after a server restart
    /// (in-memory child processes do not survive process death).
    pub fn expire_orphaned_process_waits(&self, reason: &str) -> Result<Vec<SessionWait>> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let mut orphaned: Vec<SessionWait> = {
            let mut stmt = tx.prepare(
                "SELECT wait_id, session_id, kind, target_id, wake_at, payload_json,
                        status, fired_at, error, created_at, updated_at
                   FROM session_waits
                  WHERE kind = 'process' AND status = 'pending'
                  ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map([], row_to_wait)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        for wait in &mut orphaned {
            tx.execute(
                "UPDATE session_waits
                    SET status = 'expired', error = ?1, updated_at = ?2
                  WHERE wait_id = ?3 AND status = 'pending'",
                params![reason, now, wait.wait_id],
            )?;
            wait.status = SessionWaitStatus::Expired;
            wait.error = Some(reason.to_string());
            wait.updated_at = now.clone();
        }
        tx.commit()?;
        Ok(orphaned)
    }
}

fn row_to_wait(row: &Row<'_>) -> rusqlite::Result<SessionWait> {
    let kind_raw: String = row.get(2)?;
    let status_raw: String = row.get(6)?;
    let kind = SessionWaitKind::from_db(&kind_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
        )
    })?;
    let status = SessionWaitStatus::from_db(&status_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
        )
    })?;

    Ok(SessionWait {
        wait_id: row.get(0)?,
        session_id: row.get(1)?,
        kind,
        target_id: row.get(3)?,
        wake_at: row.get(4)?,
        payload_json: row.get(5)?,
        status,
        fired_at: row.get(7)?,
        error: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use chrono::Duration as ChronoDuration;

    use super::*;
    use crate::storage::SessionManager;

    fn test_session() -> (tempfile::TempDir, Database, String) {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let db_path = temp.path().join("waits.db");
        let manager = SessionManager::new(Database::new(&db_path).expect("db"));
        let session_id = manager
            .create_session("Wait Test", None, None)
            .expect("session");
        (temp, manager.into_db(), session_id)
    }

    #[test]
    fn timer_waits_claim_atomically_once_when_due() {
        let (_temp, db, session_id) = test_session();
        let store = SessionWaitStore::new(&db);
        let now = Utc::now();

        let due = store
            .register(CreateSessionWaitInput {
                session_id: session_id.clone(),
                kind: SessionWaitKind::Timer,
                target_id: None,
                wake_at: Some(now - ChronoDuration::seconds(5)),
                payload_json: Some(r#"{"prompt":"Check deployment"}"#.to_string()),
            })
            .expect("register due timer");
        let future = store
            .register(CreateSessionWaitInput {
                session_id: session_id.clone(),
                kind: SessionWaitKind::Timer,
                target_id: None,
                wake_at: Some(now + ChronoDuration::seconds(300)),
                payload_json: None,
            })
            .expect("register future timer");

        let claimed = store.claim_due_timers(now, 10).expect("claim due");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].wait_id, due.wait_id);
        assert_eq!(claimed[0].status, SessionWaitStatus::Fired);

        // Second claim is idempotent and leaves the future wait pending.
        assert!(store.claim_due_timers(now, 10).unwrap().is_empty());
        let pending = store.list_for_session(&session_id, true).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].wait_id, future.wait_id);
    }

    #[test]
    fn target_waits_deduplicate_and_fire_by_target_or_expire_on_restart() {
        let (_temp, db, session_id) = test_session();
        let store = SessionWaitStore::new(&db);

        let w1 = store
            .register(CreateSessionWaitInput {
                session_id: session_id.clone(),
                kind: SessionWaitKind::ChildRun,
                target_id: Some("child-1".to_string()),
                wake_at: None,
                payload_json: None,
            })
            .expect("register child wait");
        let w2 = store
            .register(CreateSessionWaitInput {
                session_id: session_id.clone(),
                kind: SessionWaitKind::ChildRun,
                target_id: Some("child-1".to_string()),
                wake_at: None,
                payload_json: None,
            })
            .expect("deduplicate child wait");
        assert_eq!(w1.wait_id, w2.wait_id);

        let fired = store
            .complete_by_target(
                SessionWaitKind::ChildRun,
                "child-1",
                Some(r#"{"success":true}"#),
            )
            .expect("complete child wait");
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].status, SessionWaitStatus::Fired);
        assert!(fired[0].payload_json.contains("success"));

        let proc_wait = store
            .register(CreateSessionWaitInput {
                session_id,
                kind: SessionWaitKind::Process,
                target_id: Some("proc-9".to_string()),
                wake_at: None,
                payload_json: None,
            })
            .expect("register proc wait");
        let expired = store
            .expire_orphaned_process_waits("server restarted")
            .expect("expire orphaned process waits");
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].wait_id, proc_wait.wait_id);
        assert_eq!(expired[0].status, SessionWaitStatus::Expired);
    }

    #[test]
    fn webhook_wait_fires_or_cancels_cleanly() {
        let (_temp, db, session_id) = test_session();
        let store = SessionWaitStore::new(&db);

        let hook = store
            .register(CreateSessionWaitInput {
                session_id: session_id.clone(),
                kind: SessionWaitKind::Webhook,
                target_id: Some("deploy-hook".to_string()),
                wake_at: None,
                payload_json: None,
            })
            .expect("register webhook");
        let fired = store
            .fire_wait(&session_id, &hook.wait_id, Some(r#"{"event":"ready"}"#))
            .expect("fire")
            .expect("fired wait");
        assert_eq!(fired.status, SessionWaitStatus::Fired);
        assert!(store
            .fire_wait(&session_id, &hook.wait_id, None)
            .unwrap()
            .is_none());

        let to_cancel = store
            .register(CreateSessionWaitInput {
                session_id: session_id.clone(),
                kind: SessionWaitKind::Webhook,
                target_id: None,
                wake_at: None,
                payload_json: None,
            })
            .expect("register cancelable");
        assert!(store.cancel_wait(&session_id, &to_cancel.wait_id).unwrap());
        assert!(!store.cancel_wait(&session_id, &to_cancel.wait_id).unwrap());
    }
}
