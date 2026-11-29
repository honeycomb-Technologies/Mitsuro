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
    let (sse_tx, sse_rx) = mpsc::channel::<Result<Event, Infallible>>(SSE_CHANNEL_BUFFER);
    let run = start_chat_run(state, ctx, work_mode, permission_mode, generate_title)?;
    launch_chat_run_bridge(state, run, sse_tx, None).await;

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
    launch_chat_run_bridge(state, run, sse_tx, None).await;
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
    launch_chat_run_bridge(state, run, tx, Some(input_id)).await;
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
) {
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
                if !mgr
                    .is_delegated_child_session(&session_id)
                    .unwrap_or(false)
                {
                    let has_draft = sync_hub
                        .has_non_empty_draft(&db_pool, &session_id, user_id.as_deref())
                        .await;
                    sync_hub.emit_session_updated(
                        user_id,
                        crate::sync_hub::session_info_to_sync_summary(&session, has_draft),
                    );
                }
            }
        }
        active_agent_streams.fetch_sub(1, Ordering::Relaxed);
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
                        if !mgr
                            .is_delegated_child_session(&session_id)
                            .unwrap_or(false)
                        {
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
