//! Unified wake delivery for fired `session_waits` timers and webhooks.

use std::path::PathBuf;
use std::time::Duration;

use mitsuro_core::agent::LoopInput;
use mitsuro_core::ai::types::Content;
use mitsuro_core::storage::{Database, SessionManager, SessionWait};
use serde_json::Value;

use crate::routes::chat::{deliver_steering_with_rollover, resume_child_completion_session};
use crate::AppState;

const IDLE_WAKE_MAX_ATTEMPTS: usize = 3;
const IDLE_WAKE_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Deliver a fired `SessionWait` (timer alarm or webhook callback) to its
/// target session by steering an active run or resuming an idle session.
pub async fn deliver_session_wait_wake(state: &AppState, wait: &SessionWait) -> anyhow::Result<()> {
    let session_id = wait.session_id.as_str();
    let pending_id = format!("wait-wake-{}", wait.wait_id);
    let content = wait_wake_content(wait);
    let content_json = serde_json::to_string(&content)?;

    // Drop the read guard before awaiting steering delivery to avoid
    // self-deadlocking behind a concurrent `session_inputs.write()` caller.
    let active_sender = state.session_inputs.read().await.get(session_id).cloned();
    if let Some(sender) = active_sender {
        let manager = SessionManager::new(Database::new(&state.db_path)?);
        let inserted =
            manager.queue_pending_steering_once(session_id, &pending_id, &content_json)?;
        if !inserted {
            return Ok(());
        }
        let delivered = deliver_steering_with_rollover(
            state,
            session_id,
            sender,
            LoopInput::Steer {
                pending_id: Some(pending_id.clone()),
                content: content.clone(),
            },
        )
        .await;
        if delivered {
            return Ok(());
        }
    }

    for attempt in 1..=IDLE_WAKE_MAX_ATTEMPTS {
        let Some(guard) = state.try_lock_session(session_id).await else {
            let retry_sender = state.session_inputs.read().await.get(session_id).cloned();
            if let Some(sender) = retry_sender {
                let manager = SessionManager::new(Database::new(&state.db_path)?);
                let _ =
                    manager.queue_pending_steering_once(session_id, &pending_id, &content_json)?;
                if deliver_steering_with_rollover(
                    state,
                    session_id,
                    sender,
                    LoopInput::Steer {
                        pending_id: Some(pending_id.clone()),
                        content: content.clone(),
                    },
                )
                .await
                {
                    return Ok(());
                }
            }
            if attempt < IDLE_WAKE_MAX_ATTEMPTS {
                tokio::time::sleep(IDLE_WAKE_RETRY_DELAY).await;
                continue;
            }
            return Ok(());
        };

        let manager = SessionManager::new(Database::new(&state.db_path)?);
        let Some(session) = manager.get_session(session_id)? else {
            return Ok(());
        };
        if manager.has_pending_steering(session_id, &pending_id)? {
            let _ = manager.promote_pending_steering(session_id, &pending_id)?;
        } else {
            manager.save_message(session_id, "user", &content_json)?;
        }

        let workspace_root = session
            .project_dir
            .as_deref()
            .or(session.working_dir.as_deref())
            .map(PathBuf::from)
            .unwrap_or_else(|| (*state.working_dir).clone());

        match resume_child_completion_session(
            state,
            session_id,
            session.user_id.clone(),
            workspace_root,
            None,
            guard,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(error) if attempt < IDLE_WAKE_MAX_ATTEMPTS => {
                tracing::warn!(
                    session_id,
                    wait_id = %wait.wait_id,
                    attempt,
                    ?error,
                    "Transient error resuming session for durable wait; retrying"
                );
                tokio::time::sleep(IDLE_WAKE_RETRY_DELAY).await;
            }
            Err(error) => {
                return Err(anyhow::anyhow!(
                    "Failed to resume session {session_id} for wait {}: {error:?}",
                    wait.wait_id
                ));
            }
        }
    }

    Ok(())
}

fn wait_wake_content(wait: &SessionWait) -> Vec<Content> {
    let parsed_payload = serde_json::from_str::<Value>(&wait.payload_json).ok();
    let prompt_hint = parsed_payload
        .as_ref()
        .and_then(|value| value.get("prompt").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty());

    let mut body = format!(
        "[DURABLE WAIT FIRED]\nwait_id: {}\nkind: {}\n",
        wait.wait_id,
        wait.kind.as_str()
    );
    if let Some(target_id) = wait.target_id.as_deref() {
        body.push_str(&format!("target_id: {target_id}\n"));
    }
    if let Some(wake_at) = wait.wake_at.as_deref() {
        body.push_str(&format!("wake_at: {wake_at}\n"));
    }
    if let Some(prompt) = prompt_hint {
        body.push_str(&format!("\n{prompt}\n"));
    }
    if wait.payload_json.trim() != "{}" {
        body.push_str(&format!("\npayload:\n{}\n", wait.payload_json));
    }
    vec![Content::text(body)]
}
