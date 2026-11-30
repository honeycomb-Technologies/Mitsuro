use std::convert::Infallible;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::response::sse::{Event, Sse};
use tokio::sync::{mpsc, OwnedMutexGuard, RwLock};
use tokio_stream::wrappers::ReceiverStream;

use mitsuro_core::agent::{
    LoopEvent, LoopInput, OrchestratorServices, RunProvenance, RunSpecBuilder,
};
use mitsuro_core::ai::transport_policy::StreamTransportPolicy;
use mitsuro_core::storage::{Database, SessionType, WorkMode};
use mitsuro_core::tools::registry::PermissionMode;
use mitsuro_core::SessionManager;

use super::stream_notify::ChatStreamRunOutcome;
use super::{ChatSessionContext, SSE_CHANNEL_BUFFER};
use crate::error::AppError;
use crate::types::AgenticEvent;
use crate::AppState;

// ── Orchestrator → SSE bridge ────────────────────────────────────────

fn loop_event_requires_delivery(event: &LoopEvent) -> bool {
    matches!(
        event,
        LoopEvent::AwaitingInput { .. }
            | LoopEvent::SteeringInjected { .. }
            | LoopEvent::ToolApprovalRequired { .. }
            | LoopEvent::PlanComplete { .. }
            | LoopEvent::AgentSleeping { .. }
            | LoopEvent::UserMessage { .. }
            | LoopEvent::ClassifierDecision { .. }
            | LoopEvent::RunBudgetResolved { .. }
            | LoopEvent::ProviderRequestPrepared { .. }
            | LoopEvent::MicrocompactionApplied { .. }
            | LoopEvent::ProgressGuard { .. }
            | LoopEvent::TitleGenerated { .. }
            | LoopEvent::Usage { .. }
            | LoopEvent::Finished { .. }
            | LoopEvent::Error { .. }
    )
}

pub(super) async fn forward_loop_event(
    sse_tx: &mpsc::Sender<Result<Event, Infallible>>,
    session_id: &str,
    loop_event: LoopEvent,
    skipped_events: &mut usize,
) -> bool {
    let requires_delivery = loop_event_requires_delivery(&loop_event);
    crate::routes::sse::forward_sse_event(
        sse_tx,
        session_id,
        loop_event.into(),
        requires_delivery,
        skipped_events,
        "Dropping SSE event because client queue is full",
    )
    .await
}

pub(super) async fn start_orchestrator_sse(
    state: &AppState,
    ctx: ChatSessionContext,
    work_mode: WorkMode,
    permission_mode: PermissionMode,
    generate_title: bool,
) -> Result<Sse<ReceiverStream<Result<Event, Infallible>>>, AppError> {
    let title_seed = if generate_title {
        extract_first_user_text(&ctx.conversation).map(|first_message| {
            let initial_title = ctx
                .session_manager
                .get_session(&ctx.session_id)
                .ok()
                .flatten()
                .map(|s| s.title)
                .unwrap_or_default();
            (
                ctx.session_id.clone(),
                ctx.user_id.clone(),
                Arc::clone(&ctx.ai_client),
                first_message,
                initial_title,
            )
        })
    } else {
        None
    };

    let (sse_tx, sse_rx) = mpsc::channel::<Result<Event, Infallible>>(SSE_CHANNEL_BUFFER);
    let live_sse_slot = Arc::new(tokio::sync::Mutex::new(Some(sse_tx.clone())));
    // Server runs fast-model async titling out-of-band via the provider's
    // fastest lowest-thinking model so the main agent never blocks or collides.
    let run = start_chat_run(state, ctx, work_mode, permission_mode, false)?;
    let generation =
        launch_chat_run_bridge(state, run, sse_tx, None, Some(Arc::clone(&live_sse_slot))).await;

    if let Some((session_id, user_id, fallback_client, first_message, initial_title)) = title_seed {
        spawn_fast_server_session_title(
            state.clone(),
            session_id,
            user_id,
            fallback_client,
            first_message,
            initial_title,
            generation,
            live_sse_slot,
        );
    }

    Ok(crate::routes::sse::sse_response(sse_rx))
}

