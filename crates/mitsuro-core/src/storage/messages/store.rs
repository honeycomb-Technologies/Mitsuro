use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::ai::types::Content;
use crate::storage::database::Database;
use crate::storage::episodes::EpisodeStore;

use super::fts::upsert_message_fts_on_conn;
use super::model::{
    BranchSwitchResult, MessageEntryKind, SessionTree, SessionTreeNode, StoredMessageRecord,
};

const CHILD_WAKE_PENDING_PREFIX: &str = "child-wake-";
const MAX_TREE_WALK_DEPTH: usize = 10_000;
const MAX_BRANCH_SUMMARY_CHARS: usize = 1_500;
const MAX_NODE_PREVIEW_CHARS: usize = 120;

pub struct MessageStore<'a> {
    db: &'a Database,
}

impl<'a> MessageStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Expose FTS upsert for atomic core writers (such as tree compaction)
    /// that insert canonical message nodes directly inside an outer transaction.
    pub(crate) fn index_message_fts_on_conn(
        conn: &Connection,
        message_id: i64,
        session_id: &str,
        role: &str,
        content_json: &str,
        created_at: &str,
    ) -> Result<()> {
        upsert_message_fts_on_conn(conn, message_id, session_id, role, content_json, created_at)
    }

    /// Load canonical message records on the session's active branch in
    /// chronological order, stopping backward traversal at the active
    /// compaction node (inclusive) while preserving older tree ancestors.
    pub(crate) fn load_active_branch_records_on_conn(
        conn: &Connection,
        session_id: &str,
    ) -> Result<Vec<StoredMessageRecord>> {
        let active_leaf_id: Option<i64> = conn
            .query_row(
                "SELECT active_leaf_id FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();

        let Some(leaf_id) = active_leaf_id else {
            // Backwards-compatible fallback for empty sessions or legacy
            // fixtures that inserted raw rows without setting active_leaf_id.
            let mut stmt = conn.prepare(
                "SELECT id, role, content, created_at
                   FROM messages
                  WHERE session_id = ?1 AND role NOT LIKE 'pending_user:%'
                  ORDER BY id",
            )?;
            let rows = stmt.query_map([session_id], |row| {
                Ok(StoredMessageRecord {
                    id: row.get(0)?,
                    role: row.get(1)?,
                    content_json: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })?;
            return rows.collect::<Result<Vec<_>, _>>().map_err(Into::into);
        };

        let mut stmt = conn.prepare(
            "WITH RECURSIVE active_path(id, parent_message_id, role, content, created_at, entry_kind, depth) AS (
                 SELECT id, parent_message_id, role, content, created_at, entry_kind, 0
                   FROM messages
                  WHERE session_id = ?1
                    AND id = ?2
                    AND role NOT LIKE 'pending_user:%'
                 UNION ALL
                 SELECT m.id, m.parent_message_id, m.role, m.content, m.created_at, m.entry_kind, p.depth + 1
                   FROM messages m
                   JOIN active_path p ON m.id = p.parent_message_id
                  WHERE m.session_id = ?1
                    AND m.role NOT LIKE 'pending_user:%'
                    AND p.entry_kind != 'compaction'
                    AND p.depth < ?3
             )
             SELECT id, role, content, created_at
               FROM active_path
              ORDER BY depth DESC",
        )?;
        let rows = stmt.query_map(
            params![session_id, leaf_id, MAX_TREE_WALK_DEPTH as i64],
            |row| {
                Ok(StoredMessageRecord {
                    id: row.get(0)?,
                    role: row.get(1)?,
                    content_json: row.get(2)?,
                    created_at: row.get(3)?,
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Resolve the parent message ID for the next canonical append on
    /// `session_id`. If legacy raw-SQL rows exist without `active_leaf_id`,
    /// chain them linearly first so no historical message is orphaned.
    fn ensure_active_leaf_for_append(
        tx: &Transaction<'_>,
        session_id: &str,
    ) -> Result<Option<i64>> {
        let active_leaf_id: Option<i64> = tx
            .query_row(
                "SELECT active_leaf_id FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
        if active_leaf_id.is_some() {
            return Ok(active_leaf_id);
        }

        let existing_ids: Vec<(i64, Option<i64>)> = {
            let mut stmt = tx.prepare(
                "SELECT id, parent_message_id
                   FROM messages
                  WHERE session_id = ?1 AND role NOT LIKE 'pending_user:%'
                  ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([session_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut prev_id: Option<i64> = None;
        for (id, parent_id) in existing_ids {
            if parent_id.is_none() && prev_id.is_some() {
                tx.execute(
                    "UPDATE messages SET parent_message_id = ?1 WHERE id = ?2",
                    params![prev_id, id],
                )?;
            }
            prev_id = Some(id);
        }
        Ok(prev_id)
    }

    pub(crate) fn save_message_in_tx(
        tx: &Transaction<'_>,
        session_id: &str,
        role: &str,
        content_json: &str,
        now: &str,
    ) -> Result<i64> {
        let parent_id = Self::ensure_active_leaf_for_append(tx, session_id)?;
        tx.execute(
            "INSERT INTO messages (session_id, role, content, created_at, parent_message_id, entry_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, 'message')",
            params![session_id, role, content_json, now, parent_id],
        )?;
        let message_id = tx.last_insert_rowid();

        tx.execute(
            "UPDATE sessions SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![message_id, now, session_id],
        )?;
        Ok(message_id)
    }

    pub fn save_message(&self, session_id: &str, role: &str, content_json: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        if role.starts_with("pending_user:") {
            self.db.conn().execute(
                "INSERT INTO messages (session_id, role, content, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![session_id, role, content_json, now],
            )?;
            let message_id = self.db.conn().last_insert_rowid();
            self.db.conn().execute(
                "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
                params![now, session_id],
            )?;
            self.index_saved_message(session_id, message_id, role, content_json, &now);
            return Ok(());
        }

        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let message_id = Self::save_message_in_tx(&tx, session_id, role, content_json, &now)?;
        tx.commit()?;

        self.index_saved_message(session_id, message_id, role, content_json, &now);
        Ok(())
    }

    /// Commit canonical history and its next recovery state together. Search
    /// and recall are derived projections; neither participates in the commit.
    pub(crate) fn save_message_with_recovery(
        &self,
        session_id: &str,
        role: &str,
        content_json: &str,
        recovery_json: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let parent_id = Self::ensure_active_leaf_for_append(&tx, session_id)?;
        let inserted = tx.execute(
            "INSERT INTO messages (session_id, role, content, created_at, parent_message_id, entry_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, 'message')",
            params![session_id, role, content_json, now, parent_id],
        )?;
        ensure!(
            inserted == 1,
            "message not inserted for session {session_id}"
        );
        let message_id = tx.last_insert_rowid();
        let changed = tx.execute(
            "UPDATE sessions
                SET active_leaf_id = ?1, recovery_json = ?2, updated_at = ?3
              WHERE id = ?4",
            params![message_id, recovery_json, now, session_id],
        )?;
        ensure!(
            changed == 1,
            "recovery not updated for session {session_id}"
        );
        tx.commit()?;
        self.index_saved_message(session_id, message_id, role, content_json, &now);
        Ok(())
    }

    pub(crate) fn index_saved_message(
        &self,
        session_id: &str,
        message_id: i64,
        role: &str,
        content_json: &str,
        now: &str,
    ) {
        if let Err(error) = EpisodeStore::new(self.db).record_message(
            session_id,
            message_id,
            role,
            content_json,
            now,
        ) {
            tracing::warn!(
                session_id,
                message_id,
                error = %error,
                "Canonical message saved but episodic recall indexing failed"
            );
        }
        if let Err(error) = upsert_message_fts_on_conn(
            self.db.conn(),
            message_id,
            session_id,
            role,
            content_json,
            now,
        ) {
            tracing::warn!(
                session_id,
                message_id,
                error = %error,
                "Canonical message saved but messages_fts indexing failed"
            );
        }
    }

    /// Persist one canonical message for a session-scoped idempotency key and
    /// return its stable row id.
    ///
    /// The first committed payload is authoritative. A retry that supplies
    /// the same key adopts that row without replacing its role, content, or
    /// timestamp. Reserving the SQLite writer before the lookup makes the
    /// read/insert sequence deterministic across concurrent connections.
    pub fn save_message_once(
        &self,
        session_id: &str,
        role: &str,
        content_json: &str,
        idempotency_key: &str,
    ) -> Result<i64> {
        ensure!(
            !idempotency_key.trim().is_empty(),
            "message idempotency key is empty"
        );
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT id, role, content, created_at
                 FROM messages
                 WHERE session_id = ?1 AND idempotency_key = ?2",
                params![session_id, idempotency_key],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;

        let canonical = if let Some(existing) = existing {
            existing
        } else {
            let now = Utc::now().to_rfc3339();
            let parent_id = Self::ensure_active_leaf_for_append(&tx, session_id)?;
            tx.execute(
                "INSERT INTO messages (
                     session_id, role, content, created_at, idempotency_key,
                     parent_message_id, entry_kind
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'message')",
                params![
                    session_id,
                    role,
                    content_json,
                    now,
                    idempotency_key,
                    parent_id
                ],
            )?;
            let message_id = tx.last_insert_rowid();
            tx.execute(
                "UPDATE sessions SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![message_id, now, session_id],
            )?;
            (message_id, role.to_string(), content_json.to_string(), now)
        };
        tx.commit()?;

        // Re-indexing the adopted row is intentional: if a process died after
        // the canonical commit but before best-effort episode indexing, an
        // idempotent retry repairs that secondary projection.
        if let Err(error) = EpisodeStore::new(self.db).record_message(
            session_id,
            canonical.0,
            &canonical.1,
            &canonical.2,
            &canonical.3,
        ) {
            tracing::warn!(
                session_id,
                message_id = canonical.0,
                error = %error,
                "Idempotent canonical message saved but episodic recall indexing failed"
            );
        }
        if let Err(error) = upsert_message_fts_on_conn(
            self.db.conn(),
            canonical.0,
            session_id,
            &canonical.1,
            &canonical.2,
            &canonical.3,
        ) {
            tracing::warn!(
                session_id,
                message_id = canonical.0,
                error = %error,
                "Idempotent canonical message saved but messages_fts indexing failed"
            );
        }

        Ok(canonical.0)
    }

    /// Persist the assistant opening only if this conversation is still empty.
    ///
    /// The immediate transaction makes the emptiness check and insert one
    /// writer-serialized decision: if a user message commits first, the
    /// opening is rejected instead of appearing to answer a user who never saw
    /// it. A retry adopts only the same keyed assistant row, and only when it
    /// is still the session's first message.
    pub fn save_first_assistant_once(
        &self,
        session_id: &str,
        content_json: &str,
        idempotency_key: &str,
    ) -> Result<i64> {
        ensure!(
            !idempotency_key.trim().is_empty(),
            "message idempotency key is empty"
        );
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT id, role, content, created_at
                 FROM messages
                 WHERE session_id = ?1 AND idempotency_key = ?2",
                params![session_id, idempotency_key],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;

        let canonical = if let Some(existing) = existing {
            ensure!(
                existing.1 == "assistant",
                "first-assistant idempotency key belongs to a non-assistant message"
            );
            let earlier: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages
                 WHERE session_id = ?1 AND id < ?2",
                params![session_id, existing.0],
                |row| row.get(0),
            )?;
            ensure!(
                earlier == 0,
                "keyed assistant message is not the session's first message"
            );
            existing
        } else {
            let message_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )?;
            ensure!(
                message_count == 0,
                "session already has messages; refusing a late assistant opening"
            );
            let now = Utc::now().to_rfc3339();
            tx.execute(
                "INSERT INTO messages (
                     session_id, role, content, created_at, idempotency_key,
                     parent_message_id, entry_kind
                 ) VALUES (?1, 'assistant', ?2, ?3, ?4, NULL, 'message')",
                params![session_id, content_json, now, idempotency_key],
            )?;
            let message_id = tx.last_insert_rowid();
            tx.execute(
                "UPDATE sessions SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![message_id, now, session_id],
            )?;
            (
                message_id,
                "assistant".to_string(),
                content_json.to_string(),
                now,
            )
        };
        tx.commit()?;

        if let Err(error) = EpisodeStore::new(self.db).record_message(
            session_id,
            canonical.0,
            &canonical.1,
            &canonical.2,
            &canonical.3,
        ) {
            tracing::warn!(
                session_id,
                message_id = canonical.0,
                error = %error,
                "First assistant message saved but episodic recall indexing failed"
            );
        }
        if let Err(error) = upsert_message_fts_on_conn(
            self.db.conn(),
            canonical.0,
            session_id,
            &canonical.1,
            &canonical.2,
            &canonical.3,
        ) {
            tracing::warn!(
                session_id,
                message_id = canonical.0,
                error = %error,
                "First assistant message saved but messages_fts indexing failed"
            );
        }

        Ok(canonical.0)
    }

    /// Load the canonical message reserved by a session-scoped idempotency
    /// key without exposing the underlying database connection to callers.
    pub fn load_message_by_idempotency_key(
        &self,
        session_id: &str,
        idempotency_key: &str,
    ) -> Result<Option<StoredMessageRecord>> {
        ensure!(
            !idempotency_key.trim().is_empty(),
            "message idempotency key is empty"
        );
        self.db
            .conn()
            .query_row(
                "SELECT id, role, content, created_at
                 FROM messages
                 WHERE session_id = ?1 AND idempotency_key = ?2",
                params![session_id, idempotency_key],
                |row| {
                    Ok(StoredMessageRecord {
                        id: row.get(0)?,
                        role: row.get(1)?,
                        content_json: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Durably queue a live steering message without exposing it as canonical
    /// model history until the active run reaches a safe boundary.
    pub fn queue_pending_steering(
        &self,
        session_id: &str,
        pending_id: &str,
        content_json: &str,
    ) -> Result<()> {
        self.save_message(
            session_id,
            &format!("pending_user:{pending_id}"),
            content_json,
        )
    }

    /// Atomically queue one durable steering input and retain a compact
    /// receipt after promotion. Returns `false` when this session has already
    /// accepted the same pending ID, including after the pending row became a
    /// canonical user message.
    pub fn queue_pending_steering_once(
        &self,
        session_id: &str,
        pending_id: &str,
        content_json: &str,
    ) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO steering_idempotency (session_id, pending_id, created_at)
             VALUES (?1, ?2, ?3)",
            params![session_id, pending_id, now],
        )?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(false);
        }

        tx.execute(
            "INSERT INTO messages (session_id, role, content, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                session_id,
                format!("pending_user:{pending_id}"),
                content_json,
                now
            ],
        )?;
        tx.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )?;
        tx.commit()?;

        Ok(true)
    }

    pub fn has_pending_steering(&self, session_id: &str, pending_id: &str) -> Result<bool> {
        Ok(self
            .load_pending_steering(session_id, pending_id)?
            .is_some())
    }

    pub fn load_pending_steering(
        &self,
        session_id: &str,
        pending_id: &str,
    ) -> Result<Option<String>> {
        let role = format!("pending_user:{pending_id}");
        self.db
            .conn()
            .query_row(
                "SELECT content FROM messages
                 WHERE session_id = ?1 AND role = ?2
                 LIMIT 1",
                params![session_id, role],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Atomically move a durable steering message to the end of canonical
    /// user history. Returning `None` makes duplicate delivery idempotent.
    pub fn promote_pending_steering(
        &self,
        session_id: &str,
        pending_id: &str,
    ) -> Result<Option<String>> {
        ensure!(
            !pending_id.starts_with(CHILD_WAKE_PENDING_PREFIX),
            "child completion steering requires workspace-authorized promotion"
        );
        self.promote_pending_steering_inner(session_id, pending_id, None)
    }

    /// Promote a child completion only while its durable launch workspace is
    /// still the parent session's active project. The workspace comparison is
    /// performed inside the same immediate transaction as canonicalization so
    /// a concurrent project switch cannot race the authority check.
    pub fn promote_pending_child_wake(
        &self,
        session_id: &str,
        pending_id: &str,
        launch_workspace: &Path,
    ) -> Result<Option<String>> {
        ensure!(
            pending_id.starts_with(CHILD_WAKE_PENDING_PREFIX),
            "workspace-authorized promotion is reserved for child completions"
        );
        self.promote_pending_steering_inner(session_id, pending_id, Some(launch_workspace))
    }

    fn promote_pending_steering_inner(
        &self,
        session_id: &str,
        pending_id: &str,
        launch_workspace: Option<&Path>,
    ) -> Result<Option<String>> {
        let role = format!("pending_user:{pending_id}");
        let now = Utc::now().to_rfc3339();
        // Reserve the writer before reading the pending row. With a deferred
        // transaction another connection can commit after this read, making
        // the read snapshot impossible to upgrade and surfacing an immediate
        // SQLITE_BUSY_SNAPSHOT despite the connection busy timeout.
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let content = tx
            .query_row(
                "SELECT content FROM messages WHERE session_id = ?1 AND role = ?2 LIMIT 1",
                params![session_id, role],
                |row| row.get::<_, String>(0),
            )
            .optional()?;

        let Some(content) = content else {
            tx.commit()?;
            return Ok(None);
        };

        if let Some(launch_workspace) = launch_workspace {
            let (project_dir, working_dir, session_type) = tx
                .query_row(
                    "SELECT project_dir, working_dir, session_type
                       FROM sessions
                      WHERE id = ?1",
                    [session_id],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?
                .context("child completion parent session no longer exists")?;
            ensure!(
                matches!(session_type.as_str(), "chat" | "code"),
                "child completion cannot promote into a Hive-owned session"
            );
            let current_workspace = project_dir
                .as_deref()
                .or(working_dir.as_deref())
                .context("child completion parent session has no current project workspace")?;
            let current_workspace = Path::new(current_workspace)
                .canonicalize()
                .context("canonicalizing child completion parent workspace")?;
            let launch_workspace = launch_workspace
                .canonicalize()
                .context("canonicalizing child completion launch workspace")?;
            let workspace_authorized = current_workspace == launch_workspace
                || (launch_workspace.parent().is_some()
                    && current_workspace.starts_with(&launch_workspace));
            ensure!(
                workspace_authorized,
                "child completion parent session project no longer matches its durable launch workspace"
            );
        }

        let parent_id = Self::ensure_active_leaf_for_append(&tx, session_id)?;
        tx.execute(
            "DELETE FROM messages WHERE session_id = ?1 AND role = ?2",
            params![session_id, role],
        )?;
        tx.execute(
            "INSERT INTO messages (session_id, role, content, created_at, parent_message_id, entry_kind)
             VALUES (?1, 'user', ?2, ?3, ?4, 'message')",
            params![session_id, content, now, parent_id],
        )?;
        let promoted_message_id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE sessions SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![promoted_message_id, now, session_id],
        )?;
        tx.commit()?;

        if let Err(error) = EpisodeStore::new(self.db).record_message(
            session_id,
            promoted_message_id,
            "user",
            &content,
            &now,
        ) {
            tracing::warn!(
                session_id,
                message_id = promoted_message_id,
                error = %error,
                "Promoted steering saved but episodic recall indexing failed"
            );
        }
        if let Err(error) = upsert_message_fts_on_conn(
            self.db.conn(),
            promoted_message_id,
            session_id,
            "user",
            &content,
            &now,
        ) {
            tracing::warn!(
                session_id,
                message_id = promoted_message_id,
                error = %error,
                "Promoted steering saved but messages_fts indexing failed"
            );
        }

        Ok(Some(content))
    }

    /// Recover steering accepted by a run that exited before it could reach a
    /// safe boundary. Callers must hold the session run lock. Pending messages
    /// are moved to the canonical tail because the interrupted run may have
    /// persisted its final assistant message after the steering was staged.
    /// Child completions are intentionally excluded: they carry a durable
    /// launch-workspace authority that ordinary chat recovery cannot approve.
    /// The child-wake controller promotes them through the guarded path above.
    pub fn promote_orphaned_pending_steering(&self, session_id: &str) -> Result<usize> {
        let now = Utc::now().to_rfc3339();
        // This read-then-write sequence must reserve the writer up front; see
        // `promote_pending_steering` for the WAL snapshot-upgrade race.
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;
        let pending = {
            let mut stmt = tx.prepare(
                "SELECT content FROM messages
                 WHERE session_id = ?1
                   AND role LIKE 'pending_user:%'
                   AND role NOT LIKE 'pending_user:child-wake-%'
                 ORDER BY id",
            )?;
            let rows = stmt.query_map([session_id], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        if pending.is_empty() {
            tx.commit()?;
            return Ok(0);
        }

        let mut parent_id = Self::ensure_active_leaf_for_append(&tx, session_id)?;
        tx.execute(
            "DELETE FROM messages
             WHERE session_id = ?1
               AND role LIKE 'pending_user:%'
               AND role NOT LIKE 'pending_user:child-wake-%'",
            [session_id],
        )?;
        let mut promoted = Vec::with_capacity(pending.len());
        for content in &pending {
            tx.execute(
                "INSERT INTO messages (session_id, role, content, created_at, parent_message_id, entry_kind)
                 VALUES (?1, 'user', ?2, ?3, ?4, 'message')",
                params![session_id, content, now, parent_id],
            )?;
            let inserted_id = tx.last_insert_rowid();
            parent_id = Some(inserted_id);
            promoted.push((inserted_id, content.clone()));
        }
        tx.execute(
            "UPDATE sessions SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![parent_id, now, session_id],
        )?;
        tx.commit()?;

        for (message_id, content) in promoted {
            if let Err(error) = EpisodeStore::new(self.db)
                .record_message(session_id, message_id, "user", &content, &now)
            {
                tracing::warn!(
                    session_id,
                    message_id,
                    error = %error,
                    "Recovered steering saved but episodic recall indexing failed"
                );
            }
            if let Err(error) = upsert_message_fts_on_conn(
                self.db.conn(),
                message_id,
                session_id,
                "user",
                &content,
                &now,
            ) {
                tracing::warn!(
                    session_id,
                    message_id,
                    error = %error,
                    "Recovered steering saved but messages_fts indexing failed"
                );
            }
        }

        Ok(pending.len())
    }

    pub fn replace_session_messages(
        &self,
        session_id: &str,
        messages: &[(String, String)],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        // Preserve pending rows and replace canonical history from one stable
        // writer snapshot. A deferred transaction can lose its write upgrade
        // when the scheduler commits between the SELECT and DELETE.
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;

        let pending = {
            let mut stmt = tx.prepare(
                "SELECT role, content, created_at FROM messages
                 WHERE session_id = ?1 AND role LIKE 'pending_user:%'
                 ORDER BY id",
            )?;
            let rows = stmt.query_map([session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        tx.execute(
            "UPDATE sessions SET active_leaf_id = NULL WHERE id = ?1",
            [session_id],
        )?;
        tx.execute("DELETE FROM messages WHERE session_id = ?1", [session_id])?;

        let mut inserted_for_fts = Vec::with_capacity(messages.len());
        let mut parent_id: Option<i64> = None;
        for (role, content_json) in messages {
            tx.execute(
                "INSERT INTO messages (session_id, role, content, created_at, parent_message_id, entry_kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'message')",
                params![session_id, role, content_json, now, parent_id],
            )?;
            let inserted_id = tx.last_insert_rowid();
            parent_id = Some(inserted_id);
            inserted_for_fts.push((inserted_id, role.clone(), content_json.clone()));
        }

        // Staged steering remains non-canonical and follows the replaced
        // history. Its eventual promotion will therefore append at the exact
        // next safe boundary instead of leaking into compacted history.
        for (role, content_json, created_at) in pending {
            tx.execute(
                "INSERT INTO messages (session_id, role, content, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![session_id, role, content_json, created_at],
            )?;
        }

        tx.execute(
            "UPDATE sessions SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![parent_id, now, session_id],
        )?;
        tx.commit()?;

        for (message_id, role, content_json) in inserted_for_fts {
            if let Err(error) = upsert_message_fts_on_conn(
                self.db.conn(),
                message_id,
                session_id,
                &role,
                &content_json,
                &now,
            ) {
                tracing::warn!(
                    session_id,
                    message_id,
                    error = %error,
                    "Replaced message saved but messages_fts indexing failed"
                );
            }
        }

        Ok(())
    }

    pub fn load_session_messages(&self, session_id: &str) -> Result<Vec<(String, String)>> {
        self.load_session_messages_paginated(session_id, 0, None)
    }

    pub fn load_session_message_records(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredMessageRecord>> {
        Self::load_active_branch_records_on_conn(self.db.conn(), session_id)
    }

    pub fn load_session_messages_paginated(
        &self,
        session_id: &str,
        offset: usize,
        limit: Option<usize>,
    ) -> Result<Vec<(String, String)>> {
        let records = Self::load_active_branch_records_on_conn(self.db.conn(), session_id)?;
        let iter = records.into_iter().skip(offset);
        let pairs = match limit {
            Some(limit_value) => iter
                .take(limit_value)
                .map(|record| (record.role, record.content_json))
                .collect(),
            None => iter
                .map(|record| (record.role, record.content_json))
                .collect(),
        };
        Ok(pairs)
    }

    pub fn get_message_count(&self, session_id: &str) -> Result<usize> {
        Ok(Self::load_active_branch_records_on_conn(self.db.conn(), session_id)?.len())
    }

    pub fn update_last_message(
        &self,
        session_id: &str,
        role: &str,
        content_json: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let active_records = Self::load_active_branch_records_on_conn(self.db.conn(), session_id)?;
        let message = active_records
            .into_iter()
            .rev()
            .find(|record| record.role == role)
            .map(|record| (record.id, record.created_at));
        let Some((message_id, created_at)) = message else {
            anyhow::bail!(
                "No {} message found to update in session {}",
                role,
                session_id
            );
        };
        self.db.conn().execute(
            "UPDATE messages SET content = ?1 WHERE id = ?2",
            params![content_json, message_id],
        )?;
        self.db.conn().execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )?;
        if let Err(error) = EpisodeStore::new(self.db).record_message(
            session_id,
            message_id,
            role,
            content_json,
            &created_at,
        ) {
            tracing::warn!(
                session_id,
                message_id,
                error = %error,
                "Edited canonical message saved but episodic recall indexing failed"
            );
        }
        if let Err(error) = upsert_message_fts_on_conn(
            self.db.conn(),
            message_id,
            session_id,
            role,
            content_json,
            &created_at,
        ) {
            tracing::warn!(
                session_id,
                message_id,
                error = %error,
                "Edited canonical message saved but messages_fts indexing failed"
            );
        }
        Ok(())
    }

    pub fn delete_session_messages(&self, session_id: &str) -> Result<()> {
        self.db.conn().execute(
            "UPDATE sessions SET active_leaf_id = NULL WHERE id = ?1",
            [session_id],
        )?;
        self.db
            .conn()
            .execute("DELETE FROM messages WHERE session_id = ?1", [session_id])?;
        Ok(())
    }

    /// Load the full conversation tree for a session (including pre-compaction
    /// ancestors and inactive sibling branches) for `/tree` inspection.
    pub fn load_session_tree(&self, session_id: &str) -> Result<SessionTree> {
        struct RawNode {
            id: i64,
            parent_message_id: Option<i64>,
            role: String,
            content_json: String,
            created_at: String,
            entry_kind: MessageEntryKind,
            compaction_checkpoint_id: Option<String>,
        }

        let raw_nodes: Vec<RawNode> = {
            let mut stmt = self.db.conn().prepare(
                "SELECT id, parent_message_id, role, content, created_at, entry_kind, compaction_checkpoint_id
                   FROM messages
                  WHERE session_id = ?1 AND role NOT LIKE 'pending_user:%'
                  ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([session_id], |row| {
                let kind_str: String = row.get(5)?;
                Ok(RawNode {
                    id: row.get(0)?,
                    parent_message_id: row.get(1)?,
                    role: row.get(2)?,
                    content_json: row.get(3)?,
                    created_at: row.get(4)?,
                    entry_kind: MessageEntryKind::from_db(&kind_str),
                    compaction_checkpoint_id: row.get(6)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let active_branch = Self::load_active_branch_records_on_conn(self.db.conn(), session_id)?;
        let active_branch_ids: Vec<i64> = active_branch.iter().map(|record| record.id).collect();
        let active_branch_set: HashSet<i64> = active_branch_ids.iter().copied().collect();
        let active_leaf_id = self
            .db
            .conn()
            .query_row(
                "SELECT active_leaf_id FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten()
            .or_else(|| active_branch_ids.last().copied());

        let mut parent_map: HashMap<i64, Option<i64>> = HashMap::with_capacity(raw_nodes.len());
        let mut has_child: HashSet<i64> = HashSet::new();
        for node in &raw_nodes {
            parent_map.insert(node.id, node.parent_message_id);
            if let Some(parent_id) = node.parent_message_id {
                has_child.insert(parent_id);
            }
        }

        let mut leaf_ids = Vec::new();
        let mut nodes = Vec::with_capacity(raw_nodes.len());
        for raw in raw_nodes {
            let is_branch_leaf = !has_child.contains(&raw.id);
            if is_branch_leaf {
                leaf_ids.push(raw.id);
            }
            let depth = compute_node_depth(raw.id, &parent_map);
            nodes.push(SessionTreeNode {
                id: raw.id,
                parent_message_id: raw.parent_message_id,
                role: raw.role,
                entry_kind: raw.entry_kind,
                compaction_checkpoint_id: raw.compaction_checkpoint_id,
                preview: build_node_preview(&raw.content_json),
                created_at: raw.created_at,
                on_active_branch: active_branch_set.contains(&raw.id),
                is_active_leaf: active_leaf_id == Some(raw.id),
                is_branch_leaf,
                depth,
            });
        }

        Ok(SessionTree {
            session_id: session_id.to_string(),
            active_leaf_id,
            active_branch_ids,
            leaf_ids,
            nodes,
        })
    }

    /// Build a deterministic summary of turns on the current active branch
    /// that lie after its lowest common ancestor with `target_message_id`.
    pub fn summarize_abandoned_branch(
        &self,
        session_id: &str,
        target_message_id: i64,
    ) -> Result<Option<String>> {
        let tree = self.load_session_tree(session_id)?;
        let Some(current_leaf) = tree.active_leaf_id else {
            return Ok(None);
        };
        if current_leaf == target_message_id {
            return Ok(None);
        }

        let by_id: HashMap<i64, &SessionTreeNode> =
            tree.nodes.iter().map(|node| (node.id, node)).collect();
        if !by_id.contains_key(&target_message_id) {
            return Ok(None);
        }

        let target_ancestors = collect_ancestor_set(target_message_id, &by_id);
        let mut abandoned: Vec<&SessionTreeNode> = Vec::new();
        let mut cursor = Some(current_leaf);
        let mut guard = 0usize;
        while let Some(id) = cursor {
            if target_ancestors.contains(&id) || guard >= MAX_TREE_WALK_DEPTH {
                break;
            }
            guard += 1;
            let Some(node) = by_id.get(&id).copied() else {
                break;
            };
            abandoned.push(node);
            cursor = node.parent_message_id;
        }

        if abandoned.is_empty() {
            return Ok(None);
        }
        abandoned.reverse();

        let mut summary = String::new();
        for node in abandoned {
            let line = format!("- [{} #{}] {}\n", node.role, node.id, node.preview);
            if summary.len() + line.len() > MAX_BRANCH_SUMMARY_CHARS {
                summary.push_str("- ...(additional branch turns omitted)\n");
                break;
            }
            summary.push_str(&line);
        }
        let trimmed = summary.trim().to_string();
        Ok((!trimmed.is_empty()).then_some(trimmed))
    }

    /// Switch the active leaf of `session_id` to `target_message_id` (or to a
    /// newly appended `branch_summary` handoff node parented at `target_message_id`).
    pub fn switch_branch(
        &self,
        session_id: &str,
        target_message_id: i64,
        branch_summary: Option<&str>,
    ) -> Result<BranchSwitchResult> {
        let now = Utc::now().to_rfc3339();
        let tx = Transaction::new_unchecked(self.db.conn(), TransactionBehavior::Immediate)?;

        let target_exists: bool = tx
            .query_row(
                "SELECT 1
                   FROM messages
                  WHERE session_id = ?1
                    AND id = ?2
                    AND role NOT LIKE 'pending_user:%'
                  LIMIT 1",
                params![session_id, target_message_id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        ensure!(
            target_exists,
            "Target message {target_message_id} not found in session {session_id}"
        );

        let previous_leaf_id: Option<i64> = tx
            .query_row(
                "SELECT active_leaf_id FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();

        let summary_text = branch_summary
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let (new_leaf_id, branch_summary_message_id, summary_content_json) =
            if let Some(summary) = summary_text {
                let content = vec![Content::text(format!(
                    "[BRANCH SUMMARY FROM PREVIOUS PATH]\n{summary}"
                ))];
                let content_json = serde_json::to_string(&content)?;
                tx.execute(
                    "INSERT INTO messages (
                        session_id, role, content, created_at, parent_message_id, entry_kind
                     ) VALUES (?1, 'user', ?2, ?3, ?4, 'branch_summary')",
                    params![session_id, content_json, now, target_message_id],
                )?;
                let inserted_id = tx.last_insert_rowid();
                (inserted_id, Some(inserted_id), Some(content_json))
            } else {
                (target_message_id, None, None)
            };

        let updated = tx.execute(
            "UPDATE sessions
                SET active_leaf_id = ?1, recovery_json = NULL, updated_at = ?2
              WHERE id = ?3",
            params![new_leaf_id, now, session_id],
        )?;
        ensure!(updated == 1, "Session {session_id} not found");

        let active_message_count = Self::load_active_branch_records_on_conn(&tx, session_id)?.len();
        tx.commit()?;

        if let (Some(summary_id), Some(content_json)) =
            (branch_summary_message_id, summary_content_json)
        {
            self.index_saved_message(session_id, summary_id, "user", &content_json, &now);
        }

        Ok(BranchSwitchResult {
            session_id: session_id.to_string(),
            previous_leaf_id,
            active_leaf_id: new_leaf_id,
            branch_summary_message_id,
            active_message_count,
        })
    }
}

fn compute_node_depth(node_id: i64, parent_map: &HashMap<i64, Option<i64>>) -> usize {
    let mut depth = 0usize;
    let mut cursor = parent_map.get(&node_id).copied().flatten();
    let mut visited = HashSet::new();
    visited.insert(node_id);
    while let Some(parent_id) = cursor {
        if !visited.insert(parent_id) || depth >= MAX_TREE_WALK_DEPTH {
            break;
        }
        depth += 1;
        cursor = parent_map.get(&parent_id).copied().flatten();
    }
    depth
}

fn collect_ancestor_set(start_id: i64, by_id: &HashMap<i64, &SessionTreeNode>) -> HashSet<i64> {
    let mut ancestors = HashSet::new();
    let mut cursor = Some(start_id);
    let mut guard = 0usize;
    while let Some(id) = cursor {
        if !ancestors.insert(id) || guard >= MAX_TREE_WALK_DEPTH {
            break;
        }
        guard += 1;
        cursor = by_id.get(&id).and_then(|node| node.parent_message_id);
    }
    ancestors
}

fn build_node_preview(content_json: &str) -> String {
    let extracted = match serde_json::from_str::<Vec<Content>>(content_json) {
        Ok(blocks) => {
            let mut parts = Vec::new();
            for block in &blocks {
                match block {
                    Content::Text { text, .. } => {
                        if !text.trim().is_empty() {
                            parts.push(text.trim().to_string());
                        }
                    }
                    Content::ToolUse { name, .. } => parts.push(format!("[tool: {name}]")),
                    Content::ToolResult { is_error, .. } => {
                        if is_error.unwrap_or(false) {
                            parts.push("[tool_error]".to_string());
                        } else {
                            parts.push("[tool_result]".to_string());
                        }
                    }
                    Content::Image { .. } => parts.push("[image]".to_string()),
                    Content::Document { .. } => parts.push("[document]".to_string()),
                    Content::Thinking { .. } | Content::RedactedThinking { .. } => {}
                }
                if !parts.is_empty() {
                    break;
                }
            }
            parts.join(" ")
        }
        Err(_) => content_json.trim().to_string(),
    };

    let single_line = extracted.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= MAX_NODE_PREVIEW_CHARS {
        single_line
    } else {
        let prefix: String = single_line
            .chars()
            .take(MAX_NODE_PREVIEW_CHARS.saturating_sub(3))
            .collect();
        format!("{prefix}...")
    }
}

#[cfg(test)]
mod tree_tests {
    use super::*;
    use crate::storage::SessionManager;

    fn text_json(text: &str) -> String {
        serde_json::to_string(&vec![Content::text(text.to_string())]).unwrap()
    }

    #[test]
    fn tree_branching_preserves_siblings_and_supports_branch_summary_handoff() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let db = Database::new(&temp_dir.path().join("tree.db")).expect("db");
        let sessions = SessionManager::new(db);
        let session_id = sessions
            .create_session("Tree Session", None, None)
            .expect("session");

        sessions
            .save_message(&session_id, "user", &text_json("Root prompt"))
            .unwrap();
        sessions
            .save_message(&session_id, "assistant", &text_json("Initial plan"))
            .unwrap();
        sessions
            .save_message(&session_id, "user", &text_json("Try approach A"))
            .unwrap();
        sessions
            .save_message(
                &session_id,
                "assistant",
                &text_json("Approach A failed on X"),
            )
            .unwrap();

        let tree_a = sessions.load_session_tree(&session_id).expect("tree A");
        assert_eq!(tree_a.nodes.len(), 4);
        assert_eq!(tree_a.leaf_ids.len(), 1);
        let branch_point_id = tree_a.nodes[1].id;

        let summary = sessions
            .summarize_abandoned_branch(&session_id, branch_point_id)
            .expect("summary")
            .expect("non-empty summary");
        assert!(summary.contains("Approach A failed on X"));

        let switched = sessions
            .switch_session_branch(&session_id, branch_point_id, Some(&summary))
            .expect("switch with summary");
        assert!(switched.branch_summary_message_id.is_some());
        assert_eq!(switched.active_message_count, 3);

        sessions
            .save_message(&session_id, "user", &text_json("Try approach B"))
            .unwrap();
        let active_b = sessions.load_session_messages(&session_id).unwrap();
        assert_eq!(active_b.len(), 4);
        assert!(active_b[2].1.contains("BRANCH SUMMARY FROM PREVIOUS PATH"));
        assert!(active_b[3].1.contains("Try approach B"));

        // Both branch leaves remain preserved in the full tree.
        let tree_b = sessions.load_session_tree(&session_id).expect("tree B");
        assert_eq!(tree_b.nodes.len(), 6);
        assert_eq!(tree_b.leaf_ids.len(), 2);

        // Switching back to the original leaf restores Approach A intact.
        let original_leaf = tree_a.active_leaf_id.unwrap();
        sessions
            .switch_session_branch(&session_id, original_leaf, None)
            .expect("switch back to A");
        let active_a = sessions.load_session_messages(&session_id).unwrap();
        assert_eq!(active_a.len(), 4);
        assert!(active_a[3].1.contains("Approach A failed on X"));
    }
}
