//! Message persistence storage
//!
//! Handles saving and loading messages for sessions.

mod fts;
mod model;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use fts::rebuild_message_fts_on_conn;
pub use fts::{search_threads_fts, ThreadSearchHit, ThreadSearchQuery};
pub use model::{
    BranchSwitchResult, MessageEntryKind, SessionTree, SessionTreeNode, StoredMessageRecord,
};
pub use store::MessageStore;