/// Resume an idle Chat/Code session without an attached SSE client while
/// retaining the normal run registration, notification, trace, cleanup, and
/// session-lock lifecycle.
pub(super) async fn start_orchestrator_detached(
    state: &AppState,
    ctx: ChatSessionContext,
    work_mode: WorkMode,
    permission_mode: PermissionMode,
) -> Result<(), AppError> {
    let run = start_chat_run(state, ctx, work_mode, permission_mode, false)?;
    let (sse_tx, sse_rx) = mpsc::channel::<Result<Event, Infallible>>(1);
    drop(sse_rx);
    let _ = launch_chat_run_bridge(state, run, sse_tx, None, None).await;
    Ok(())
}

pub(super) async fn start_follow_up(
    state: &AppState,
    ctx: ChatSessionContext,
    work_mode: WorkMode,
    permission_mode: PermissionMode,
    input_id: String,
) -> Result<(), AppError> {
    let run = start_chat_run(state, ctx, work_mode, permission_mode, false)?;
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let _ = launch_chat_run_bridge(state, run, tx, Some(input_id), None).await;
    Ok(())
}

struct StartedChatRun {
    event_rx: mpsc::UnboundedReceiver<LoopEvent>,
    input_tx: mpsc::UnboundedSender<LoopInput>,
    session_id: String,
    user_id: Option<String>,
    guard: OwnedMutexGuard<()>,
}

fn start_chat_run(
    state: &AppState,
    ctx: ChatSessionContext,
    work_mode: WorkMode,
    permission_mode: PermissionMode,
    generate_title: bool,
) -> Result<StartedChatRun, AppError> {
    let stream_idle_timeout = model_stream_idle_timeout(&ctx.ai_client);
    let mode_aware_code_tools =
        ctx.session_type == SessionType::Code && ctx.options.tools.is_some();

    let run_spec = RunSpecBuilder::new(
        RunProvenance::Server,
        ctx.session_id.clone(),
        ctx.working_dir,
        ctx.session_type,
    )
    .project_dir(ctx.project_dir)
    .permission_mode(permission_mode)
    .execution_tool_allowlist(ctx.execution_tool_allowlist)
    .user_id(ctx.user_id.clone())
    .initial_work_mode(work_mode)
    .mode_aware_code_tools(mode_aware_code_tools)
    .stream_idle_timeout(stream_idle_timeout)
    .generate_title(generate_title)
    .call_options(ctx.options)
    .build(ctx.ai_client.as_ref())
    .map_err(|error| AppError::BadRequest(error.to_string()))?;
    let services = OrchestratorServices {
        ai_client: ctx.ai_client,
        tool_registry: Arc::clone(&state.tool_registry),
        process_registry: Arc::clone(&state.process_registry),
        db_path: (*state.db_path).clone(),
        skills_manager: Arc::clone(&state.skills_manager),
    };

    let (event_rx, input_tx) = run_spec.start(services, ctx.conversation);

    Ok(StartedChatRun {
        event_rx,
        input_tx,
        session_id: ctx.session_id,
        user_id: ctx.user_id,
        guard: ctx.guard,
    })
}

