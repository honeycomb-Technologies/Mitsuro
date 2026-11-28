use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessageRecord {
    pub id: i64,
    pub role: String,
    pub content_json: String,
    pub created_at: String,
}

/// Classification of a node in a session's message tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageEntryKind {
    Message,
    Compaction,
    BranchSummary,
}

impl MessageEntryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Compaction => "compaction",
            Self::BranchSummary => "branch_summary",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "compaction" => Self::Compaction,
            "branch_summary" => Self::BranchSummary,
            _ => Self::Message,
        }
    }
}

/// One node in a session's append-only conversation tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTreeNode {
    pub id: i64,
    pub parent_message_id: Option<i64>,
    pub role: String,
    pub entry_kind: MessageEntryKind,
    pub compaction_checkpoint_id: Option<String>,
    pub preview: String,
    pub created_at: String,
    pub on_active_branch: bool,
    pub is_active_leaf: bool,
    pub is_branch_leaf: bool,
    pub depth: usize,
}

/// Complete conversation tree for `/tree` inspection and branching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTree {
    pub session_id: String,
    pub active_leaf_id: Option<i64>,
    pub active_branch_ids: Vec<i64>,
    pub leaf_ids: Vec<i64>,
    pub nodes: Vec<SessionTreeNode>,
}

/// Outcome of switching a session's active branch leaf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSwitchResult {
    pub session_id: String,
    pub previous_leaf_id: Option<i64>,
    pub active_leaf_id: i64,
    pub branch_summary_message_id: Option<i64>,
    pub active_message_count: usize,
}
