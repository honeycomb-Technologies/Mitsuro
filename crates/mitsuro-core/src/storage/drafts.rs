//! Durable composer drafts (`session_drafts`) and cross-surface workspace
//! continuity pointers (`workspace_continuity`).
//!
//! Drafts are keyed by `draft_key`:
//! - Existing conversations use `draft_key = session_id` with `session_id` FK
//!   set so deleting a session cascades automatically.
//! - Pre-creation ("new thread") composers use a synthetic key such as
//!   `new:<normalized_working_dir>` or `new:default` with `session_id = NULL`.
//!
//! Revisions are strictly monotonic per `draft_key` so clearing a draft on send
//! increments the revision rather than deleting the row immediately, preventing
//! stale edits from resurrecting already-submitted text.

use anyhow::{ensure, Result};
use chrono::Utc;
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::database::Database;

/// Maximum UTF-8 byte length persisted for a single live composer draft.
pub const MAX_DRAFT_BYTES: usize = 256 * 1024;

/// Durable composer draft record stored in `session_drafts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDraft {
    pub draft_key: String,
    pub session_id: Option<String>,
    pub user_id: Option<String>,
    pub text: String,
    pub revision: u64,
    pub cursor_offset: Option<u32>,
    pub updated_by_client_id: Option<String>,
    pub updated_by_surface: Option<String>,
    pub updated_at: String,
}

/// Persisted last-active conversation pointer for global or directory scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceContinuityRecord {
    pub scope_key: String,
    pub user_id: Option<String>,
    pub working_dir: Option<String>,
    pub active_session_id: Option<String>,
    pub active_surface: Option<String>,
    pub updated_at: String,
}

/// Normalize a working directory path string for continuity/draft key matching.
pub fn normalize_continuity_dir(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_trailing = trimmed.trim_end_matches(['/', '\\']);
    if without_trailing.is_empty() {
        Some("/".to_string())
    } else {
        Some(without_trailing.to_string())
    }
}

/// Canonical continuity `scope_key` for a user's global active session.
pub fn global_continuity_scope_key(user_id: Option<&str>) -> String {
    match user_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(uid) => format!("user:{uid}:global"),
        None => "global".to_string(),
    }
}

/// Canonical continuity `scope_key` for a user's directory-scoped active session.
pub fn dir_continuity_scope_key(user_id: Option<&str>, working_dir: &str) -> String {
    let norm = normalize_continuity_dir(working_dir).unwrap_or_else(|| working_dir.to_string());
    match user_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(uid) => format!("user:{uid}:dir:{norm}"),
        None => format!("dir:{norm}"),
    }
}

/// Store for `session_drafts` and `workspace_continuity`.
pub struct SessionDraftStore<'a> {
    db: &'a Database,
}