async fn launch_chat_run_bridge(
    state: &AppState,
    run: StartedChatRun,
    sse_tx: mpsc::Sender<Result<Event, Infallible>>,
    input_id: Option<String>,
    live_sse_slot: Option<Arc<tokio::sync::Mutex<Option<mpsc::Sender<Result<Event, Infallible>>>>>>,
) -> u64 {
    let StartedChatRun {
        event_rx,
        input_tx,
        session_id,
        user_id,
        guard,
    } = run;
    {
        let mut inputs = state.session_inputs.write().await;
        inputs.insert(session_id.clone(), input_tx);
    }

    let session_inputs = Arc::clone(&state.session_inputs);
    let active_agent_streams = Arc::clone(&state.active_agent_streams);
    let push_service = state.push_service.clone();
    let db_path = Arc::clone(&state.db_path);
    let agent_stream_generation = state
        .agent_streams
        .write()
        .await
        .begin_generation(&session_id);
    let agent_streams = Arc::clone(&state.agent_streams);
    let sync_hub = Arc::clone(&state.sync_hub);
    let db_pool = state.db_pool.clone();

    sync_hub
        .emit_session_state_changed(&session_id, user_id.clone(), "streaming")
        .await;

    tokio::spawn(async move {
        active_agent_streams.fetch_add(1, Ordering::Relaxed);
        let _guard = guard;
        let completed = run_orchestrator_event_bridge(
            event_rx,
            sse_tx,
            session_id.clone(),
            session_inputs,
            push_service,
            user_id.clone(),
            db_path.clone(),
            Some((agent_streams, agent_stream_generation)),
            Some((sync_hub.clone(), db_pool.clone())),
        )
        .await;
        // Release the optional live SSE sender immediately once the run finishes
        // so an in-flight async title request never delays closing the HTTP stream.
        if let Some(slot) = live_sse_slot {
            *slot.lock().await = None;
        }
        if let (Some(input_id), true) = (input_id, completed) {
            let result = Database::new(db_path.as_path()).and_then(|db| {
                mitsuro_core::storage::QueuedInputStore::new(&db).finish_dispatch(
                    &session_id,
                    &input_id,
                    true,
                )
            });
            if !matches!(result, Ok(true)) {
                tracing::error!(%session_id, %input_id, ?result, "Failed to acknowledge dispatched follow-up");
            }
        }
        // Broadcast final session summary & state so all sidebars/watchers settle cleanly.
        if let Ok(db) = db_pool.get() {
            let mgr = SessionManager::new(db.into_inner());
            if let Ok(Some(session)) = mgr.get_session(&session_id) {
                sync_hub
                    .emit_session_state_changed(&session_id, user_id.clone(), &session.agent_state)
                    .await;
                if !mgr.is_delegated_child_session(&session_id).unwrap_or(false) {
                    let has_draft = sync_hub
                        .has_non_empty_draft(&db_pool, &session_id, user_id.as_deref())
                        .await;
                    sync_hub.emit_session_updated(
                        user_id.clone(),
                        crate::sync_hub::session_info_to_sync_summary(&session, has_draft),
                    );
                }
                if let Some(dir) = session.working_dir.clone().or(session.project_dir.clone()) {
                    sync_hub.emit_git_changed(
                        user_id,
                        dir,
                        None,
                        Some("agent_turn_finished".to_string()),
                    );
                }
            }
        }
        active_agent_streams.fetch_sub(1, Ordering::Relaxed);
    });

    agent_stream_generation
}

fn extract_first_user_text(conversation: &[mitsuro_core::ai::types::ModelMessage]) -> Option<String> {
    conversation
        .iter()
        .find(|m| m.role == mitsuro_core::ai::types::Role::User)
        .and_then(|m| {
            m.content.iter().find_map(|c| match c {
                mitsuro_core::ai::types::Content::Text { text, .. } if !text.trim().is_empty() => {
                    Some(text.clone())
                }
                _ => None,
            })
        })
}

