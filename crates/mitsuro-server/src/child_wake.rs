//! Wake parent sessions when a background `spawn_agent` child finishes.
//!
//! Background children execute through the canonical streaming orchestrator as
//! linked child sessions. On completion they emit a `ChildCompletionEvent` via
//! `ChildAgentRegistry`, which either steers the active parent turn or resumes
//! an idle parent session to synthesize the result.

use std::time::Duration;

use mitsuro_core::agent::{ChildAgentRegistry, ChildCompletionEvent, LoopInput};
use mitsuro_core::ai::types::Content;
use mitsuro_core::storage::{Database, SessionManager, SessionWaitKind, SessionWaitStore};
use tokio::sync::mpsc;

use crate::routes::chat::{deliver_steering_with_rollover, resume_child_completion_session};
use crate::AppState;

const IDLE_RESUME_MAX_ATTEMPTS: usize = 3;
const IDLE_RESUME_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Wire `ChildAgentRegistry` completion notifications to parent session wakes.
pub async fn install_child_completion_wake(registry: ChildAgentRegistry, state: AppState) {
    let (tx, mut rx) = mpsc::unbounded_channel::<ChildCompletionEvent>();
    registry.set_completion_sender(tx);

    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            let state = state.clone();
            tokio::spawn(async move {
                if let Err(error) = handle_child_completion(&state, event).await {
                    tracing::warn!(%error, "Failed to deliver background child completion wake");
                }
            });
        }
    });
}

