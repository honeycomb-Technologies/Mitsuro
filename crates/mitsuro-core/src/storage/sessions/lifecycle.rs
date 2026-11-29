use anyhow::Result;
use rusqlite::params;

use super::SessionManager;

impl SessionManager {
    /// Delete a session and all its messages
    pub fn delete_session(&self, session_id: &str) -> Result<()> {
        // Cascade-delete contained delegated subagent children so deleting a
        // parent never orphans child agent threads into the top-level sidebar.
        let child_ids: Vec<String> = {
            let mut stmt = self.db.conn().prepare(
                "SELECT id FROM sessions
                 WHERE parent_session_id = ?1
                   AND NOT EXISTS (SELECT 1 FROM pinch_metadata pm WHERE pm.target_session_id = sessions.id)",
            )?;
            let rows = stmt.query_map(params![session_id], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for child_id in child_ids {
            self.delete_session(&child_id)?;
        }

        // Preserve standalone pinch continuation targets by detaching their
        // parent reference before removing the source session.
        self.db.conn().execute(
            "UPDATE sessions SET parent_session_id = NULL WHERE parent_session_id = ?1",
            params![session_id],
        )?;

        // Clear pinch_metadata references
        self.db.conn().execute(
            "DELETE FROM pinch_metadata WHERE source_session_id = ?1 OR target_session_id = ?1",
            params![session_id],
        )?;

        // Clear file_activity for this session
        self.db.conn().execute(
            "DELETE FROM file_activity WHERE session_id = ?1",
            params![session_id],
        )?;

        // Clear block_ui_state for this session
        self.db.conn().execute(
            "DELETE FROM block_ui_state WHERE session_id = ?1",
            params![session_id],
        )?;

        // Messages will be deleted via ON DELETE CASCADE
        self.db
            .conn()
            .execute("DELETE FROM sessions WHERE id = ?1", params![session_id])?;

        tracing::info!(session_id = %session_id, "Session deleted from database");
        Ok(())
    }
}
