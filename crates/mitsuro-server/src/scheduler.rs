//! In-server cron/background schedule execution engine.
//!
//! Replaces the standalone Hive daemon with a single lightweight polling loop
//! inside `mitsuro-server`. Due schedules spawn ordinary `SessionType::Code`
//! threads in `PermissionMode::Autonomous` using the canonical
//! `AgenticOrchestrator` via `RunSpecBuilder::new(RunProvenance::Scheduler, ...)`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tokio::sync::Notify;

use mitsuro_core::agent::loop_events::LoopStopReason;
use mitsuro_core::agent::{LoopEvent, OrchestratorServices, RunProvenance, RunSpecBuilder};
use mitsuro_core::ai::client::CallOptions;
use mitsuro_core::ai::types::{Content, ModelMessage, Role};
use mitsuro_core::storage::{
    Database, ProjectSettings, Schedule, ScheduleStore, SessionType, SessionWaitStore, WorkMode,
    WorkspaceMode,
};
use mitsuro_core::tools::registry::{filter_code_tools_for_mode, PermissionMode};
use mitsuro_core::SessionManager;

use crate::error::AppError;
use crate::notifications::{
    chat_session_notification_data, fire_push, NOTIFICATION_CATEGORY_CHAT_SESSION,
};
use crate::push::{PushEventType, PushPayload};
use crate::AppState;

const POLL_INTERVAL: Duration = Duration::from_secs(15);
const CLAIM_BATCH_LIMIT: usize = 8;

/// Lightweight in-process background scheduler owned by `AppState`.
pub struct SchedulerService {
    wake: Notify,
    started: AtomicBool,
}

impl SchedulerService {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            wake: Notify::new(),
            started: AtomicBool::new(false),
        })
    }

    /// Wake the background polling loop immediately after schedule mutations.
    pub fn notify_changed(&self) {
        self.wake.notify_one();
    }

    /// Start the single background polling task if it is not already running.
    pub fn start(self: &Arc<Self>, state: AppState) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let service = Arc::clone(self);
        tokio::spawn(async move {
            tracing::info!(
                poll_interval_secs = POLL_INTERVAL.as_secs(),
                "In-server scheduler started"
            );
            loop {
                service.tick_once(&state);
                tokio::select! {
                    _ = tokio::time::sleep(POLL_INTERVAL) => {}
                    _ = service.wake.notified() => {}
                }
            }
        });
    }

    /// Trigger one immediate background run for an owned schedule, returning
    /// the newly created session ID immediately while execution runs in the
    /// background.
    pub async fn trigger_now(
        &self,
        state: &AppState,
        schedule: Schedule,
    ) -> Result<String, AppError> {
        let (session_id, working_dir, project_dir, conversation) =
            prepare_scheduled_session(state, &schedule)?;
        let state_clone = state.clone();
        let session_id_clone = session_id.clone();
        tokio::spawn(async move {
            execute_scheduled_session(
                state_clone,
                schedule,
                session_id_clone,
                working_dir,
                project_dir,
                conversation,
            )
            .await;
        });
        Ok(session_id)
    }

    fn tick_once(&self, state: &AppState) {
        let claimed = match Database::new(&state.db_path)
            .and_then(|db| ScheduleStore::new(db).claim_due(Utc::now(), CLAIM_BATCH_LIMIT))
        {
            Ok(claimed) => claimed,
            Err(error) => {
                tracing::warn!(%error, "Failed to claim due schedules");
                return;
            }
        };

        for schedule in claimed {
            let state = state.clone();
            tokio::spawn(async move {
                run_claimed_schedule(state, schedule).await;
            });
        }

        // Also claim due unified durable timer waits (`session_waits` kind = 'timer').
        match Database::new(&state.db_path).and_then(|db| {
            SessionWaitStore::new(&db).claim_due_timers(Utc::now(), CLAIM_BATCH_LIMIT)
        }) {
            Ok(due_waits) => {
                for wait in due_waits {
                    let state = state.clone();
                    tokio::spawn(async move {
                        if let Err(error) =
                            crate::wait_wake::deliver_session_wait_wake(&state, &wait).await
                        {
                            tracing::warn!(
                                wait_id = %wait.wait_id,
                                session_id = %wait.session_id,
                                %error,
                                "Failed to deliver due durable timer wait wake"
                            );
                        }
                    });
                }
            }
            Err(error) => {
                tracing::warn!(%error, "Failed to claim due session timer waits");
            }
        }
    }
}

