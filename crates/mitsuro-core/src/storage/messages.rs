//! Message persistence storage
//!
//! Handles saving and loading messages for sessions.

mod fts;
mod model;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use fts::upsert_message_fts_on_conn;
pub use fts::{search_threads_fts, ThreadSearchHit, ThreadSearchQuery};
pub use model::StoredMessageRecord;
pub use store::MessageStore;