/// Asynchronously generate a concise session title using the fastest,
/// lowest-thinking model available from the selected provider, then update
/// SQLite + live subscribers smoothly without blocking or interrupting the main run.
#[allow(clippy::too_many_arguments)]
fn spawn_fast_server_session_title(
    state: AppState,
    session_id: String,
    user_id: Option<String>,
    fallback_client: Arc<mitsuro_core::ai::client::AiClient>,
    first_message: String,
    initial_title: String,
    generation: u64,
    live_sse_slot: Arc<tokio::sync::Mutex<Option<mpsc::Sender<Result<Event, Infallible>>>>>,
) {
    let fallback_derived = mitsuro_core::ai::derive_title(&first_message);
    if !initial_title.trim().is_empty()
        && !mitsuro_core::ai::is_auto_replaceable_title(&initial_title, &fallback_derived)
    {
        // Respect a custom title the user explicitly chose before sending message 1.
        return;
    }

    tokio::spawn(async move {
        let provider = fallback_client.provider_id();
        let (_, by_provider) = state.model_registry.get_organized_models(&[provider]).await;
        let provider_models = by_provider
            .into_iter()
            .find(|(p, _)| *p == provider)
            .map(|(_, models)| models)
            .unwrap_or_default();

        let title_client = match mitsuro_core::ai::select_fast_title_model(
            fallback_client.resolved_model(),
            &provider_models,
        ) {
            Some(fast_meta) if fast_meta.key() != fallback_client.resolved_model().key => state
                .resolve_ai_client_for_key_for_user(&fast_meta.key(), user_id.as_deref())
                .await
                .unwrap_or_else(|| Arc::clone(&fallback_client)),
            _ => Arc::clone(&fallback_client),
        };

        let Some(new_title) =
            mitsuro_core::ai::generate_concise_title(&title_client, &first_message).await
        else {
            return;
        };

        let updated_session = {
            let Ok(db) = state.db_pool.get() else {
                return;
            };
            let mgr = SessionManager::new(db.into_inner());
            let Ok(Some(session)) = mgr.get_session(&session_id) else {
                return;
            };
            if !mitsuro_core::ai::is_auto_replaceable_title(&session.title, &initial_title)
                || session.title.trim() == new_title.trim()
            {
                return;
            }
            if mgr.update_session_title(&session_id, &new_title).is_err() {
                return;
            }
            mgr.get_session(&session_id).ok().flatten()
        };

        let event = AgenticEvent::TitleUpdate {
            title: new_title.clone(),
        };

        // Deliver over the active SSE stream if the main run is still open.
        if let Some(tx) = live_sse_slot.lock().await.clone() {
            let mut skipped = 0usize;
            let _ = crate::routes::sse::forward_sse_event(
                &tx,
                &session_id,
                event.clone(),
                true,
                &mut skipped,
                "Dropping async title_update SSE event",
            )
            .await;
        }

        // Publish into AgentStreamHub + SyncHub so reconnecting clients and sidebars update live.
        let seq = state
            .agent_streams
            .write()
            .await
            .publish(&session_id, generation, event.clone());
        if let Some(sequence) = seq {
            if let Ok(event_json) = serde_json::to_value(&event) {
                state
                    .sync_hub
                    .emit_agent_event(
                        &session_id,
                        user_id.clone(),
                        generation,
                        sequence,
                        event_json,
                    )
                    .await;
            }
        }
        if let Some(session) = updated_session {
            let has_draft = state
                .sync_hub
                .has_non_empty_draft(&state.db_pool, &session_id, user_id.as_deref())
                .await;
            state.sync_hub.emit_session_updated(
                user_id,
                crate::sync_hub::session_info_to_sync_summary(&session, has_draft),
            );
        }
    });
}

