use anyhow::Result;
use std::path::Path;

use crate::agent::loop_events::LoopStopReason;
use crate::storage::{Database, RuntimeTraceStore, SessionManager};

#[derive(Debug, Clone)]
pub(super) struct SnapshotRunSummary {
    pub(super) title: String,
    pub(super) updated_at: String,
    pub(super) tool_calls: usize,
    pub(super) awaiting_input_events: usize,
    pub(super) provider_failures: usize,
    pub(super) tool_errors: usize,
    pub(super) last_stop_reason: Option<LoopStopReason>,
}

pub(super) fn load_snapshot_activity(
    db_path: &Path,
    project_dir: Option<&str>,
    user_id: Option<&str>,
) -> Result<Vec<SnapshotRunSummary>> {
    let session_manager = SessionManager::new(Database::new(db_path)?);
    let trace_db = Database::new(db_path)?;
    let trace_store = RuntimeTraceStore::new(&trace_db);
    let sessions = session_manager
        .list_sessions_for_user(project_dir, user_id)?
        .into_iter()
        .filter(|session| session.user_id.as_deref() == user_id)
        .filter(|session| project_dir.is_none() || session.project_dir.as_deref() == project_dir)
        .take(20)
        .collect::<Vec<_>>();

    let mut recent_runs = Vec::new();
    for session in sessions {
        let trace_summary = trace_store.summarize_latest_run(&session.id)?;
        if trace_summary.total_events > 0 {
            recent_runs.push(SnapshotRunSummary {
                title: session.title.clone(),
                updated_at: session.updated_at.to_rfc3339(),
                tool_calls: trace_summary.tool_calls,
                awaiting_input_events: trace_summary.awaiting_input_events,
                provider_failures: trace_summary.provider_failures,
                tool_errors: trace_summary.tool_errors + trace_summary.server_tool_errors,
                last_stop_reason: trace_summary.last_stop_reason,
            });
        }
    }

    recent_runs.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    Ok(recent_runs)
}