impl<'a> SessionDraftStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    pub fn get_draft(
        &self,
        draft_key: &str,
        user_id: Option<&str>,
    ) -> Result<Option<SessionDraft>> {
        let draft = self
            .db
            .conn()
            .query_row(
                "SELECT draft_key, session_id, user_id, text, revision, cursor_offset,
                        updated_by_client_id, updated_by_surface, updated_at
                   FROM session_drafts
                  WHERE draft_key = ?1",
                [draft_key],
                row_to_draft,
            )
            .optional()?;
        Ok(draft.filter(|d| owner_matches(d.user_id.as_deref(), user_id)))
    }

    /// List all non-empty drafts owned by `user_id` ordered by most recently updated.
    pub fn list_non_empty_drafts(&self, user_id: Option<&str>) -> Result<Vec<SessionDraft>> {
        let mut drafts = Vec::new();
        match user_id {
            Some(uid) => {
                let mut stmt = self.db.conn().prepare(
                    "SELECT draft_key, session_id, user_id, text, revision, cursor_offset,
                            updated_by_client_id, updated_by_surface, updated_at
                       FROM session_drafts
                      WHERE user_id = ?1 AND length(text) > 0
                      ORDER BY updated_at DESC",
                )?;
                let rows = stmt.query_map([uid], row_to_draft)?;
                for row in rows {
                    drafts.push(row?);
                }
            }
            None => {
                let mut stmt = self.db.conn().prepare(
                    "SELECT draft_key, session_id, user_id, text, revision, cursor_offset,
                            updated_by_client_id, updated_by_surface, updated_at
                       FROM session_drafts
                      WHERE user_id IS NULL AND length(text) > 0
                      ORDER BY updated_at DESC",
                )?;
                let rows = stmt.query_map([], row_to_draft)?;
                for row in rows {
                    drafts.push(row?);
                }
            }
        }
        Ok(drafts)
    }

    /// Persist a draft snapshot, preserving monotonic revision ordering.
    /// If the database already holds a strictly newer revision for the same key,
    /// the stored newer revision is kept and returned.
    pub fn save_draft(&self, draft: &SessionDraft) -> Result<SessionDraft> {
        ensure!(
            !draft.draft_key.trim().is_empty(),
            "draft_key cannot be empty"
        );
        ensure!(
            draft.text.len() <= MAX_DRAFT_BYTES,
            "draft text exceeds maximum size of {} bytes",
            MAX_DRAFT_BYTES
        );

        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT draft_key, session_id, user_id, text, revision, cursor_offset,
                        updated_by_client_id, updated_by_surface, updated_at
                   FROM session_drafts
                  WHERE draft_key = ?1",
                [draft.draft_key.as_str()],
                row_to_draft,
            )
            .optional()?;

        if let Some(ref current) = existing {
            if !owner_matches(current.user_id.as_deref(), draft.user_id.as_deref()) {
                tx.commit()?;
                anyhow::bail!("draft {} is owned by a different user", draft.draft_key);
            }
            if current.revision > draft.revision {
                tx.commit()?;
                return Ok(current.clone());
            }
        }

        let effective_revision = match existing {
            Some(ref current) if draft.revision <= current.revision => {
                current.revision.saturating_add(1)
            }
            _ => draft.revision.max(1),
        };
        let updated_at = if draft.updated_at.trim().is_empty() {
            Utc::now().to_rfc3339()
        } else {
            draft.updated_at.clone()
        };

        tx.execute(
            "INSERT INTO session_drafts (
                draft_key, session_id, user_id, text, revision, cursor_offset,
                updated_by_client_id, updated_by_surface, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(draft_key) DO UPDATE SET
                session_id = COALESCE(excluded.session_id, session_drafts.session_id),
                text = excluded.text,
                revision = excluded.revision,
                cursor_offset = excluded.cursor_offset,
                updated_by_client_id = excluded.updated_by_client_id,
                updated_by_surface = excluded.updated_by_surface,
                updated_at = excluded.updated_at",
            params![
                draft.draft_key,
                draft.session_id,
                draft.user_id,
                draft.text,
                effective_revision as i64,
                draft.cursor_offset.map(i64::from),
                draft.updated_by_client_id,
                draft.updated_by_surface,
                updated_at,
            ],
        )?;
        tx.commit()?;

        Ok(SessionDraft {
            draft_key: draft.draft_key.clone(),
            session_id: draft.session_id.clone(),
            user_id: draft.user_id.clone(),
            text: draft.text.clone(),
            revision: effective_revision,
            cursor_offset: draft.cursor_offset,
            updated_by_client_id: draft.updated_by_client_id.clone(),
            updated_by_surface: draft.updated_by_surface.clone(),
            updated_at,
        })
    }

    /// Clear a draft's text while bumping its revision atomically.
    pub fn clear_draft(
        &self,
        draft_key: &str,
        session_id: Option<&str>,
        user_id: Option<&str>,
        updated_by_client_id: Option<&str>,
        updated_by_surface: Option<&str>,
    ) -> Result<SessionDraft> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let current_rev: u64 = tx
            .query_row(
                "SELECT revision FROM session_drafts WHERE draft_key = ?1",
                [draft_key],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .map(|r| r.max(0) as u64)
            .unwrap_or(0);
        let next_rev = current_rev.saturating_add(1);

        tx.execute(
            "INSERT INTO session_drafts (
                draft_key, session_id, user_id, text, revision, cursor_offset,
                updated_by_client_id, updated_by_surface, updated_at
             ) VALUES (?1, ?2, ?3, '', ?4, 0, ?5, ?6, ?7)
             ON CONFLICT(draft_key) DO UPDATE SET
                session_id = COALESCE(excluded.session_id, session_drafts.session_id),
                text = '',
                revision = excluded.revision,
                cursor_offset = 0,
                updated_by_client_id = excluded.updated_by_client_id,
                updated_by_surface = excluded.updated_by_surface,
                updated_at = excluded.updated_at",
            params![
                draft_key,
                session_id,
                user_id,
                next_rev as i64,
                updated_by_client_id,
                updated_by_surface,
                now,
            ],
        )?;
        tx.commit()?;

        Ok(SessionDraft {
            draft_key: draft_key.to_string(),
            session_id: session_id.map(ToOwned::to_owned),
            user_id: user_id.map(ToOwned::to_owned),
            text: String::new(),
            revision: next_rev,
            cursor_offset: Some(0),
            updated_by_client_id: updated_by_client_id.map(ToOwned::to_owned),
            updated_by_surface: updated_by_surface.map(ToOwned::to_owned),
            updated_at: now,
        })
    }

    /// Record the active session for both global continuity and (when present)
    /// directory-scoped continuity.
    pub fn record_active_session(
        &self,
        user_id: Option<&str>,
        session_id: &str,
        working_dir: Option<&str>,
        surface: Option<&str>,
    ) -> Result<()> {
        ensure!(
            !session_id.trim().is_empty(),
            "session_id is required to record workspace continuity"
        );
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let global_key = global_continuity_scope_key(user_id);
        tx.execute(
            "INSERT INTO workspace_continuity (
                scope_key, user_id, working_dir, active_session_id, active_surface, updated_at
             ) VALUES (?1, ?2, NULL, ?3, ?4, ?5)
             ON CONFLICT(scope_key) DO UPDATE SET
                active_session_id = excluded.active_session_id,
                active_surface = COALESCE(excluded.active_surface, workspace_continuity.active_surface),
                updated_at = excluded.updated_at",
            params![global_key, user_id, session_id, surface, now],
        )?;

        if let Some(norm_dir) = working_dir.and_then(normalize_continuity_dir) {
            let dir_key = dir_continuity_scope_key(user_id, &norm_dir);
            tx.execute(
                "INSERT INTO workspace_continuity (
                    scope_key, user_id, working_dir, active_session_id, active_surface, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(scope_key) DO UPDATE SET
                    active_session_id = excluded.active_session_id,
                    active_surface = COALESCE(excluded.active_surface, workspace_continuity.active_surface),
                    updated_at = excluded.updated_at",
                params![dir_key, user_id, norm_dir, session_id, surface, now],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    pub fn get_global_continuity(
        &self,
        user_id: Option<&str>,
    ) -> Result<Option<WorkspaceContinuityRecord>> {
        let key = global_continuity_scope_key(user_id);
        self.get_continuity_by_key(&key)
    }

    pub fn get_dir_continuity(
        &self,
        user_id: Option<&str>,
        working_dir: &str,
    ) -> Result<Option<WorkspaceContinuityRecord>> {
        let Some(norm_dir) = normalize_continuity_dir(working_dir) else {
            return Ok(None);
        };
        let key = dir_continuity_scope_key(user_id, &norm_dir);
        self.get_continuity_by_key(&key)
    }

    fn get_continuity_by_key(&self, scope_key: &str) -> Result<Option<WorkspaceContinuityRecord>> {
        self.db
            .conn()
            .query_row(
                "SELECT scope_key, user_id, working_dir, active_session_id, active_surface, updated_at
                   FROM workspace_continuity
                  WHERE scope_key = ?1",
                [scope_key],
                row_to_continuity,
            )
            .optional()
            .map_err(Into::into)
    }
}

fn owner_matches(record_owner: Option<&str>, requested_owner: Option<&str>) -> bool {
    record_owner == requested_owner
}

fn row_to_draft(row: &Row<'_>) -> rusqlite::Result<SessionDraft> {
    let rev: i64 = row.get(4)?;
    let cursor: Option<i64> = row.get(5)?;
    Ok(SessionDraft {
        draft_key: row.get(0)?,
        session_id: row.get(1)?,
        user_id: row.get(2)?,
        text: row.get(3)?,
        revision: rev.max(0) as u64,
        cursor_offset: cursor.and_then(|c| u32::try_from(c).ok()),
        updated_by_client_id: row.get(6)?,
        updated_by_surface: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn row_to_continuity(row: &Row<'_>) -> rusqlite::Result<WorkspaceContinuityRecord> {
    Ok(WorkspaceContinuityRecord {
        scope_key: row.get(0)?,
        user_id: row.get(1)?,
        working_dir: row.get(2)?,
        active_session_id: row.get(3)?,
        active_surface: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SessionManager;

    fn test_db() -> (tempfile::TempDir, Database, String) {
        let temp = tempfile::tempdir().expect("temp dir");
        let db_path = temp.path().join("drafts.db");
        let manager = SessionManager::new(Database::new(&db_path).expect("db"));
        let session_id = manager
            .create_session("Draft Continuity", None, Some("/repo/app"))
            .expect("session");
        (temp, manager.into_db(), session_id)
    }

    #[test]
    fn drafts_persist_monotonically_and_cascade_on_session_delete() {
        let (_temp, db, session_id) = test_db();
        let store = SessionDraftStore::new(&db);

        let saved = store
            .save_draft(&SessionDraft {
                draft_key: session_id.clone(),
                session_id: Some(session_id.clone()),
                user_id: None,
                text: "hello from phone".to_string(),
                revision: 1,
                cursor_offset: Some(16),
                updated_by_client_id: Some("ios-1".to_string()),
                updated_by_surface: Some("ios".to_string()),
                updated_at: String::new(),
            })
            .expect("save draft");
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.text, "hello from phone");

        let cleared = store
            .clear_draft(
                &session_id,
                Some(&session_id),
                None,
                Some("tui-1"),
                Some("tui"),
            )
            .expect("clear draft");
        assert_eq!(cleared.revision, 2);
        assert!(cleared.text.is_empty());

        // Stale revision 1 write cannot overwrite revision 2 clear.
        let stale_attempt = store
            .save_draft(&SessionDraft {
                draft_key: session_id.clone(),
                session_id: Some(session_id.clone()),
                user_id: None,
                text: "stale text".to_string(),
                revision: 1,
                cursor_offset: Some(10),
                updated_by_client_id: Some("ios-1".to_string()),
                updated_by_surface: Some("ios".to_string()),
                updated_at: String::new(),
            })
            .expect("stale attempt should keep newer");
        assert_eq!(stale_attempt.revision, 2);
        assert!(stale_attempt.text.is_empty());

        // Deleting the session cascades the draft row.
        db.conn()
            .execute("DELETE FROM sessions WHERE id = ?1", [&session_id])
            .expect("delete session");
        assert!(store.get_draft(&session_id, None).unwrap().is_none());
    }

    #[test]
    fn continuity_tracks_global_and_directory_scopes_and_clears_on_delete() {
        let (_temp, db, session_id) = test_db();
        let store = SessionDraftStore::new(&db);

        store
            .record_active_session(None, &session_id, Some("/repo/app/"), Some("desktop"))
            .expect("record continuity");

        let global = store
            .get_global_continuity(None)
            .expect("global")
            .expect("global record");
        assert_eq!(
            global.active_session_id.as_deref(),
            Some(session_id.as_str())
        );
        assert_eq!(global.active_surface.as_deref(), Some("desktop"));

        let dir = store
            .get_dir_continuity(None, "/repo/app")
            .expect("dir")
            .expect("dir record");
        assert_eq!(dir.active_session_id.as_deref(), Some(session_id.as_str()));

        db.conn()
            .execute("DELETE FROM sessions WHERE id = ?1", [&session_id])
            .expect("delete session");
        let after_delete = store
            .get_global_continuity(None)
            .expect("global after delete")
            .expect("record remains with null session");
        assert_eq!(after_delete.active_session_id, None);
    }
}