fn model_stream_idle_timeout(ai_client: &Arc<mitsuro_core::ai::client::AiClient>) -> Duration {
    StreamTransportPolicy::resolve(ai_client.provider_id(), ai_client.config().api_format)
        .idle_timeout
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_orchestrator_event_bridge(
    mut event_rx: mpsc::UnboundedReceiver<LoopEvent>,
    sse_tx: mpsc::Sender<Result<Event, Infallible>>,
    session_id: String,
    session_inputs: Arc<RwLock<crate::SessionInputMap>>,
    push_service: Option<Arc<crate::push::PushService>>,
    user_id: Option<String>,
    db_path: Arc<std::path::PathBuf>,
    agent_stream: Option<(Arc<RwLock<crate::agent_streams::AgentStreamHub>>, u64)>,
    sync: Option<(
        Arc<crate::sync_hub::SyncHub>,
        mitsuro_core::storage::DatabasePool,
    )>,
) -> bool {
    let mut completed = false;
    let mut outcome = ChatStreamRunOutcome::default();
    let mut skipped_events = 0usize;
    let mut sse_tx = Some(sse_tx);

    while let Some(loop_event) = event_rx.recv().await {
        outcome.record_event(&push_service, user_id.as_deref(), &session_id, &loop_event);
        let is_finished = matches!(loop_event, LoopEvent::Finished { .. });
        let is_title_generated = matches!(loop_event, LoopEvent::TitleGenerated { .. });
        let is_awaiting_input = matches!(
            loop_event,
            LoopEvent::AwaitingInput { .. } | LoopEvent::PlanComplete { .. }
        );
        if matches!(
            loop_event,
            LoopEvent::Finished {
                stop_reason: mitsuro_core::agent::loop_events::LoopStopReason::Completed,
                ..
            }
        ) {
            completed = true;
        }
        if let Some((stream, generation)) = agent_stream.as_ref() {
            let agentic = AgenticEvent::from(loop_event.clone());
            let seq = stream
                .write()
                .await
                .publish(&session_id, *generation, agentic.clone());
            if let (Some(sequence), Some((hub, db_pool))) = (seq, sync.as_ref()) {
                if let Ok(event_json) = serde_json::to_value(&agentic) {
                    hub.emit_agent_event(
                        &session_id,
                        user_id.clone(),
                        *generation,
                        sequence,
                        event_json,
                    )
                    .await;
                }
                if is_awaiting_input {
                    hub.emit_session_state_changed(&session_id, user_id.clone(), "awaiting_input")
                        .await;
                } else if is_title_generated {
                    if let Ok(db) = db_pool.get() {
                        let mgr = SessionManager::new(db.into_inner());
                        if !mgr.is_delegated_child_session(&session_id).unwrap_or(false) {
                            if let Ok(Some(session)) = mgr.get_session(&session_id) {
                                let has_draft = hub
                                    .has_non_empty_draft(db_pool, &session_id, user_id.as_deref())
                                    .await;
                                hub.emit_session_updated(
                                    user_id.clone(),
                                    crate::sync_hub::session_info_to_sync_summary(
                                        &session, has_draft,
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }

        let delivered = match sse_tx.as_ref() {
            Some(tx) => forward_loop_event(tx, &session_id, loop_event, &mut skipped_events).await,
            None => true,
        };
        if sse_tx.is_some() && !delivered {
            // Drop the sender immediately so Axum closes the HTTP SSE stream
            // instead of emitting 15s keep-alives forever while discarding events.
            sse_tx = None;
            skipped_events = 0;
            tracing::info!(
                session_id = %session_id,
                "SSE client disconnected or timed out; closed SSE stream while draining orchestrator"
            );
        }

        if is_finished {
            break;
        }
    }

    outcome.finalize(
        &push_service,
        user_id.as_deref(),
        &session_id,
        db_path.as_ref(),
    );
    yield_orphaned_continuation_claim(db_path.as_ref(), &session_id);
    session_inputs.write().await.remove(&session_id);
    completed
}

/// `RunSpec::start` spawns the orchestrator before returning its event stream.
/// If that task exits before its initial recovery handoff, no event can clear
/// the durable `resuming_input` lease. Yield the transient lease here while
/// retaining the accepted response, allowing an exact retry instead of a
/// permanently busy session or a lost prompt.
fn yield_orphaned_continuation_claim(db_path: &std::path::Path, session_id: &str) {
    let result = (|| -> anyhow::Result<()> {
        let session_manager = SessionManager::new(Database::new(db_path)?);
        let Some(recovery) = session_manager.load_recovery_state(session_id)? else {
            return Ok(());
        };
        let Some(claim) = recovery.continuation_claim else {
            return Ok(());
        };
        session_manager.yield_awaiting_interaction_claim(
            session_id,
            &claim.interaction_id,
            &claim.accepted_response,
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        tracing::error!(
            session_id,
            %error,
            "Failed to yield orphaned continuation execution lease"
        );
    }
}
