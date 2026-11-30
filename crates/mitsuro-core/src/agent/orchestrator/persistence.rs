use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::agent::context_ledger::ContextLedger;
use crate::ai::types::{ModelMessage, Role};
use crate::storage::{DatabasePool, SessionManager, SessionRecoveryState};

const MAX_POOLED_DB_PATHS: usize = 16;
const ORCHESTRATOR_POOL_MAX_IDLE: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(not(unix))]
    len: u64,
}

impl FileIdentity {
    fn from_path(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some(Self {
                dev: metadata.dev(),
                ino: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            Some(Self {
                len: metadata.len(),
            })
        }
    }
}

struct CachedPoolEntry {
    identity: FileIdentity,
    pool: DatabasePool,
    last_used: Instant,
}

fn db_pool_cache() -> &'static Mutex<HashMap<PathBuf, CachedPoolEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedPoolEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pooled_database_for_path(db_path: &Path) -> anyhow::Result<DatabasePool> {
    let key = db_path.to_path_buf();
    let current_identity = FileIdentity::from_path(db_path);

    if let Some(ref identity) = current_identity {
        let mut cache = db_pool_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.get_mut(&key) {
            if entry.identity == *identity {
                entry.last_used = Instant::now();
                return Ok(entry.pool.clone());
            }
            cache.remove(&key);
        }
    }

    let pool = DatabasePool::with_max_idle(db_path, ORCHESTRATOR_POOL_MAX_IDLE)?;
    if let Some(identity) = FileIdentity::from_path(db_path) {
        let mut cache = db_pool_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() >= MAX_POOLED_DB_PATHS && !cache.contains_key(&key) {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(path, _)| path.clone())
            {
                cache.remove(&oldest_key);
            }
        }
        cache.insert(
            key,
            CachedPoolEntry {
                identity,
                pool: pool.clone(),
                last_used: Instant::now(),
            },
        );
    }
    Ok(pool)
}

fn with_pooled_session_manager<T>(
    db_path: &Path,
    f: impl FnOnce(&SessionManager) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    pooled_database_for_path(db_path)?.with_session_manager(f)
}

/// Commit a canonical user or assistant message before emitting terminal client
/// events ("commit before display"). Propagates serialization or SQLite errors.
pub(super) fn save_message_required(
    db_path: &Path,
    session_id: &str,
    message: &ModelMessage,
) -> anyhow::Result<()> {
    let role = match message.role {
        Role::User => "user",
        Role::Assistant => "assistant",
        _ => return Ok(()),
    };
    let json = serde_json::to_string(&message.content)?;
    with_pooled_session_manager(db_path, |session_manager| {
        session_manager.save_message(session_id, role, &json)
    })
}

pub(super) fn save_message(db_path: &Path, session_id: &str, message: &ModelMessage) {
    if let Err(error) = save_message_required(db_path, session_id, message) {
        tracing::error!(session_id = %session_id, "Failed to save message: {}", error);
    }
}

pub(super) fn persist_context_state(db_path: &Path, session_id: &str, ledger: &ContextLedger) {
    let ledger_json = match serde_json::to_string(&ledger.persistence_record()) {
        Ok(json) => json,
        Err(e) => {
            tracing::warn!(
                session_id = %session_id,
                "Failed to serialize context ledger snapshot: {}", e,
            );
            return;
        }
    };

    let continuation_json = match serde_json::to_string(&ledger.continuation_contract()) {
        Ok(json) => json,
        Err(e) => {
            tracing::warn!(
                session_id = %session_id,
                "Failed to serialize continuation contract: {}", e,
            );
            return;
        }
    };

    if let Err(e) = with_pooled_session_manager(db_path, |session_manager| {
        session_manager.update_context_continuation_state(
            session_id,
            &ledger_json,
            &continuation_json,
        )
    }) {
        tracing::warn!(
            session_id = %session_id,
            "Failed to persist context continuation state: {}", e,
        );
    }
}

pub(super) fn persist_recovery_state(
    db_path: &Path,
    session_id: &str,
    recovery: &SessionRecoveryState,
) {
    update_recovery_state(db_path, session_id, Some(recovery));
}

/// The call (or its results) and the corresponding restart decision are one
/// durability boundary. Never resume the loop on a partial write.
pub(super) fn persist_tool_checkpoint(
    db_path: &Path,
    session_id: &str,
    message: &ModelMessage,
    recovery: Option<&SessionRecoveryState>,
) -> anyhow::Result<()> {
    let role = match message.role {
        Role::Assistant => "assistant",
        Role::User => "user",
        _ => anyhow::bail!("invalid tool checkpoint role"),
    };
    let content_json = serde_json::to_string(&message.content)?;
    let recovery_json = recovery.map(serde_json::to_string).transpose()?;
    let pool = pooled_database_for_path(db_path)?;
    let db = pool.get()?;
    crate::storage::MessageStore::new(&db).save_message_with_recovery(
        session_id,
        role,
        &content_json,
        recovery_json.as_deref(),
    )
}

