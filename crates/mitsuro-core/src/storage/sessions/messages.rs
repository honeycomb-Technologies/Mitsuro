use anyhow::Result;

use super::SessionManager;

impl SessionManager {
    /// Save a message to a session
    /// The content field stores JSON-serialized Vec<Content> for full fidelity
    pub fn save_message(&self, session_id: &str, role: &str, content_json: &str) -> Result<()> {
        super::super::messages::MessageStore::new(&self.db).save_message(
            session_id,
            role,
            content_json,
        )
    }

    pub fn queue_pending_steering(
        &self,
        session_id: &str,
        pending_id: &str,
        content_json: &str,
    ) -> Result<()> {
        super::super::messages::MessageStore::new(&self.db).queue_pending_steering(
            session_id,
            pending_id,
            content_json,
        )
    }

    pub fn queue_pending_steering_once(
        &self,
        session_id: &str,
        pending_id: &str,
        content_json: &str,
    ) -> Result<bool> {
        super::super::messages::MessageStore::new(&self.db).queue_pending_steering_once(
            session_id,
            pending_id,
            content_json,
        )
    }

    pub fn has_pending_steering(&self, session_id: &str, pending_id: &str) -> Result<bool> {
        super::super::messages::MessageStore::new(&self.db)
            .has_pending_steering(session_id, pending_id)
    }

    pub fn load_pending_steering(
        &self,
        session_id: &str,
        pending_id: &str,
    ) -> Result<Option<String>> {
        super::super::messages::MessageStore::new(&self.db)
            .load_pending_steering(session_id, pending_id)
    }

    pub fn promote_pending_steering(
        &self,
        session_id: &str,
        pending_id: &str,
    ) -> Result<Option<String>> {
        super::super::messages::MessageStore::new(&self.db)
            .promote_pending_steering(session_id, pending_id)
    }

    pub fn promote_pending_child_wake(
        &self,
        session_id: &str,
        pending_id: &str,
        launch_workspace: &std::path::Path,
    ) -> Result<Option<String>> {
        super::super::messages::MessageStore::new(&self.db).promote_pending_child_wake(
            session_id,
            pending_id,
            launch_workspace,
        )
    }

    pub fn promote_orphaned_pending_steering(&self, session_id: &str) -> Result<usize> {
        super::super::messages::MessageStore::new(&self.db)
            .promote_orphaned_pending_steering(session_id)
    }

    /// Replace every persisted message for a session with a new ordered set.
    pub fn replace_session_messages(
        &self,
        session_id: &str,
        messages: &[(String, String)],
    ) -> Result<()> {
        super::super::messages::MessageStore::new(&self.db)
            .replace_session_messages(session_id, messages)
    }

    /// Update the most recent message of a given role in a session
    pub fn update_last_message(
        &self,
        session_id: &str,
        role: &str,
        content_json: &str,
    ) -> Result<()> {
        super::super::messages::MessageStore::new(&self.db).update_last_message(
            session_id,
            role,
            content_json,
        )
    }

    /// Load all messages for a session (active branch)
    /// Returns (role, content_json) pairs where content_json can be deserialized to Vec<Content>
    pub fn load_session_messages(&self, session_id: &str) -> Result<Vec<(String, String)>> {
        super::super::messages::MessageStore::new(&self.db).load_session_messages(session_id)
    }

    /// Load the full conversation tree for a session (including pre-compaction
    /// nodes and sibling branches).
    pub fn load_session_tree(&self, session_id: &str) -> Result<super::super::SessionTree> {
        super::super::messages::MessageStore::new(&self.db).load_session_tree(session_id)
    }

    /// Switch the session's active branch leaf to `target_message_id`.
    /// When `branch_summary` is provided, appends a `branch_summary` handoff
    /// message directly under `target_message_id` and makes that the new leaf.
    pub fn switch_session_branch(
        &self,
        session_id: &str,
        target_message_id: i64,
        branch_summary: Option<&str>,
    ) -> Result<super::super::BranchSwitchResult> {
        super::super::messages::MessageStore::new(&self.db).switch_branch(
            session_id,
            target_message_id,
            branch_summary,
        )
    }

    /// Build a concise deterministic summary of turns on the currently active
    /// branch that would be abandoned when switching to `target_message_id`.
    pub fn summarize_abandoned_branch(
        &self,
        session_id: &str,
        target_message_id: i64,
    ) -> Result<Option<String>> {
        super::super::messages::MessageStore::new(&self.db)
            .summarize_abandoned_branch(session_id, target_message_id)
    }

    /// Generate a title from the first message content
    /// using the same zero-token, Unicode-safe contract as every client.
    pub fn generate_title_from_content(content: &str) -> String {
        crate::ai::derive_title(content)
    }
}