async fn run_claimed_schedule(state: AppState, schedule: Schedule) {
    let prepared = match prepare_scheduled_session(&state, &schedule) {
        Ok(prepared) => prepared,
        Err(error) => {
            let message = format!("{error:?}");
            tracing::warn!(
                schedule_id = %schedule.id,
                error = %message,
                "Failed to prepare scheduled run session"
            );
            record_outcome(&state, &schedule.id, None, Some(&message));
            return;
        }
    };
    let (session_id, working_dir, project_dir, conversation) = prepared;
    execute_scheduled_session(
        state,
        schedule,
        session_id,
        working_dir,
        project_dir,
        conversation,
    )
    .await;
}

fn prepare_scheduled_session(
    state: &AppState,
    schedule: &Schedule,
) -> Result<(String, PathBuf, Option<PathBuf>, Vec<ModelMessage>), AppError> {
    let (working_dir, project_dir, workspace_mode) = match schedule.project_dir.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let path = PathBuf::from(raw.trim());
            if !path.is_dir() {
                return Err(AppError::BadRequest(format!(
                    "Scheduled project directory does not exist: {}",
                    path.display()
                )));
            }
            (path.clone(), Some(path), WorkspaceMode::Selected)
        }
        _ => (
            state.working_dir.as_ref().clone(),
            None,
            WorkspaceMode::Neutral,
        ),
    };

    let session_manager = SessionManager::new(Database::new(&state.db_path)?);
    let title = format!("[Scheduled] {}", schedule.title);
    let working_dir_str = working_dir.to_string_lossy().to_string();
    let project_dir_str = project_dir
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());
    let session_id = session_manager.create_session_for_user_with_config_and_permission(
        &title,
        schedule.model.as_deref(),
        Some(&working_dir_str),
        project_dir_str.as_deref(),
        workspace_mode,
        schedule.owner_user_id.as_deref(),
        None,
        SessionType::Code,
        PermissionMode::Autonomous,
    )?;

    let content = vec![Content::text(schedule.prompt.clone())];
    let content_json = serde_json::to_string(&content)?;
    session_manager.save_message(&session_id, "user", &content_json)?;

    // Record the newly spawned session immediately so callers and UIs can follow it live.
    record_outcome(state, &schedule.id, Some(&session_id), None);

    let conversation = vec![ModelMessage {
        role: Role::User,
        content,
    }];
    Ok((session_id, working_dir, project_dir, conversation))
}

