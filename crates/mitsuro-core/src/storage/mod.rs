//! Persistence layer
//!
//! SQLite-based storage for:
//! - Session storage and management
//! - Plan storage with session linkage
//! - User preferences
//! - File activity tracking for context
//! - API credentials

use std::time::{SystemTime, UNIX_EPOCH};

mod agent_state;
mod block_ui;
mod compaction;
pub mod credentials;
mod database;
#[cfg(test)]
mod database_tests;
pub mod device_access;
mod drafts;
mod episodes;
pub mod expo_push_devices;
mod file_activity;
mod knowledge;
mod memories;
mod memory_files;
mod messages;
pub mod notification_intents;
mod plans;
mod preferences;
mod project_settings;
pub(crate) mod projects;
pub mod push_delivery_attempts;
pub mod push_subscriptions;
mod queued_inputs;
mod recovery;
pub mod reports;
mod runtime_traces;
pub mod schedules;
mod sessions;
mod thread_tasks;
mod waits;

pub use agent_state::AgentState;
pub use block_ui::BlockUiState;
pub use compaction::{CompactionSegmentRecord, CompactionStore};
pub use credentials::CredentialStore;
pub use database::{Database, DatabasePool, PooledDatabase, SharedDatabase};
pub use drafts::{
    dir_continuity_scope_key, global_continuity_scope_key, normalize_continuity_dir, SessionDraft,
    SessionDraftStore, WorkspaceContinuityRecord, MAX_DRAFT_BYTES,
};
pub use episodes::{ConversationEpisode, EpisodeSearch, EpisodeStore};
pub use expo_push_devices::{ExpoPushDevice, ExpoPushDeviceRegistration, ExpoPushDeviceStore};
pub use file_activity::{FileActivityTracker, RankedFile};
pub use knowledge::{
    get_current_snapshot, is_current_snapshot, is_current_snapshot_title, refresh_current_snapshot,
    KnowledgeSnapshot, CURRENT_SNAPSHOT_TITLE,
};
pub use memories::{
    is_compaction_flush_memory, AgentMemory, AgentMemoryRevision, CanonicalMemoryInput,
    MemoryAclScope, MemoryNamespace, MemoryRevisionEvent, MemorySensitivity, MemorySource,
    MemoryStatus, MemoryStore, MemoryType, COMPACTION_FLUSH_TITLE_PREFIX,
};
pub use memory_files::{
    add_memory_file_entry, build_hermes_memory_files_prompt, read_memory_file,
    remove_memory_file_entry, replace_memory_file_text, set_memory_file_content, MemoryFileScope,
    MemoryFileSnapshot, GLOBAL_MEMORY_MAX_CHARS, PROJECT_MEMORY_MAX_CHARS, USER_MEMORY_MAX_CHARS,
};
pub use messages::{
    search_threads_fts, BranchSwitchResult, MessageEntryKind, MessageStore, SessionTree,
    SessionTreeNode, StoredMessageRecord, ThreadSearchHit, ThreadSearchQuery,
};
pub use notification_intents::{NotificationIntent, NotificationIntentStore};
pub use plans::{PlanStore, PlanSummary};
pub use preferences::Preferences;
pub use project_settings::{DelegationMode, ProjectSettings};
pub use projects::{
    CreateProjectInput, Project, ProjectStore, UpdateProjectInput, SYSTEM_PROJECT_ID,
};
pub use push_delivery_attempts::{
    PushDeliveryAttempt, PushDeliveryAttemptInput, PushDeliveryAttemptStore, PushDeliverySummary,
};
pub use push_subscriptions::{PushSubscription, PushSubscriptionStore};
pub use queued_inputs::{QueuedInput, QueuedInputStatus, QueuedInputStore};
pub use recovery::{
    ContinuationClaimSnapshot, PartialAssistantState, PendingInteractionSnapshot,
    PendingPlanTaskSnapshot, PendingQuestionOptionSnapshot, PendingQuestionSnapshot,
    RecoveryDecision, RecoveryNonResumableReason, RecoveryStatus, RecoveryToolArguments,
    RecoveryToolCall, SessionRecoveryState, ToolRecoveryDisposition,
    MAX_CONSECUTIVE_CRASH_RESTARTS, REDACTED_ARGUMENT_VALUE,
};
pub use reports::{Report, ReportScope, ReportStore};
pub use runtime_traces::{
    ReplayExpectations, ReplayGateResult, RuntimeTraceEvent, RuntimeTraceStore,
    RuntimeTraceSummary, TraceEventCount, TraceFailureCategory,
};
pub use schedules::{
    CreateScheduleInput, Schedule, ScheduleStatus, ScheduleStore, UpdateScheduleInput,
};
pub use sessions::{SessionInfo, SessionManager, SessionType, WorkMode, WorkspaceMode};
pub use thread_tasks::{
    CreateThreadTaskInput, ThreadTask, ThreadTaskStatus, ThreadTaskStore, UpdateThreadTaskInput,
};
pub use waits::{
    CreateSessionWaitInput, SessionWait, SessionWaitKind, SessionWaitStatus, SessionWaitStore,
};

/// Get current Unix timestamp in seconds
#[inline]
pub fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Compute lowercase hex SHA-256 digest of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
