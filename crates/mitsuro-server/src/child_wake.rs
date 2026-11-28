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

    // If the parent session currently has a live loop, steer it durably at the
    // next safe model boundary.
    if let Some(sender) = state
        .session_inputs
        .read()
        .await
        .get(&parent_session_id)
        .cloned()
    {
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
            if let Some(sender) = state
                .session_inputs
                .read()
                .await
                .get(&parent_session_id)
                .cloned()
            {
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
}