async fn execute_scheduled_session(
    state: AppState,
    schedule: Schedule,
    session_id: String,
    working_dir: PathBuf,
    project_dir: Option<PathBuf>,
    conversation: Vec<ModelMessage>,
) {
    let _guard = state.lock_session(&session_id).await;

    let Some(ai_client) = state
        .resolve_ai_client_for_user(schedule.model.as_deref(), schedule.owner_user_id.as_deref())
        .await
    else {
        let message = "No AI provider configured for scheduled run".to_string();
        tracing::warn!(schedule_id = %schedule.id, session_id = %session_id, "{message}");
        record_outcome(&state, &schedule.id, Some(&session_id), Some(&message));
        return;
    };

    let project_settings = project_dir
        .as_deref()
        .or(Some(working_dir.as_path()))
        .map(ProjectSettings::load)
        .unwrap_or_default();
    let all_tools = state.tool_registry.get_ai_tools_all().await;
    let tools = filter_code_tools_for_mode(
        all_tools,
        PermissionMode::Autonomous,
        WorkMode::Build,
        false,
        project_settings.disabled_tools.as_deref().unwrap_or(&[]),
        ai_client.provider_id(),
        &ai_client.config().model,
    );
    let options = CallOptions {
        tools: (!tools.is_empty()).then_some(tools),
        ..Default::default()
    };

    let run_spec = match RunSpecBuilder::new(
        RunProvenance::Scheduler,
        session_id.clone(),
        working_dir,
        SessionType::Code,
    )
    .project_dir(project_dir)
    .permission_mode(PermissionMode::Autonomous)
    .user_id(schedule.owner_user_id.clone())
    .initial_work_mode(WorkMode::Build)
    .mode_aware_code_tools(true)
    .generate_title(false)
    .call_options(options)
    .build(ai_client.as_ref())
    {
        Ok(spec) => spec,
        Err(error) => {
            let message = format!("{error:?}");
            tracing::warn!(
                schedule_id = %schedule.id,
                session_id = %session_id,
                error = %message,
                "Failed to build scheduled RunSpec"
            );
            record_outcome(&state, &schedule.id, Some(&session_id), Some(&message));
            return;
        }
    };

    let services = OrchestratorServices {
        ai_client,
        tool_registry: Arc::clone(&state.tool_registry),
        process_registry: Arc::clone(&state.process_registry),
        db_path: (*state.db_path).clone(),
        skills_manager: Arc::clone(&state.skills_manager),
    };

    let (mut event_rx, input_tx) = run_spec.start(services, conversation);
    {
        let mut inputs = state.session_inputs.write().await;
        inputs.insert(session_id.clone(), input_tx);
    }

    let mut last_error: Option<String> = None;
    let mut stop_reason: Option<LoopStopReason> = None;
    while let Some(event) = event_rx.recv().await {
        match event {
            LoopEvent::Error { error } => {
                last_error = Some(error);
            }
            LoopEvent::Finished {
                stop_reason: reason,
                ..
            } => {
                stop_reason = Some(reason);
                break;
            }
            _ => {}
        }
    }

    {
        let mut inputs = state.session_inputs.write().await;
        inputs.remove(&session_id);
    }

    let final_error = match stop_reason {
        Some(LoopStopReason::Completed) => None,
        Some(reason) => Some(
            last_error.unwrap_or_else(|| format!("Scheduled run stopped with status {:?}", reason)),
        ),
        None => last_error.or_else(|| Some("Scheduled run ended unexpectedly".to_string())),
    };

    record_outcome(
        &state,
        &schedule.id,
        Some(&session_id),
        final_error.as_deref(),
    );

    let (event_type, body) = match final_error.as_deref() {
        None => (
            PushEventType::Completion,
            format!("Scheduled task \"{}\" finished.", schedule.title),
        ),
        Some(error) => (
            PushEventType::Error,
            format!("Scheduled task \"{}\" failed: {}", schedule.title, error),
        ),
    };
    fire_push(
        &state.push_service,
        schedule.owner_user_id.as_deref(),
        PushPayload {
            title: schedule.title.clone(),
            body,
            session_id: Some(session_id.clone()),
            tag: Some(format!("schedule-{}", schedule.id)),
            category: Some(NOTIFICATION_CATEGORY_CHAT_SESSION.to_string()),
            data: Some(chat_session_notification_data(
                if final_error.is_none() {
                    "completion"
                } else {
                    "error"
                },
                &session_id,
            )),
        },
        event_type,
    );
}

fn record_outcome(
    state: &AppState,
    schedule_id: &str,
    session_id: Option<&str>,
    error: Option<&str>,
) {
    if let Err(err) = Database::new(&state.db_path)
        .and_then(|db| ScheduleStore::new(db).record_run_outcome(schedule_id, session_id, error))
    {
        tracing::warn!(
            schedule_id = %schedule_id,
            error = %err,
            "Failed to persist scheduled run outcome"
        );
    }
}