async fn handle_child_completion(
    state: &AppState,
    event: ChildCompletionEvent,
) -> anyhow::Result<()> {
    let parent_session_id = event.parent_session_id.clone();
    let pending_id = format!("child-wake-{}", event.child_session_id);
    let launch_workspace = event
        .project_dir
        .clone()
        .unwrap_or_else(|| event.working_dir.clone());
    let content = vec![Content::text(event.to_parent_steering_text())];
    let content_json = serde_json::to_string(&content)?;

    if let Ok(db) = Database::new(&state.db_path) {
        let wait_payload = serde_json::json!({
            "child_session_id": event.child_session_id,
            "success": event.success,
            "stop_reason": event.stop_reason,
        })
        .to_string();
        let _ = SessionWaitStore::new(&db).complete_by_target(
            SessionWaitKind::ChildRun,
            &event.child_session_id,
            Some(&wait_payload),
        );
    }

    // Cancelled children (for example, when the user tapped Stop on the parent
    // session) must halt cleanly without writing an orphan steering row or
    // resurrecting the stopped parent session.
    if !event.success && event.stop_reason.eq_ignore_ascii_case("cancelled") {
        tracing::info!(
            parent_session_id = %parent_session_id,
            child_session_id = %event.child_session_id,
            "Skipping parent wake for cancelled background child"
        );
        return Ok(());
    }

    // Drop the `session_inputs` read guard BEFORE awaiting steering delivery so
    // a concurrent writer (`run_orchestrator_event_bridge` removing the parent
    // on finish/cancel) can never deadlock behind our held read guard.
    let active_sender = state
        .session_inputs
        .read()
        .await
        .get(&parent_session_id)
        .cloned();
    if let Some(sender) = active_sender {
        let manager = SessionManager::new(Database::new(&state.db_path)?);
        let inserted =
            manager.queue_pending_steering_once(&parent_session_id, &pending_id, &content_json)?;
        if !inserted {
            return Ok(());
        }
        let delivered = deliver_steering_with_rollover(
            state,
            &parent_session_id,
            sender,
            LoopInput::ChildWake {
                pending_id: pending_id.clone(),
                launch_workspace: launch_workspace.clone(),
                content: content.clone(),
            },
        )
        .await;
        if delivered {
            return Ok(());
        }
    }

    // Parent is idle (or rolled over before steering landed): persist the wake
    // message into parent history and resume a detached turn to synthesize it.
    for attempt in 1..=IDLE_RESUME_MAX_ATTEMPTS {
        let Some(guard) = state.try_lock_session(&parent_session_id).await else {
            let retry_sender = state
                .session_inputs
                .read()
                .await
                .get(&parent_session_id)
                .cloned();
            if let Some(sender) = retry_sender {
                let manager = SessionManager::new(Database::new(&state.db_path)?);
                let _ = manager.queue_pending_steering_once(
                    &parent_session_id,
                    &pending_id,
                    &content_json,
                )?;
                if deliver_steering_with_rollover(
                    state,
                    &parent_session_id,
                    sender,
                    LoopInput::ChildWake {
                        pending_id: pending_id.clone(),
                        launch_workspace: launch_workspace.clone(),
                        content: content.clone(),
                    },
                )
                .await
                {
                    return Ok(());
                }
            }
            if attempt < IDLE_RESUME_MAX_ATTEMPTS {
                tokio::time::sleep(IDLE_RESUME_RETRY_DELAY).await;
                continue;
            }
            return Ok(());
        };

        let manager = SessionManager::new(Database::new(&state.db_path)?);
        if manager.has_pending_steering(&parent_session_id, &pending_id)? {
            let _ = manager.promote_pending_child_wake(
                &parent_session_id,
                &pending_id,
                &launch_workspace,
            )?;
        } else {
            manager.save_message(&parent_session_id, "user", &content_json)?;
        }

        match resume_child_completion_session(
            state,
            &parent_session_id,
            event.user_id.clone(),
            event.working_dir.clone(),
            None,
            guard,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(error) if attempt < IDLE_RESUME_MAX_ATTEMPTS => {
                tracing::warn!(
                    parent_session_id = %parent_session_id,
                    attempt,
                    ?error,
                    "Transient error resuming parent session for child completion; retrying"
                );
                tokio::time::sleep(IDLE_RESUME_RETRY_DELAY).await;
            }
            Err(error) => {
                return Err(anyhow::anyhow!(
                    "Failed to resume parent session {parent_session_id}: {error:?}"
                ));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitsuro_core::agent::{SpawnAgentMode, SpawnAgentModel};
    use std::path::PathBuf;

    #[test]
    fn steering_payload_serializes_as_valid_content_array() {
        let event = ChildCompletionEvent {
            child_session_id: "child-42".into(),
            parent_session_id: "parent-1".into(),
            user_id: None,
            working_dir: PathBuf::from("/tmp"),
            project_dir: None,
            mode: SpawnAgentMode::Read,
            model: SpawnAgentModel::Fast,
            success: true,
            stop_reason: "completed".into(),
            summary: "Found 3 matching modules.".into(),
            tool_calls: 2,
            tokens_used: 450,
            worktree: None,
        };
        let content = vec![Content::text(event.to_parent_steering_text())];
        let json = serde_json::to_string(&content).expect("serialize content");
        assert!(json.contains("child-42"));
        assert!(json.contains("Found 3 matching modules."));
    }

    #[tokio::test]
    async fn cancelled_child_completion_skips_parent_wake_and_does_not_deadlock() {
        use std::collections::HashMap;
        use std::sync::Arc;
        use tokio::sync::{Mutex, RwLock};

        let temp_dir =
            std::env::temp_dir().join(format!("mitsuro-child-wake-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir");
        let db_path = temp_dir.join("mitsuro.db");
        let db = Database::new(&db_path).expect("db");
        let working_dir = temp_dir.join("workspace");
        std::fs::create_dir_all(&working_dir).expect("workspace");
        let session_manager = SessionManager::new(db);
        let parent_id = session_manager
            .create_session("Parent", None, Some(working_dir.to_string_lossy().as_ref()))
            .expect("parent session");

        let state = AppState {
            server_port: 3000,
            db_pool: mitsuro_core::storage::DatabasePool::new(&db_path).expect("db pool"),
            db_path: Arc::new(db_path.clone()),
            working_dir: Arc::new(working_dir.clone()),
            ai_client: None,
            tool_registry: Arc::new(mitsuro_core::tools::registry::ToolRegistry::new()),
            process_registry: Arc::new(mitsuro_core::process::ProcessRegistry::new()),
            model_registry: mitsuro_core::ai::models::create_model_registry(),
            credential_store: Arc::new(RwLock::new(
                mitsuro_core::storage::credentials::CredentialStore::default(),
            )),
            mcp_manager: Arc::new(mitsuro_core::mcp::McpManager::new(working_dir.clone())),
            hook_manager: Arc::new(RwLock::new(mitsuro_core::agent::UserHookManager::new())),
            skills_manager: Arc::new(RwLock::new(
                mitsuro_core::skills::SkillsManager::with_defaults(&working_dir),
            )),
            cancellation: mitsuro_core::agent::AgentCancellation::new(),
            session_locks: Arc::new(RwLock::new(HashMap::new())),
            session_inputs: Arc::new(RwLock::new(HashMap::new())),
            session_presence: Arc::new(RwLock::new(HashMap::new())),
            session_control_leases: Arc::new(RwLock::new(
                crate::control_leases::SessionControlLeaseRegistry::default(),
            )),
            agent_streams: Arc::new(RwLock::new(crate::agent_streams::AgentStreamHub::default())),
            sync_hub: Arc::new(crate::sync_hub::SyncHub::default()),
            device_access: Default::default(),
            remote_access: Arc::new(RwLock::new(crate::remote_access::RemoteAccessConfig {
                enabled: true,
                token: "test-token".to_string(),
            })),
            active_agent_streams: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            peak_rss_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            peak_virtual_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            push_service: None,
            oauth_flows: Arc::new(Mutex::new(HashMap::new())),
            scheduler: crate::scheduler::SchedulerService::new(),
            terminal_manager: Arc::new(crate::routes::terminals::TerminalManager::production()),
            browser_runtime: Arc::new(crate::routes::browser::AtlasRuntime::default()),
            file_preview_grants: Arc::new(crate::routes::files::FilePreviewGrantStore::default()),
        };

        let (tx, rx) = mpsc::unbounded_channel();
        drop(rx);
        state
            .session_inputs
            .write()
            .await
            .insert(parent_id.clone(), tx);

        let cancelled_event = ChildCompletionEvent {
            child_session_id: "child-cancelled".into(),
            parent_session_id: parent_id.clone(),
            user_id: None,
            working_dir: working_dir.clone(),
            project_dir: None,
            mode: SpawnAgentMode::Write,
            model: SpawnAgentModel::Inherit,
            success: false,
            stop_reason: "cancelled".into(),
            summary: String::new(),
            tool_calls: 2,
            tokens_used: 500,
            worktree: None,
        };

        tokio::time::timeout(
            Duration::from_secs(2),
            handle_child_completion(&state, cancelled_event),
        )
        .await
        .expect("cancelled child wake must never deadlock")
        .expect("cancelled child wake should succeed cleanly");

        let verify_mgr = SessionManager::new(Database::new(&db_path).expect("verify db"));
        assert!(
            !verify_mgr
                .has_pending_steering(&parent_id, "child-wake-child-cancelled")
                .expect("check pending"),
            "cancelled child must not leave a pending_user wake row"
        );

        let (stale_tx, stale_rx) = mpsc::unbounded_channel();
        drop(stale_rx);
        state
            .session_inputs
            .write()
            .await
            .insert(parent_id.clone(), stale_tx);
        let parent_guard = state
            .try_lock_session(&parent_id)
            .await
            .expect("lock parent");
        let completed_event = ChildCompletionEvent {
            child_session_id: "child-race".into(),
            parent_session_id: parent_id.clone(),
            user_id: None,
            working_dir,
            project_dir: None,
            mode: SpawnAgentMode::Read,
            model: SpawnAgentModel::Inherit,
            success: true,
            stop_reason: "completed".into(),
            summary: "Done.".into(),
            tool_calls: 1,
            tokens_used: 100,
            worktree: None,
        };
        let state_for_writer = state.clone();
        let pid_for_writer = parent_id.clone();
        let writer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            state_for_writer
                .session_inputs
                .write()
                .await
                .remove(&pid_for_writer);
        });
        tokio::time::timeout(
            Duration::from_secs(2),
            handle_child_completion(&state, completed_event),
        )
        .await
        .expect("child completion under concurrent session_inputs write must not deadlock")
        .expect("child completion should finish");
        writer.await.expect("writer task");
        drop(parent_guard);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
