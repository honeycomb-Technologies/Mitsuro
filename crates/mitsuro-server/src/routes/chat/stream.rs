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
    launch_chat_run_bridge(state, run, sse_tx).await;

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
    launch_chat_run_bridge(state, run, sse_tx).await;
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

    tokio::spawn(async move {
        active_agent_streams.fetch_add(1, Ordering::Relaxed);
        let _guard = guard;
        run_orchestrator_event_bridge(
            event_rx,
            sse_tx,
            session_id,
            session_inputs,
            push_service,
            user_id,
            db_path,
            Some((agent_streams, agent_stream_generation)),
        )
        .await;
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
) {
    let mut outcome = ChatStreamRunOutcome::default();
    let mut skipped_events = 0usize;
    let mut sse_tx = Some(sse_tx);

    while let Some(loop_event) = event_rx.recv().await {
        outcome.record_event(
            &push_service,
            user_id.as_deref(),
            &session_id,
            &loop_event,
        );
        let is_finished = matches!(loop_event, LoopEvent::Finished { .. });
        if let Some((stream, generation)) = agent_stream.as_ref() {
            stream.write().await.publish(
                &session_id,
                *generation,
                AgenticEvent::from(loop_event.clone()),
            );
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