pub(super) fn clear_recovery_state(db_path: &Path, session_id: &str) {
    update_recovery_state(db_path, session_id, None);
}

pub(super) fn save_title_if_auto_replaceable(
    db_path: &Path,
    session_id: &str,
    initial_title: &str,
    new_title: &str,
) -> bool {
    match with_pooled_session_manager(db_path, |session_manager| {
        let Some(session) = session_manager.get_session(session_id)? else {
            return Ok(false);
        };
        if !crate::ai::is_auto_replaceable_title(&session.title, initial_title) {
            return Ok(false);
        }
        if session.title.trim() == new_title.trim() {
            return Ok(false);
        }
        session_manager.update_session_title(session_id, new_title)?;
        Ok(true)
    }) {
        Ok(updated) => updated,
        Err(e) => {
            tracing::warn!(session_id = %session_id, "Failed to save title: {}", e);
            false
        }
    }
}

pub(super) fn current_session_title(db_path: &Path, session_id: &str) -> String {
    with_pooled_session_manager(db_path, |session_manager| {
        Ok(session_manager
            .get_session(session_id)?
            .map(|s| s.title)
            .unwrap_or_default())
    })
    .unwrap_or_default()
}

pub(super) fn set_agent_state(db_path: &Path, session_id: &str, state: &str) {
    if let Err(e) = with_pooled_session_manager(db_path, |session_manager| {
        session_manager.set_agent_state(session_id, state)
    }) {
        tracing::warn!(
            session_id = %session_id,
            "Failed to set agent state '{state}': {}", e
        );
    }
}

pub(super) fn update_token_count(db_path: &Path, session_id: &str, token_count: usize) {
    if let Err(e) = with_pooled_session_manager(db_path, |session_manager| {
        session_manager.update_token_count(session_id, token_count)
    }) {
        tracing::warn!(
            session_id = %session_id,
            "Failed to update token count: {}", e
        );
    }
}

fn update_recovery_state(
    db_path: &Path,
    session_id: &str,
    recovery: Option<&SessionRecoveryState>,
) {
    let result = with_pooled_session_manager(db_path, |session_manager| match recovery {
        Some(recovery) => session_manager.update_recovery_state(session_id, recovery),
        None => session_manager.clear_recovery_state(session_id),
    });
    if let Err(e) = result {
        let verb = if recovery.is_some() {
            "persist"
        } else {
            "clear"
        };
        tracing::warn!(session_id = %session_id, "Failed to {verb} recovery state: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::loop_events::LoopStopReason;
    use crate::storage::{
        Database, PartialAssistantState, RecoveryDecision, RecoveryNonResumableReason,
        RecoveryStatus,
    };

    #[test]
    fn required_recovery_persistence_propagates_database_failure() {
        let temp_dir = tempfile::tempdir().expect("temporary directory should be created");
        let recovery = SessionRecoveryState::new(
            RecoveryStatus::AwaitingInput,
            Some(LoopStopReason::AwaitingInput),
            None,
            PartialAssistantState::default(),
            RecoveryDecision::NonResumable {
                reason: RecoveryNonResumableReason::AwaitingHumanInput,
            },
        );

        let sessions =
            SessionManager::new(Database::new(&temp_dir.path().join("sessions.db")).unwrap());
        assert!(sessions
            .update_recovery_state("missing", &recovery)
            .is_err());
        assert!(sessions.clear_recovery_state("missing").is_err());

        // A directory cannot be opened as a SQLite database. Required paths
        // must return the error instead of logging and continuing.
        assert!(persist_tool_checkpoint(
            temp_dir.path(),
            "session",
            &ModelMessage {
                role: Role::User,
                content: vec![]
            },
            Some(&recovery)
        )
        .is_err());

        assert!(save_message_required(
            temp_dir.path(),
            "session",
            &ModelMessage {
                role: Role::Assistant,
                content: vec![crate::ai::types::Content::text("done".to_string())]
            }
        )
        .is_err());
    }

    #[test]
    fn pooled_persistence_reuses_connection_for_same_database_file() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let db_path = temp_dir.path().join("pooled-orchestrator.db");
        let sessions = SessionManager::new(Database::new(&db_path).expect("init db"));
        let session_id = sessions
            .create_session("Pooled test", None, None)
            .expect("create session");
        drop(sessions);

        save_message_required(
            &db_path,
            &session_id,
            &ModelMessage {
                role: Role::Assistant,
                content: vec![crate::ai::types::Content::text("hello".to_string())],
            },
        )
        .expect("commit message");
        update_token_count(&db_path, &session_id, 42);
        set_agent_state(&db_path, &session_id, "idle");

        let pool = pooled_database_for_path(&db_path).expect("pooled lookup");
        assert!(pool.idle_count() >= 1);
        let loaded = SessionManager::new(Database::new(&db_path).expect("reopen"))
            .load_session_messages(&session_id)
            .expect("load messages");
        assert_eq!(loaded.len(), 1);
    }
}
