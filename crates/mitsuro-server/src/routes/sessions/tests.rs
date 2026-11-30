use axum::http::HeaderMap;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::Utc;
use tokio::sync::{Mutex, RwLock};

use mitsuro_core::agent::loop_events::{LoopEvent, LoopStopReason};
use mitsuro_core::agent::{
    effective_context_window_for_runtime, AgentCancellation, LoopInput, UserHookManager,
};
use mitsuro_core::ai::models::{
    create_model_registry, ApiFormat, ModelCatalogSource, ModelKey, ModelMetadata,
};
use mitsuro_core::ai::providers::ProviderId;
use mitsuro_core::mcp::McpManager;
use mitsuro_core::plan::{PlanFile, PlanManager};
use mitsuro_core::process::ProcessRegistry;
use mitsuro_core::skills::SkillsManager;
use mitsuro_core::storage::credentials::CredentialStore;
use mitsuro_core::storage::{
    Database, PartialAssistantState, PendingInteractionSnapshot, PendingPlanTaskSnapshot,
    RecoveryDecision, RecoveryNonResumableReason, RecoveryStatus, RecoveryToolCall,
    RuntimeTraceEvent, RuntimeTraceStore, SessionRecoveryState, SessionType, WorkspaceMode,
};
use mitsuro_core::tools::registry::ToolRegistry;
use mitsuro_core::workflow::{
    CreateGoalInput, CriterionInput, PlanProposalInput, StepProposalInput, WorkflowManager,
};

use super::crud::{GetSessionQuery, ListSessionsQuery};
use super::workflow::{execute_workflow_command, get_workflow, WorkflowCommand};
use super::*;
use crate::routes::test_support::current_user;
use crate::types::{
    CreateSessionRequest, PinchRequest, SessionPresenceHeartbeatRequest, UpdateSessionRequest,
};
use crate::AppState;

fn create_test_state() -> (AppState, PathBuf) {
    let temp_dir =
        std::env::temp_dir().join(format!("mitsuro-server-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&temp_dir).expect("temp dir should exist");
    let db_path = temp_dir.join("krusty.db");
    Database::new(&db_path).expect("database should initialize");
    let working_dir = temp_dir.join("workspace");
    std::fs::create_dir_all(&working_dir).expect("workspace should exist");

    (
        AppState {
            server_port: 3000,
            db_pool: mitsuro_core::storage::DatabasePool::new(&db_path).expect("db pool"),
            db_path: Arc::new(db_path),
            working_dir: Arc::new(working_dir.clone()),
            ai_client: None,
            tool_registry: Arc::new(ToolRegistry::new()),
            process_registry: Arc::new(ProcessRegistry::new()),
            model_registry: create_model_registry(),
            credential_store: Arc::new(RwLock::new(CredentialStore::default())),
            mcp_manager: Arc::new(McpManager::new(working_dir.clone())),
            hook_manager: Arc::new(RwLock::new(UserHookManager::new())),
            skills_manager: Arc::new(RwLock::new(SkillsManager::with_defaults(&working_dir))),
            cancellation: AgentCancellation::new(),
            session_locks: Arc::new(RwLock::new(HashMap::new())),
            session_inputs: Arc::new(RwLock::new(HashMap::new())),
            session_presence: Arc::new(RwLock::new(HashMap::new())),
            session_control_leases: Arc::new(RwLock::new(
                crate::control_leases::SessionControlLeaseRegistry::default(),
            )),
            agent_streams: Arc::new(RwLock::new(crate::agent_streams::AgentStreamHub::default())),
            sync_hub: Arc::new(crate::sync_hub::SyncHub::default()),
            remote_access: Arc::new(RwLock::new(crate::remote_access::RemoteAccessConfig {
                enabled: true,
                token: "test-token".to_string(),
            })),
            device_access: Default::default(),
            active_agent_streams: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            peak_rss_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            peak_virtual_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            push_service: None,
            oauth_flows: Arc::new(Mutex::new(HashMap::new())),
            scheduler: crate::scheduler::SchedulerService::new(),
            terminal_manager: Arc::new(crate::routes::terminals::TerminalManager::production()),
            browser_runtime: Arc::new(crate::routes::browser::AtlasRuntime::default()),
            file_preview_grants: Arc::new(crate::routes::files::FilePreviewGrantStore::default()),
        },
        temp_dir,
    )
}

fn create_test_user(state: &AppState, user_id: &str) {
    let db = Database::new(&state.db_path).expect("database should open");
    db.conn()
        .execute(
            "INSERT INTO users (id, email, license_tier) VALUES (?1, ?2, ?3)",
            (user_id, format!("{user_id}@example.com"), "free"),
        )
        .expect("user should insert");
}

async fn code_control_headers(state: &AppState, session_id: &str) -> HeaderMap {
    let lease = state
        .session_control_leases
        .write()
        .await
        .take(session_id, "server-test-controller".to_owned(), false)
        .expect("test controller should acquire the exact Code session lease");
    let mut headers = HeaderMap::new();
    headers.insert(
        crate::control_leases::CONTROL_LEASE_HEADER,
        lease.lease_token.parse().expect("lease token header value"),
    );
    headers
}

fn create_owned_code_session(state: &AppState, user_id: &str, title: &str) -> String {
    SessionManager::new(Database::new(&state.db_path).expect("database should open"))
        .create_session_for_user_with_config(
            title,
            None,
            Some(state.working_dir.to_string_lossy().as_ref()),
            Some(state.working_dir.to_string_lossy().as_ref()),
            WorkspaceMode::Selected,
            Some(user_id),
            None,
            SessionType::Code,
        )
        .expect("Code session should create")
}

#[tokio::test]
async fn code_agent_control_is_exact_owner_scoped_and_public_summary_has_no_token() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    create_test_user(&state, "bob");
    let session_id = create_owned_code_session(&state, "alice", "Controlled Code Agent");

    let denied = get_session_control(
        State(state.clone()),
        Some(current_user("bob", state.working_dir.as_ref())),
        Path(session_id.clone()),
    )
    .await;
    assert!(matches!(denied, Err(AppError::NotFound(_))));

    let Json(taken) = take_session_control(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(crate::types::TakeSessionControlRequest {
            client_id: "canvas-a".to_owned(),
            force: false,
        }),
    )
    .await
    .expect("owner should take control");
    assert_eq!(taken.lease.client_id, "canvas-a");

    let Json(summary) = get_session_control(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Path(session_id),
    )
    .await
    .expect("owner should read summary");
    assert_eq!(summary.ttl_seconds, 15);
    assert_eq!(
        summary
            .controller
            .as_ref()
            .map(|value| value.client_id.as_str()),
        Some("canvas-a")
    );
    let json = serde_json::to_value(summary).expect("summary should serialize");
    assert!(json.get("lease_token").is_none());
    assert!(json["controller"].get("lease_token").is_none());
}

#[tokio::test]
async fn code_agent_observer_stream_is_exact_owner_scoped() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    create_test_user(&state, "bob");
    let session_id = create_owned_code_session(&state, "alice", "Observed Code Agent");

    let denied = observe_agent_stream(
        State(state.clone()),
        Some(current_user("bob", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Query(super::stream::ObserveAgentStreamQuery::default()),
    )
    .await;
    assert!(matches!(denied, Err(AppError::NotFound(_))));

    let stream = observe_agent_stream(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id),
        Query(super::stream::ObserveAgentStreamQuery::default()),
    )
    .await
    .expect("owner can attach an observer");
    drop(stream);
}

#[tokio::test]
async fn code_agent_surfaces_co_control_and_transfer_cleanly_for_same_owner() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let session_id = create_owned_code_session(&state, "alice", "Lease Transfer");
    let Json(first) = take_session_control(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(crate::types::TakeSessionControlRequest {
            client_id: "canvas-a".to_owned(),
            force: false,
        }),
    )
    .await
    .expect("first claim");

    let Json(second) = take_session_control(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(crate::types::TakeSessionControlRequest {
            client_id: "canvas-b".to_owned(),
            force: false,
        }),
    )
    .await
    .expect("seamless transfer for same owner");
    assert_eq!(second.lease.client_id, "canvas-b");
    assert_ne!(first.lease.lease_token, second.lease.lease_token);

    state
        .session_control_leases
        .write()
        .await
        .authorize_mutation(&session_id, Some(&first.lease.lease_token))
        .expect("co-active same-owner surface should authorize");
    state
        .session_control_leases
        .write()
        .await
        .authorize_mutation(&session_id, Some(&second.lease.lease_token))
        .expect("replacement token should authorize");

    let Json(heartbeat) = heartbeat_session_control(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id),
        Json(crate::types::HeartbeatSessionControlRequest {
            client_id: "canvas-b".to_owned(),
            lease_token: second.lease.lease_token,
        }),
    )
    .await
    .expect("current controller heartbeat");
    assert_eq!(heartbeat.ttl_seconds, 15);
}

#[tokio::test]
async fn workflow_routes_require_ownership_and_explicit_activation() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    create_test_user(&state, "bob");
    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user_with_config(
            "Workflow contract",
            None,
            Some(state.working_dir.to_string_lossy().as_ref()),
            Some(state.working_dir.to_string_lossy().as_ref()),
            WorkspaceMode::Selected,
            Some("alice"),
            None,
            SessionType::Code,
        )
        .expect("session should create");
    session_manager
        .update_session_work_mode(&session_id, mitsuro_core::storage::WorkMode::Plan)
        .expect("test should enter Plan mode");

    let denied = get_workflow(
        State(state.clone()),
        Some(current_user("bob", state.working_dir.as_ref())),
        Path(session_id.clone()),
    )
    .await;
    assert!(matches!(denied, Err(AppError::NotFound(_))));

    let Json(created) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::CreateGoal {
            operation_id: "route-create".into(),
            goal: CreateGoalInput {
                title: "Reliable workflow".into(),
                objective: "Prove explicit workflow transitions".into(),
                constraints: vec!["Never elevate permissions".into()],
                criteria: vec![CriterionInput {
                    description: "Lifecycle is persisted".into(),
                    required: true,
                }],
                token_budget: None,
            },
        }),
    )
    .await
    .expect("goal should create");
    assert_eq!(
        session_manager
            .get_session(&session_id)
            .expect("session should load")
            .expect("session should exist")
            .work_mode,
        mitsuro_core::storage::WorkMode::Plan,
        "creating a draft must not activate work"
    );

    let Json(proposed) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::ProposePlan {
            operation_id: "route-propose".into(),
            goal_id: created.snapshot.goal.id.clone(),
            expected_revision: created.snapshot.aggregate_revision,
            plan: PlanProposalInput {
                title: "One step".into(),
                rationale: None,
                source_message_id: None,
                predecessor_id: None,
                legacy_markdown: None,
                steps: vec![StepProposalInput {
                    display_key: "1".into(),
                    description: "Verify the contract".into(),
                    context: None,
                    parent_display_key: None,
                    dependencies: vec![],
                    acceptance_criteria: vec!["State is durable".into()],
                    required: true,
                }],
            },
        }),
    )
    .await
    .expect("plan should propose");
    assert_eq!(
        proposed.snapshot.goal.status,
        mitsuro_core::workflow::GoalStatus::Draft
    );

    let plan_id = proposed
        .snapshot
        .plan_revision
        .as_ref()
        .expect("proposal should exist")
        .id
        .clone();
    let Json(approved) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::ApprovePlan {
            operation_id: "route-approve".into(),
            goal_id: proposed.snapshot.goal.id.clone(),
            plan_revision_id: plan_id,
            expected_revision: proposed.snapshot.aggregate_revision,
        }),
    )
    .await
    .expect("plan should approve");
    assert_eq!(
        approved.snapshot.goal.status,
        mitsuro_core::workflow::GoalStatus::Draft
    );

    // Model an already-running planning loop. Activation must wake that loop
    // through the control plane instead of requiring a synthetic chat message.
    let active_guard = state
        .try_lock_session(&session_id)
        .await
        .expect("test should hold the session run lock");
    let (workflow_tx, mut workflow_rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .session_inputs
        .write()
        .await
        .insert(session_id.clone(), workflow_tx);

    let Json(activated) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::ActivateGoal {
            operation_id: "route-activate".into(),
            goal_id: approved.snapshot.goal.id.clone(),
            expected_revision: approved.snapshot.aggregate_revision,
        }),
    )
    .await
    .expect("goal should activate");
    assert_eq!(
        activated.snapshot.goal.status,
        mitsuro_core::workflow::GoalStatus::Active
    );
    assert!(matches!(
        workflow_rx.recv().await,
        Some(LoopInput::WorkflowUpdated {
            goal_id,
            aggregate_revision,
            operation_id,
        }) if goal_id == activated.snapshot.goal.id
            && aggregate_revision == activated.snapshot.aggregate_revision
            && operation_id == "route-activate"
    ));
    drop(active_guard);
    assert_eq!(
        session_manager
            .get_session(&session_id)
            .expect("session should load")
            .expect("session should exist")
            .work_mode,
        mitsuro_core::storage::WorkMode::Build
    );

    let Json(snapshot) = get_workflow(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
    )
    .await
    .expect("workflow should load");
    assert_eq!(
        snapshot.expect("workflow should exist").aggregate_revision,
        activated.snapshot.aggregate_revision
    );

    let Json(paused) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::PauseGoal {
            operation_id: "route-pause".into(),
            goal_id: activated.snapshot.goal.id.clone(),
            expected_revision: activated.snapshot.aggregate_revision,
            reason: "User paused execution".into(),
        }),
    )
    .await
    .expect("goal should pause");
    assert_eq!(
        paused.snapshot.goal.status,
        mitsuro_core::workflow::GoalStatus::Paused
    );
    assert!(
        matches!(workflow_rx.try_recv(), Ok(LoopInput::WorkflowUpdated { operation_id, .. }) if operation_id == "route-pause")
    );
    assert!(
        matches!(workflow_rx.try_recv(), Ok(LoopInput::Cancel)),
        "pause must interrupt an in-flight provider"
    );
    assert!(workflow_rx.try_recv().is_err());

    let Json(resumed) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::ResumeGoal {
            operation_id: "route-resume".into(),
            goal_id: paused.snapshot.goal.id.clone(),
            expected_revision: paused.snapshot.aggregate_revision,
        }),
    )
    .await
    .expect("goal should resume");
    assert!(
        matches!(workflow_rx.try_recv(), Ok(LoopInput::WorkflowUpdated { operation_id, .. }) if operation_id == "route-resume")
    );
    let Json(replayed_pause) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::PauseGoal {
            operation_id: "route-pause".into(),
            goal_id: activated.snapshot.goal.id.clone(),
            expected_revision: activated.snapshot.aggregate_revision,
            reason: "User paused execution".into(),
        }),
    )
    .await
    .expect("pause retry should replay its original receipt");
    assert_eq!(
        replayed_pause.snapshot.aggregate_revision,
        paused.snapshot.aggregate_revision
    );
    assert!(
        workflow_rx.try_recv().is_err(),
        "stale pause receipt must not cancel the resumed run"
    );
    assert_eq!(
        WorkflowManager::new(state.db_path.as_ref().clone())
            .unwrap()
            .get_snapshot(&session_id)
            .unwrap()
            .unwrap()
            .goal
            .status,
        mitsuro_core::workflow::GoalStatus::Active
    );

    let Json(cancelled) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::CancelGoal {
            operation_id: "route-cancel".into(),
            goal_id: paused.snapshot.goal.id.clone(),
            expected_revision: resumed.snapshot.aggregate_revision,
            reason: Some("User cancelled execution".into()),
        }),
    )
    .await
    .expect("goal should cancel");
    assert_eq!(
        cancelled.snapshot.goal.status,
        mitsuro_core::workflow::GoalStatus::Cancelled
    );
    assert!(
        matches!(workflow_rx.try_recv(), Ok(LoopInput::WorkflowUpdated { operation_id, .. }) if operation_id == "route-cancel")
    );
    assert!(matches!(workflow_rx.try_recv(), Ok(LoopInput::Cancel)));
    assert!(workflow_rx.try_recv().is_err());

    let Json(replayed_activation) = execute_workflow_command(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(WorkflowCommand::ActivateGoal {
            operation_id: "route-activate".into(),
            goal_id: approved.snapshot.goal.id.clone(),
            expected_revision: approved.snapshot.aggregate_revision,
        }),
    )
    .await
    .expect("old activation receipt should still replay");
    assert_eq!(
        replayed_activation.snapshot.aggregate_revision,
        activated.snapshot.aggregate_revision
    );
    assert!(
        workflow_rx.try_recv().is_err(),
        "stale activation must not wake a cancelled Goal"
    );
}

#[tokio::test]
async fn generic_session_routes_preserve_hive_ownership_but_allow_user_organization() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let create = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Orphan Mako".into()),
            model: Some("test:model".into()),
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: Some(SessionType::Hive),
            permission_mode: None,
        }),
    )
    .await;
    assert!(matches!(create, Err(AppError::Conflict(_))));

    let manager = SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    assert!(manager
        .list_sessions_for_user_by_type(None, Some("alice"), SessionType::Hive)
        .expect("sessions should list")
        .is_empty());
    let session_id = manager
        .create_session_for_user_with_config(
            "Daemon Mako",
            Some("test:model"),
            Some(state.working_dir.to_string_lossy().as_ref()),
            Some(state.working_dir.to_string_lossy().as_ref()),
            WorkspaceMode::Selected,
            Some("alice"),
            None,
            SessionType::Hive,
        )
        .expect("test Mako session should create");

    let Json(organized) = update_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            mode: None,
            model: None,
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: Some(true),
            archived: Some(true),
        }),
    )
    .await
    .expect("Hive organization metadata should update");
    assert!(organized.pinned_at.is_some());
    assert!(organized.archived_at.is_some());

    let update = update_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        Json(UpdateSessionRequest {
            title: Some("Bypassed title".into()),
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            mode: None,
            model: None,
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await;
    assert!(matches!(update, Err(AppError::Conflict(_))));
    assert_eq!(
        manager
            .get_session(&session_id)
            .expect("session should load")
            .expect("session should exist")
            .title,
        "Daemon Mako"
    );
}

#[tokio::test]
async fn session_create_persists_full_continuation_contract() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let user_root = temp_dir.join("alice-home");
    let project_parent = user_root.join("projects");
    std::fs::create_dir_all(&project_parent).expect("project parent should exist");
    let project_dir = project_parent.join("continuation-contract");

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", &user_root)),
        Json(CreateSessionRequest {
            title: Some("Continuation Contract".to_string()),
            model: Some("openai/gpt-5.5".to_string()),
            model_key: None,
            project_dir: Some(project_dir.to_string_lossy().to_string()),
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Created),
            target_branch: Some("feature/continue".to_string()),
            session_type: Some(SessionType::Code),
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    let expected_project = project_dir.to_string_lossy().to_string();
    assert_eq!(created.session_type, SessionType::Code);
    assert_eq!(created.workspace_mode, WorkspaceMode::Created);
    assert_eq!(
        created.working_dir.as_deref(),
        Some(expected_project.as_str())
    );
    assert_eq!(
        created.project_dir.as_deref(),
        Some(expected_project.as_str())
    );
    assert_eq!(created.target_branch.as_deref(), Some("feature/continue"));
    assert_eq!(created.model.as_deref(), Some("openai/gpt-5.5"));

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let persisted = session_manager
        .get_session(&created.id)
        .expect("session lookup should succeed")
        .expect("session should exist");
    assert_eq!(persisted.session_type, SessionType::Code);
    assert_eq!(persisted.workspace_mode, WorkspaceMode::Created);
    assert_eq!(
        persisted.working_dir.as_deref(),
        Some(expected_project.as_str())
    );
    assert_eq!(
        persisted.project_dir.as_deref(),
        Some(expected_project.as_str())
    );
    assert_eq!(persisted.target_branch.as_deref(), Some("feature/continue"));
    assert_eq!(persisted.model.as_deref(), Some("openai/gpt-5.5"));
}

#[tokio::test]
async fn create_session_persists_user_ownership() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let result = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Owned Session".to_string()),
            model: None,
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await;
    let (_, Json(response)) = match result {
        Ok(response) => response,
        Err(_) => panic!("session creation should succeed"),
    };

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session = session_manager
        .get_session(&response.id)
        .expect("session lookup should succeed")
        .expect("session should exist");

    assert_eq!(session.user_id.as_deref(), Some("alice"));
}

#[tokio::test]
async fn create_session_resolves_relative_workspace_paths_within_user_root() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let user_root = temp_dir.join("alice-home");
    std::fs::create_dir_all(&user_root).expect("user root should exist");

    let (_, Json(created)) = create_session(
        State(state),
        Some(current_user("alice", &user_root)),
        Json(CreateSessionRequest {
            title: Some("Relative Workspace".to_string()),
            model: None,
            model_key: None,
            project_dir: Some("repo".to_string()),
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Selected),
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    let expected = user_root.join("repo").to_string_lossy().to_string();
    assert_eq!(created.project_dir.as_deref(), Some(expected.as_str()));
    assert_eq!(created.working_dir.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn create_session_accepts_fresh_absolute_workspace_path_with_existing_ancestor() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let user_root = temp_dir.join("alice-home");
    let parent_dir = user_root.join("projects");
    std::fs::create_dir_all(&parent_dir).expect("parent dir should exist");

    let fresh_project_dir = parent_dir.join("fresh-repo");

    let (_, Json(created)) = create_session(
        State(state),
        Some(current_user("alice", &user_root)),
        Json(CreateSessionRequest {
            title: Some("Fresh Workspace".to_string()),
            model: None,
            model_key: None,
            project_dir: Some(fresh_project_dir.to_string_lossy().to_string()),
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Selected),
            target_branch: None,
            session_type: Some(SessionType::Code),
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    let expected = fresh_project_dir.to_string_lossy().to_string();
    assert_eq!(created.project_dir.as_deref(), Some(expected.as_str()));
    assert_eq!(created.working_dir.as_deref(), Some(expected.as_str()));
    assert_eq!(created.workspace_mode, WorkspaceMode::Selected);
    assert_eq!(created.session_type, SessionType::Code);
}

#[tokio::test]
async fn create_session_rejects_invalid_workspace_payloads() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let missing_project_dir = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Invalid Selected Workspace".to_string()),
            model: None,
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Selected),
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await;

    match missing_project_dir {
        Err(AppError::BadRequest(message)) => {
            assert_eq!(
                message,
                "workspace modes 'selected' and 'created' require a project_dir"
            );
        }
        Ok(_) => panic!("invalid selected workspace should fail"),
        Err(_) => panic!("invalid selected workspace should fail with bad request"),
    }

    let neutral_with_project = create_session(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Json(CreateSessionRequest {
            title: Some("Invalid Neutral Workspace".to_string()),
            model: None,
            model_key: None,
            project_dir: Some("/tmp/repo".to_string()),
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Neutral),
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await;

    match neutral_with_project {
        Err(AppError::BadRequest(message)) => {
            assert_eq!(
                message,
                "workspace mode 'neutral' cannot include a project_dir"
            );
        }
        Ok(_) => panic!("neutral workspace with project should fail"),
        Err(_) => panic!("neutral workspace with project should fail with bad request"),
    }
}

#[tokio::test]
async fn get_session_rejects_foreign_owner() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    create_test_user(&state, "bob");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Owned Session", None, None, Some("alice"))
        .expect("session creation should succeed");
    session_manager
        .save_message(&session_id, "user", r#"[{"type":"text","text":"hello"}]"#)
        .expect("message should save");

    let result = get_session(
        State(state),
        Some(current_user("bob", std::path::Path::new("/tmp"))),
        Path(session_id),
        Query(GetSessionQuery {
            limit: None,
            offset: None,
        }),
    )
    .await;

    assert!(matches!(result, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn session_cancel_signals_the_owned_active_run() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Active Session", None, None, Some("alice"))
        .expect("session creation should succeed");
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .session_inputs
        .write()
        .await
        .insert(session_id.clone(), input_tx);
    let child_cancellation = AgentCancellation::new().child_token();
    state.tool_registry.child_agent_registry().register(
        "owned-active-child",
        Some(session_id.clone()),
        child_cancellation.clone(),
    );

    let control_headers = code_control_headers(&state, &session_id).await;
    let Json(response) = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id),
        control_headers,
    )
    .await
    .unwrap_or_else(|_| panic!("owned cancellation should succeed"));

    assert!(response.ok);
    assert!(matches!(input_rx.recv().await, Some(LoopInput::Cancel)));
    assert!(child_cancellation.is_cancelled());
}

#[tokio::test]
async fn legacy_code_agent_cancel_yields_to_explicit_native_control() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let session_id = create_owned_code_session(&state, "alice", "Controlled Cancellation");
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .session_inputs
        .write()
        .await
        .insert(session_id.clone(), input_tx);

    let legacy = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        HeaderMap::new(),
    )
    .await
    .expect("installed client may claim an unowned Code Agent");
    assert!(legacy.0.ok);
    assert!(matches!(input_rx.try_recv(), Ok(LoopInput::Cancel)));
    let renewed = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        HeaderMap::new(),
    )
    .await
    .expect("the installed client may renew its compatibility control");
    assert!(renewed.0.ok);
    assert!(matches!(input_rx.try_recv(), Ok(LoopInput::Cancel)));

    let lease = state
        .session_control_leases
        .write()
        .await
        .take(&session_id, "canvas-a".to_owned(), true)
        .expect("control lease");

    // Seamless co-control: same-owner surfaces can cooperate without 15s 409 lockouts.
    let co_controlled = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        HeaderMap::new(),
    )
    .await
    .expect("same-owner co-control cancellation should succeed");
    assert!(co_controlled.0.ok);
    assert!(matches!(input_rx.try_recv(), Ok(LoopInput::Cancel)));

    let mut headers = HeaderMap::new();
    headers.insert(
        crate::control_leases::CONTROL_LEASE_HEADER,
        lease.lease_token.parse().expect("header value"),
    );
    let Json(response) = cancel_session(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Path(session_id),
        headers,
    )
    .await
    .expect("controller cancellation");
    assert!(response.ok);
    assert!(matches!(input_rx.recv().await, Some(LoopInput::Cancel)));
}

#[tokio::test]
async fn expired_code_agent_lease_allows_seamless_co_control_for_same_owner() {
    let (mut state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let session_id = create_owned_code_session(&state, "alice", "Expired Control");
    state.session_control_leases = Arc::new(RwLock::new(
        crate::control_leases::SessionControlLeaseRegistry::new(std::time::Duration::from_millis(
            2,
        )),
    ));
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .session_inputs
        .write()
        .await
        .insert(session_id.clone(), input_tx);
    let lease = state
        .session_control_leases
        .write()
        .await
        .take(&session_id, "canvas-a".to_owned(), false)
        .expect("short lease");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let mut stale_headers = HeaderMap::new();
    stale_headers.insert(
        crate::control_leases::CONTROL_LEASE_HEADER,
        lease.lease_token.parse().expect("lease header"),
    );
    let resumed = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        stale_headers,
    )
    .await
    .expect("expired lease should seamlessly resume for same owner");
    assert!(resumed.0.ok);
    assert!(matches!(input_rx.try_recv(), Ok(LoopInput::Cancel)));
    let legacy = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id),
        HeaderMap::new(),
    )
    .await
    .expect("installed client may cancel seamlessly");
    assert!(legacy.0.ok);
    assert!(matches!(input_rx.try_recv(), Ok(LoopInput::Cancel)));
}

#[tokio::test]
async fn session_cancel_rejects_a_foreign_owner_without_signalling() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    create_test_user(&state, "bob");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Alice Session", None, None, Some("alice"))
        .expect("session creation should succeed");
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .session_inputs
        .write()
        .await
        .insert(session_id.clone(), input_tx);
    let child_cancellation = AgentCancellation::new().child_token();
    state.tool_registry.child_agent_registry().register(
        "foreign-owned-child",
        Some(session_id.clone()),
        child_cancellation.clone(),
    );

    let result = cancel_session(
        State(state.clone()),
        Some(current_user("bob", state.working_dir.as_ref())),
        Path(session_id.clone()),
        axum::http::HeaderMap::new(),
    )
    .await;

    assert!(matches!(result, Err(AppError::NotFound(_))));
    assert!(input_rx.try_recv().is_err());
    assert!(!child_cancellation.is_cancelled());
    assert!(
        state
            .session_control_leases
            .write()
            .await
            .snapshot(&session_id)
            .controller
            .is_none(),
        "a foreign tenant must not acquire even compatibility control"
    );
}

#[tokio::test]
async fn session_cancel_is_idempotent_when_the_run_is_inactive() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Idle Session", None, None, Some("alice"))
        .expect("session creation should succeed");
    let child_cancellation = AgentCancellation::new().child_token();
    state.tool_registry.child_agent_registry().register(
        "owned-idle-child",
        Some(session_id.clone()),
        child_cancellation.clone(),
    );

    let control_headers = code_control_headers(&state, &session_id).await;
    let Json(first_response) = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        control_headers.clone(),
    )
    .await
    .unwrap_or_else(|_| panic!("idle cancellation should be idempotent"));
    let Json(second_response) = cancel_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id.clone()),
        control_headers,
    )
    .await
    .unwrap_or_else(|_| panic!("repeated idle cancellation should be idempotent"));

    assert!(first_response.ok);
    assert!(second_response.ok);
    assert!(child_cancellation.is_cancelled());
}

#[tokio::test]
async fn load_owned_session_rejects_legacy_userless_session_for_authenticated_user() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session("Legacy Session", None, None)
        .expect("session creation should succeed");
    let user = current_user("alice", std::path::Path::new("/tmp"));

    let result = super::load_owned_session(&session_manager, &session_id, Some(&user));

    assert!(matches!(result, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn load_owned_session_rejects_authenticated_session_for_local_actor() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Alice Session", None, None, Some("alice"))
        .expect("session creation should succeed");

    let result = super::load_owned_session(&session_manager, &session_id, None);

    assert!(matches!(result, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn list_sessions_resolves_relative_working_dir_filter_within_user_root() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let user_root = temp_dir.join("alice-home");
    let repo_dir = user_root.join("repo");
    std::fs::create_dir_all(&repo_dir).expect("repo dir should exist");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user_with_config(
            "Scoped Session",
            None,
            Some(repo_dir.to_string_lossy().as_ref()),
            Some(repo_dir.to_string_lossy().as_ref()),
            WorkspaceMode::Selected,
            Some("alice"),
            None,
            SessionType::Code,
        )
        .expect("session creation should succeed");
    session_manager
        .set_agent_state(&session_id, "tool_executing")
        .expect("agent state should update");

    let Json(response) = list_sessions(
        State(state),
        Some(current_user("alice", &user_root)),
        Query(ListSessionsQuery {
            working_dir: Some("repo".to_string()),
            include_archived: false,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session list should succeed"));

    assert_eq!(response.len(), 1);
    assert_eq!(response[0].agent_state, "tool_executing");
    assert_eq!(
        response[0].working_dir.as_deref(),
        Some(repo_dir.to_string_lossy().as_ref())
    );
}

#[tokio::test]
async fn presence_heartbeat_tracks_active_controller_for_owned_session() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Owned Session", None, None, Some("alice"))
        .expect("session creation should succeed");

    let Json(response) = heartbeat_session_presence(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Path(session_id),
        Json(SessionPresenceHeartbeatRequest {
            client_id: "client-1".to_string(),
            surface: "web".to_string(),
            capability: crate::presence::PresenceCapability::Controller,
            last_event_sequence: Some(12),
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("presence heartbeat should succeed"));

    assert_eq!(response.active_viewers, 1);
    assert_eq!(response.active_controllers, 1);
    assert_eq!(response.clients.len(), 1);
    assert_eq!(response.clients[0].client_id, "client-1");
    assert_eq!(response.clients[0].last_event_sequence, Some(12));
}

#[tokio::test]
async fn session_state_exposes_recovery_live_partial_and_trace_sequence() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user_with_config(
            "Recoverable Session",
            Some("openai/gpt-5.5"),
            None,
            None,
            WorkspaceMode::Neutral,
            Some("alice"),
            None,
            SessionType::Code,
        )
        .expect("session creation should succeed");
    session_manager
        .set_agent_state(&session_id, "streaming")
        .expect("agent state should update");

    let recovery = SessionRecoveryState::new(
        RecoveryStatus::Streaming,
        Some(LoopStopReason::StreamIdleTimeout),
        None,
        PartialAssistantState {
            citations: Vec::new(),
            text: "partial answer".to_string(),
            thinking: "working notes".to_string(),
            tool_calls: vec![RecoveryToolCall::summary("tool-1", "edit")],
        },
        RecoveryDecision::Resumable {
            latest_user_objective: "finish the contract harness".to_string(),
        },
    );
    session_manager
        .update_recovery_state(&session_id, &recovery)
        .expect("recovery state should persist");

    let trace_event = RuntimeTraceEvent::from_loop_event(
        "run-1",
        42,
        1,
        &LoopEvent::TextDelta {
            delta: "partial answer".to_string(),
        },
    );
    RuntimeTraceStore::new(session_manager.db())
        .append_event(&session_id, &trace_event)
        .expect("runtime trace should persist");

    let Json(response) = get_session_state(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Path(session_id.clone()),
    )
    .await
    .unwrap_or_else(|_| panic!("session state should load"));

    assert_eq!(response.id, session_id);
    assert_eq!(response.agent_state, "streaming");
    assert_eq!(response.recovery.as_ref(), Some(&recovery));
    assert_eq!(
        response
            .live_partial_assistant
            .as_ref()
            .map(|partial| partial.text.as_str()),
        Some("partial answer")
    );
    assert_eq!(response.last_event_sequence, Some(42));
}

#[tokio::test]
async fn session_state_projects_registered_run_across_durable_idle_launch_gap() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user("Continuation launch", None, None, Some("alice"))
        .expect("session creation should succeed");
    session_manager
        .set_agent_state(&session_id, "idle")
        .expect("durable state should model the launch gap");

    let (input_tx, _input_rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .session_inputs
        .write()
        .await
        .insert(session_id.clone(), input_tx);

    let Json(response) = get_session_state(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(session_id),
    )
    .await
    .expect("session state should load");

    assert_eq!(response.agent_state, "streaming");
}

fn seed_trace_snapshot(state: &AppState, session_id: &str) -> Vec<RuntimeTraceEvent> {
    let db = Database::new(&state.db_path).expect("database should open");
    let store = RuntimeTraceStore::new(&db);
    let events = vec![
        LoopEvent::ThinkingDelta {
            thinking: "inspect".to_string(),
        },
        LoopEvent::TextDelta {
            delta: "answer".to_string(),
        },
        LoopEvent::TurnComplete {
            turn: 1,
            has_more: false,
        },
        LoopEvent::Finished {
            session_id: session_id.to_string(),
            stop_reason: LoopStopReason::Completed,
        },
        LoopEvent::TitleGenerated {
            title: "Snapshot complete".to_string(),
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(index, event)| {
        RuntimeTraceEvent::from_loop_event(
            "snapshot-run",
            i64::try_from(index + 1).expect("small sequence"),
            1,
            &event,
        )
    })
    .collect::<Vec<_>>();

    for event in &events {
        store
            .append_event(session_id, event)
            .expect("trace event should persist");
    }
    events
}

#[tokio::test]
async fn session_trace_latest_limit_uses_one_coherent_snapshot() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user(
            "Trace Snapshot",
            None,
            Some(state.working_dir.to_string_lossy().as_ref()),
            Some("alice"),
        )
        .expect("session should create");
    seed_trace_snapshot(&state, &session_id);

    let Json(response) = get_session_trace(
        State(state),
        Some(current_user("alice", &temp_dir)),
        Path(session_id),
        Query(state::GetSessionTraceQuery {
            limit: Some(2),
            after_sequence: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("trace endpoint should succeed"));

    assert_eq!(response.summary.total_events, 5);
    assert_eq!(
        response.summary.last_stop_reason,
        Some(LoopStopReason::Completed)
    );
    assert_eq!(response.latest_sequence, Some(5));
    assert_eq!(
        response
            .events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        vec![4, 5]
    );
}

#[tokio::test]
async fn session_trace_after_sequence_applies_limit_without_changing_snapshot_metadata() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user(
            "Incremental Trace Snapshot",
            None,
            Some(state.working_dir.to_string_lossy().as_ref()),
            Some("alice"),
        )
        .expect("session should create");
    seed_trace_snapshot(&state, &session_id);

    let Json(response) = get_session_trace(
        State(state),
        Some(current_user("alice", &temp_dir)),
        Path(session_id),
        Query(state::GetSessionTraceQuery {
            limit: Some(2),
            after_sequence: Some(2),
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("trace endpoint should succeed"));

    assert_eq!(response.summary.total_events, 5);
    assert_eq!(
        response.summary.last_stop_reason,
        Some(LoopStopReason::Completed)
    );
    assert_eq!(response.latest_sequence, Some(5));
    assert_eq!(
        response
            .events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
}

#[tokio::test]
async fn get_session_state_exposes_awaiting_input_details_after_reload() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user_with_config(
            "Awaiting Input Session",
            Some("openai/gpt-5.5"),
            None,
            None,
            WorkspaceMode::Neutral,
            Some("alice"),
            None,
            SessionType::Code,
        )
        .expect("session creation should succeed");
    session_manager
        .set_agent_state(&session_id, "idle")
        .expect("agent state should simulate a fresh server process");

    let pending_interactions = vec![
        PendingInteractionSnapshot::ask_user_from_call(
            "ask-1",
            &serde_json::json!({
                "questions": [{
                    "header": "Choose deploy target",
                    "question": "Which environment should Krusty continue against?",
                    "options": [{ "label": "staging", "description": "Safe validation" }],
                    "multi_select": false
                }]
            }),
        ),
        PendingInteractionSnapshot::tool_approval_from_call(
            "tool-1",
            "edit",
            &serde_json::json!({
                "file_path": "src/lib.rs",
                "api_token": "super-secret-token",
                "content": "raw file content should not be replayed to clients"
            }),
        ),
        PendingInteractionSnapshot::plan_confirm(
            "plan-1",
            "Ship reload-safe prompts",
            2,
            vec![PendingPlanTaskSnapshot {
                description: "Expose the server contract".to_string(),
                completed: false,
            }],
        ),
    ];
    let recovery = SessionRecoveryState::new_with_pending_interactions(
        RecoveryStatus::AwaitingInput,
        Some(LoopStopReason::AwaitingInput),
        None,
        PartialAssistantState::default(),
        pending_interactions.clone(),
        RecoveryDecision::NonResumable {
            reason: RecoveryNonResumableReason::AwaitingHumanInput,
        },
    );
    session_manager
        .update_recovery_state(&session_id, &recovery)
        .expect("recovery state should persist");

    let Json(response) = get_session_state(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Path(session_id.clone()),
    )
    .await
    .unwrap_or_else(|_| panic!("session state should load"));

    assert_eq!(response.id, session_id);
    assert_eq!(response.agent_state, "idle");
    assert_eq!(response.recovery.as_ref(), Some(&recovery));
    assert_eq!(response.pending_interactions, pending_interactions);

    let PendingInteractionSnapshot::ToolApproval { tool_call } = &response.pending_interactions[1]
    else {
        panic!("expected a tool approval pending interaction");
    };
    assert_eq!(tool_call.arguments.value["file_path"], "src/lib.rs");
    assert_eq!(tool_call.arguments.value["api_token"], "[REDACTED]");
    assert!(tool_call
        .arguments
        .redacted_paths
        .contains(&"$.api_token".to_string()));
}

#[tokio::test]
async fn pinch_model_contract_resolves_persisted_exact_key_and_runtime_context() {
    let (state, _temp_dir) = create_test_state();
    let narrow = ModelMetadata::new("shared-pinch", "Narrow", ProviderId::MiniMax)
        .with_context(8_192, 2_048)
        .with_transport(ApiFormat::Anthropic);
    let exact = ModelMetadata::new("shared-pinch", "Exact", ProviderId::OpenRouter)
        .with_context(500_000, 32_768)
        .with_transport(ApiFormat::OpenAI);
    let exact_key = exact.key();
    state
        .model_registry
        .set_models(ProviderId::MiniMax, vec![narrow])
        .await;
    state
        .model_registry
        .set_models(ProviderId::OpenRouter, vec![exact])
        .await;
    state
        .credential_store
        .write()
        .await
        .set(ProviderId::OpenRouter, "openrouter-test-key".to_string());

    let manager =
        open_session_manager(&state).unwrap_or_else(|_| panic!("session manager should open"));
    let session_id = manager
        .create_session("Exact pinch", Some("shared-pinch"), None)
        .expect("session should create");
    manager
        .update_session_model_selection(&session_id, Some(&exact_key), Some("pinch-runtime"))
        .expect("exact selection should persist");

    let source = manager
        .get_session(&session_id)
        .expect("session should load")
        .expect("session should exist");
    let persisted_key = source.model_key.as_ref().expect("exact key should load");
    let client = state
        .resolve_ai_client_for_key_for_user(persisted_key, source.user_id.as_deref())
        .await
        .expect("exact pinch client should resolve");
    let effective_window = effective_context_window_for_runtime(
        client.config().uses_chatgpt_codex_format(),
        client.resolved_model().capabilities.context_window,
    );

    assert_eq!(client.resolved_model().key, exact_key);
    assert_eq!(client.provider_id(), ProviderId::OpenRouter);
    assert_eq!(effective_window, 500_000);
}

#[tokio::test]
async fn pinch_session_includes_project_context_and_ranked_files() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let exact_metadata = ModelMetadata::new(
        "claude-3-5-sonnet",
        "Claude 3.5 Sonnet",
        ProviderId::Anthropic,
    )
    .with_context(200_000, 8_192)
    .with_transport(ApiFormat::Anthropic);
    let exact_key = exact_metadata.key();
    state
        .model_registry
        .set_models_with_catalog(
            ProviderId::Anthropic,
            vec![exact_metadata],
            Some(ModelCatalogSource::Curated),
            Some("pinch-catalog".to_string()),
        )
        .await;

    let workspace = state.working_dir.as_ref();
    let source_file = workspace.join("src/lib.rs");
    std::fs::create_dir_all(source_file.parent().expect("parent dir should exist"))
        .expect("src dir should exist");
    std::fs::write(
        workspace.join("AGENTS.md"),
        "# Workspace Rules\nPreserve session context.\n",
    )
    .expect("project instructions should write");
    std::fs::write(
        &source_file,
        "pub fn important() -> &'static str { \"hello\" }\n",
    )
    .expect("source file should write");

    let session_manager = match open_session_manager(&state) {
        Ok(session_manager) => session_manager,
        Err(_) => panic!("session manager should open"),
    };
    let session_id = session_manager
        .create_session_for_user(
            "Pinch Source",
            Some("claude-3-5-sonnet"),
            Some(workspace.to_string_lossy().as_ref()),
            Some("alice"),
        )
        .expect("session should create");
    session_manager
        .update_session_model_selection(&session_id, Some(&exact_key), Some("pinch-catalog"))
        .expect("exact pinch model should persist");

    let user_message =
        serde_json::json!([{ "type": "text", "text": "Continue refining the server pinch flow." }])
            .to_string();
    let assistant_message =
            serde_json::json!([{ "type": "text", "text": "I inspected the route and found missing continuation context." }])
                .to_string();
    session_manager
        .save_message(&session_id, "user", &user_message)
        .expect("user message should save");
    session_manager
        .save_message(&session_id, "assistant", &assistant_message)
        .expect("assistant message should save");

    let plan_manager =
        PlanManager::new((*state.db_path).clone()).expect("plan manager should open");
    let plan = PlanFile::from_markdown(
        r#"# Plan: Server Pinch Follow-up

Created: 2026-04-06 12:00 UTC
Session: placeholder
Working Directory: placeholder
Status: in_progress

---

## Phase 1: Continuation

- [ ] Task 1.1: Keep session continuity
"#,
    )
    .expect("plan should parse");
    plan_manager
        .save_plan_for_session(&session_id, &plan)
        .expect("plan should save");

    session_manager
            .db()
            .conn()
            .execute(
                "INSERT INTO file_activity (session_id, file_path, read_count, write_count, edit_count, last_accessed, user_referenced)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                (
                    &session_id,
                    "src/lib.rs",
                    2_i64,
                    1_i64,
                    0_i64,
                    Utc::now().to_rfc3339(),
                    1_i64,
                ),
            )
            .expect("file activity should insert");

    let Json(response) = pinch_session(
        State(state.clone()),
        Some(current_user("alice", workspace)),
        Path(session_id.clone()),
        Json(PinchRequest {
            preservation_hints: Some("Keep the route semantics intact.".to_string()),
            direction: Some("Continue the server audit.".to_string()),
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("pinch should succeed"));

    assert_eq!(response.session.id, session_id);
    assert_eq!(response.session.model_key, Some(exact_key));
    assert_eq!(
        response.session.model_catalog_revision.as_deref(),
        Some("pinch-catalog")
    );
    assert!(response.checkpoint_id.is_some());
    assert!(response.replaced_messages.unwrap_or(0) > 0);

    let messages = session_manager
        .load_session_messages(&response.session.id)
        .expect("compacted messages should load");
    let combined = messages
        .iter()
        .map(|(_, content)| content.as_str())
        .collect::<String>();

    assert!(combined.contains("Conversation Compacted"));
    assert!(combined.contains("Continue the server audit."));
    assert!(combined.contains("src/lib.rs"));
    assert!(
        !combined.contains("Task 1.1: Keep session continuity"),
        "canonical active plan state must be reinjected at request time, not duplicated in history"
    );
    assert!(plan_manager
        .get_active_plan(&session_id)
        .expect("active plan lookup")
        .is_some());
}

#[tokio::test]
async fn pinch_session_rejects_an_active_session_writer() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let workspace = state.working_dir.as_ref();
    let session_manager = match open_session_manager(&state) {
        Ok(manager) => manager,
        Err(_) => panic!("session manager"),
    };
    let session_id = session_manager
        .create_session_for_user(
            "Busy Pinch",
            None,
            Some(workspace.to_string_lossy().as_ref()),
            Some("alice"),
        )
        .expect("session");
    let _guard = state
        .try_lock_session(&session_id)
        .await
        .expect("first session writer lock");

    let result = pinch_session(
        State(state.clone()),
        Some(current_user("alice", workspace)),
        Path(session_id.clone()),
        Json(PinchRequest {
            preservation_hints: None,
            direction: None,
        }),
    )
    .await;

    assert!(matches!(result, Err(AppError::Conflict(message)) if message.contains("busy")));
}

#[tokio::test]
async fn pinch_session_resolves_legacy_relative_working_dir_against_user_home() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let user_root = temp_dir.join("alice-home");
    let repo_dir = user_root.join("repo");
    std::fs::create_dir_all(&repo_dir).expect("repo dir should exist");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let session_id = session_manager
        .create_session_for_user_with_config(
            "Legacy Relative Session",
            None,
            Some("repo"),
            Some("repo"),
            WorkspaceMode::Selected,
            Some("alice"),
            None,
            SessionType::Code,
        )
        .expect("session should create");
    let user_message =
        serde_json::json!([{ "type": "text", "text": "Continue from the last session." }])
            .to_string();
    let assistant_message =
        serde_json::json!([{ "type": "text", "text": "I will resume the work." }]).to_string();
    session_manager
        .save_message(&session_id, "user", &user_message)
        .expect("user message should save");
    session_manager
        .save_message(&session_id, "assistant", &assistant_message)
        .expect("assistant message should save");

    let Json(response) = pinch_session(
        State(state),
        Some(current_user("alice", &user_root)),
        Path(session_id.clone()),
        Json(PinchRequest {
            preservation_hints: None,
            direction: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("pinch should succeed"));

    assert_eq!(response.session.id, session_id);

    let expected = repo_dir.to_string_lossy().to_string();
    assert_eq!(
        response.session.working_dir.as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(
        response.session.project_dir.as_deref(),
        Some(expected.as_str())
    );
}

#[test]
fn live_partial_assistant_only_surfaces_for_active_states() {
    let recovery = mitsuro_core::storage::SessionRecoveryState::new(
        mitsuro_core::storage::RecoveryStatus::Streaming,
        None,
        None,
        mitsuro_core::storage::PartialAssistantState {
            citations: Vec::new(),
            text: "partial".to_string(),
            thinking: "reasoning".to_string(),
            tool_calls: Vec::new(),
        },
        mitsuro_core::storage::RecoveryDecision::Resumable {
            latest_user_objective: "finish task".to_string(),
        },
    );

    assert!(super::state::live_partial_assistant_for_state("idle", Some(&recovery)).is_none());

    let live = super::state::live_partial_assistant_for_state("streaming", Some(&recovery))
        .expect("active state should surface live partial");
    assert_eq!(live.text, "partial");
    assert_eq!(live.thinking, "reasoning");
}

#[tokio::test]
async fn create_session_persists_exact_model_key_and_catalog_revision() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let mut metadata = ModelMetadata::new("shared-model", "Shared via Grok", ProviderId::Grok);
    metadata.api_format = ApiFormat::OpenAIResponses;
    let key = ModelKey::from_metadata(&metadata);
    state
        .model_registry
        .set_models_with_catalog(
            ProviderId::Grok,
            vec![metadata],
            Some(ModelCatalogSource::LiveDynamic),
            Some("catalog-exact-test".to_string()),
        )
        .await;

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Exact model".to_string()),
            model: Some("shared-model".to_string()),
            model_key: Some(key.clone()),
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("exact session creation should succeed"));

    assert_eq!(created.model.as_deref(), Some("shared-model"));
    assert_eq!(created.model_key, Some(key.clone()));
    assert_eq!(
        created.model_catalog_revision.as_deref(),
        Some("catalog-exact-test")
    );
    let persisted = open_session_manager(&state)
        .unwrap_or_else(|_| panic!("session manager should open"))
        .get_session(&created.id)
        .expect("session should load")
        .expect("session should exist");
    assert_eq!(persisted.model_key, Some(key));
    assert_eq!(
        persisted.model_catalog_revision.as_deref(),
        Some("catalog-exact-test")
    );
}

#[tokio::test]
async fn session_routes_normalize_blank_model_input_to_none() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Whitespace Model".to_string()),
            model: Some("   ".to_string()),
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    assert_eq!(created.model, None);

    let Json(updated) = update_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(created.id.clone()),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            mode: None,
            model: Some("  gpt-5  ".to_string()),
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session update should succeed"));

    assert_eq!(updated.model.as_deref(), Some("gpt-5"));

    let Json(cleared) = update_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(created.id),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            mode: None,
            model: Some("   ".to_string()),
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session update should succeed"));

    assert_eq!(cleared.model, None);
}

#[tokio::test]
async fn session_routes_apply_workspace_updates() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let project_dir = state.working_dir.join("demo-app");
    std::fs::create_dir_all(&project_dir).expect("project dir should exist");

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Workspace Update".to_string()),
            model: None,
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    let Json(updated) = update_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(created.id.clone()),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: Some(project_dir.to_string_lossy().to_string()),
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Created),
            mode: None,
            model: None,
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("workspace update should succeed"));

    assert_eq!(
        updated.project_dir.as_deref(),
        Some(project_dir.to_string_lossy().as_ref())
    );
    assert_eq!(
        updated.working_dir.as_deref(),
        Some(project_dir.to_string_lossy().as_ref())
    );
    assert_eq!(updated.workspace_mode, WorkspaceMode::Created);

    let Json(neutral) = update_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(created.id),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Neutral),
            mode: None,
            model: None,
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("neutral workspace update should succeed"));

    assert_eq!(neutral.project_dir, None);
    assert_eq!(neutral.working_dir, None);
    assert_eq!(neutral.workspace_mode, WorkspaceMode::Neutral);
}

#[tokio::test]
async fn session_routes_reject_invalid_workspace_payloads() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Json(CreateSessionRequest {
            title: Some("Workspace Validation".to_string()),
            model: None,
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    let result = update_session(
        State(state),
        Some(current_user("alice", std::path::Path::new("/tmp"))),
        Path(created.id),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: Some(WorkspaceMode::Created),
            mode: None,
            model: None,
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await;

    match result {
        Err(AppError::BadRequest(message)) => {
            assert_eq!(
                message,
                "workspace modes 'selected' and 'created' require a project_dir"
            );
        }
        Ok(_) => panic!("invalid workspace update should fail"),
        Err(_) => panic!("invalid workspace update should fail with bad request"),
    }
}

#[tokio::test]
async fn session_routes_reject_working_dir_updates_outside_user_root() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let user_root = temp_dir.join("alice-home");
    let outside_root = temp_dir.join("outside");
    std::fs::create_dir_all(&user_root).expect("user root should exist");
    std::fs::create_dir_all(&outside_root).expect("outside root should exist");

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", &user_root)),
        Json(CreateSessionRequest {
            title: Some("Workspace Validation".to_string()),
            model: None,
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("session creation should succeed"));

    let result = update_session(
        State(state),
        Some(current_user("alice", &user_root)),
        Path(created.id),
        Json(UpdateSessionRequest {
            title: None,
            project_dir: None,
            working_dir: Some(outside_root.to_string_lossy().to_string()),
            workspace_mode: None,
            mode: None,
            model: None,
            model_key: None,
            target_branch: None,
            permission_mode: None,
            pinned: None,
            archived: None,
        }),
    )
    .await;

    assert!(matches!(result, Err(AppError::BadRequest(_))));
}

#[tokio::test]
async fn tree_and_wait_routes_enforce_ownership_and_work_end_to_end() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    create_test_user(&state, "bob");
    let alice_root = temp_dir.join("alice-home");
    let bob_root = temp_dir.join("bob-home");
    std::fs::create_dir_all(&alice_root).expect("alice root");
    std::fs::create_dir_all(&bob_root).expect("bob root");

    let (_, Json(created)) = create_session(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        Json(CreateSessionRequest {
            title: Some("Tree & Waits".to_string()),
            model: None,
            model_key: None,
            project_dir: None,
            working_dir: None,
            workspace_mode: None,
            target_branch: None,
            session_type: None,
            permission_mode: None,
        }),
    )
    .await
    .expect("create session");

    let sessions = open_session_manager(&state).expect("session manager");
    sessions
        .save_message(&created.id, "user", r#"[{"type":"text","text":"step 1"}]"#)
        .unwrap();
    sessions
        .save_message(
            &created.id,
            "assistant",
            r#"[{"type":"text","text":"reply 1"}]"#,
        )
        .unwrap();
    sessions
        .save_message(
            &created.id,
            "user",
            r#"[{"type":"text","text":"branch A"}]"#,
        )
        .unwrap();

    // Foreign owner cannot read tree.
    let foreign = super::tree::get_session_tree(
        State(state.clone()),
        Some(current_user("bob", &bob_root)),
        Path(created.id.clone()),
    )
    .await;
    assert!(foreign.is_err());

    let Json(tree) = super::tree::get_session_tree(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        Path(created.id.clone()),
    )
    .await
    .expect("get tree");
    assert_eq!(tree.nodes.len(), 3);
    let target_id = tree.nodes[1].id;

    let Json(switched) = super::tree::switch_session_branch(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        axum::http::HeaderMap::new(),
        Path(created.id.clone()),
        Json(
            serde_json::from_value(serde_json::json!({
                "target_message_id": target_id,
                "summarize_abandoned": true
            }))
            .unwrap(),
        ),
    )
    .await
    .expect("switch branch");
    assert!(switched.branch_summary_message_id.is_some());
    assert_eq!(switched.active_message_count, 3);

    // Durable waits lifecycle: create, list, cancel.
    let (status, Json(wait)) = super::waits::create_session_wait(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        axum::http::HeaderMap::new(),
        Path(created.id.clone()),
        Json(
            serde_json::from_value(serde_json::json!({
                "kind": "webhook",
                "target_id": "ci-callback",
                "payload": {"prompt": "Resume after CI passes"}
            }))
            .unwrap(),
        ),
    )
    .await
    .expect("create wait");
    assert_eq!(status, axum::http::StatusCode::CREATED);

    let Json(listed) = super::waits::list_session_waits(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        Path(created.id.clone()),
        axum::extract::Query(
            serde_json::from_value(serde_json::json!({ "pending_only": true })).unwrap(),
        ),
    )
    .await
    .expect("list waits");
    assert_eq!(listed.waits.len(), 1);
    assert_eq!(listed.waits[0].wait_id, wait.wait_id);

    let cancel_status = super::waits::cancel_session_wait(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        axum::http::HeaderMap::new(),
        Path((created.id.clone(), wait.wait_id.clone())),
    )
    .await
    .expect("cancel wait");
    assert_eq!(cancel_status, axum::http::StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn continuity_and_draft_routes_prioritize_directory_live_and_draft_then_global() {
    let (state, temp_dir) = create_test_state();
    create_test_user(&state, "alice");
    let alice_root = temp_dir.join("alice-home");
    let repo_a = alice_root.join("repo-a");
    let repo_b = alice_root.join("repo-b");
    std::fs::create_dir_all(&repo_a).expect("repo a");
    std::fs::create_dir_all(&repo_b).expect("repo b");
    let repo_a_str = repo_a.to_string_lossy().to_string();
    let repo_b_str = repo_b.to_string_lossy().to_string();

    let (sess_a1, sess_a2, sess_b1) = {
        let db = state.db_pool.get().expect("db");
        let mgr = SessionManager::new(db.into_inner());
        let a1 = mgr
            .create_session_for_user("Repo A Idle", None, Some(&repo_a_str), Some("alice"))
            .expect("a1");
        let a2 = mgr
            .create_session_for_user("Repo A Drafted", None, Some(&repo_a_str), Some("alice"))
            .expect("a2");
        let b1 = mgr
            .create_session_for_user("Repo B Active", None, Some(&repo_b_str), Some("alice"))
            .expect("b1");
        mitsuro_core::storage::SessionDraftStore::new(mgr.db())
            .record_active_session(Some("alice"), &b1, Some(&repo_b_str), Some("ios"))
            .expect("record active");
        (a1, a2, b1)
    };

    // PUT /api/sessions/:id/draft saves & fans out live draft.
    let mut headers = HeaderMap::new();
    headers.insert("x-mitsuro-client-id", "ios-1".parse().unwrap());
    headers.insert("x-mitsuro-surface", "ios".parse().unwrap());
    let Json(saved_draft) = super::continuity::put_session_draft(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        Path(sess_a2.clone()),
        headers.clone(),
        Json(mitsuro_protocol::UpdateDraftRequest {
            text: "draft in repo A".to_string(),
            cursor_offset: Some(15),
            base_revision: None,
            client_id: None,
            surface: None,
        }),
    )
    .await
    .expect("put draft");
    assert_eq!(saved_draft.text, "draft in repo A");
    assert_eq!(saved_draft.revision, 1);

    // GET /api/sessions/continuity?working_dir=repo_a picks the drafted repo A session.
    let Json(cont_a) = super::continuity::get_workspace_continuity(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        axum::extract::Query(super::continuity::ContinuityQuery {
            working_dir: Some(repo_a_str.clone()),
        }),
    )
    .await
    .expect("continuity repo a");
    assert_eq!(
        cont_a.directory_session_id.as_deref(),
        Some(sess_a2.as_str())
    );
    assert_eq!(
        cont_a.recommended_session_id.as_deref(),
        Some(sess_a2.as_str())
    );
    assert_eq!(
        cont_a.recommendation_reason.as_deref(),
        Some("directory_draft")
    );
    assert_eq!(
        cont_a.global_active_session_id.as_deref(),
        Some(sess_b1.as_str())
    );
    assert_eq!(cont_a.global_active_surface.as_deref(), Some("ios"));

    // Global continuity without working_dir recommends repo B active session.
    let Json(cont_global) = super::continuity::get_workspace_continuity(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        axum::extract::Query(super::continuity::ContinuityQuery { working_dir: None }),
    )
    .await
    .expect("continuity global");
    assert_eq!(
        cont_global.recommended_session_id.as_deref(),
        Some(sess_b1.as_str())
    );
    assert_eq!(cont_global.active_drafts.len(), 1);

    // Live session in repo A beats drafted session in repo A.
    {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state
            .session_inputs
            .write()
            .await
            .insert(sess_a1.clone(), tx);
    }
    let Json(cont_a_live) = super::continuity::get_workspace_continuity(
        State(state.clone()),
        Some(current_user("alice", &alice_root)),
        axum::extract::Query(super::continuity::ContinuityQuery {
            working_dir: Some(repo_a_str),
        }),
    )
    .await
    .expect("continuity repo a live");
    assert_eq!(
        cont_a_live.recommended_session_id.as_deref(),
        Some(sess_a1.as_str())
    );
    assert_eq!(
        cont_a_live.recommendation_reason.as_deref(),
        Some("directory_live")
    );

    // DELETE /api/sessions/:id/draft clears draft and bumps revision.
    let Json(cleared) = super::continuity::delete_session_draft(
        State(state),
        Some(current_user("alice", &alice_root)),
        Path(sess_a2),
        headers,
    )
    .await
    .expect("delete draft");
    assert!(cleared.text.is_empty());
    assert_eq!(cleared.revision, 2);
}

#[tokio::test]
async fn list_sessions_hides_children_and_children_endpoint_merges_live_and_persisted() {
    let (state, _temp_dir) = create_test_state();
    create_test_user(&state, "alice");

    let session_manager =
        SessionManager::new(Database::new(&state.db_path).expect("database should open"));
    let parent_id = session_manager
        .create_session_for_user("Main Game Thread", None, None, Some("alice"))
        .expect("parent session");
    let live_child_id = session_manager
        .create_child_session(
            Some(&parent_id),
            "Agent: Build art.js",
            Some("gpt-6.2-astra"),
            None,
            None,
            WorkspaceMode::Neutral,
            Some("alice"),
            mitsuro_core::tools::registry::PermissionMode::Autonomous,
        )
        .expect("live child");
    let done_child_id = session_manager
        .create_child_session(
            Some(&parent_id),
            "Agent: Build index.html",
            Some("gpt-6.2-astra"),
            None,
            None,
            WorkspaceMode::Neutral,
            Some("alice"),
            mitsuro_core::tools::registry::PermissionMode::Autonomous,
        )
        .expect("done child");

    // Persist a [BACKGROUND AGENT COMPLETE] wake on the parent for `done_child_id`.
    let wake = format!(
        "[BACKGROUND AGENT COMPLETE]\nchild_session_id: {done_child_id}\nmode: write\nmodel: inherit\nstatus: completed (completed)\ntool_calls: 9\ntokens_used: 21188\n\nResult:\nUpdated index.html."
    );
    session_manager
        .save_message(
            &parent_id,
            "user",
            &serde_json::json!([{ "type": "text", "text": wake }]).to_string(),
        )
        .expect("save completion wake");

    // Register live telemetry for `live_child_id`.
    let cancel = AgentCancellation::new().child_token();
    state
        .tool_registry
        .child_agent_registry()
        .register_with_meta(
            live_child_id.clone(),
            Some(parent_id.clone()),
            "Art Builder".to_string(),
            "Build art.js".to_string(),
            mitsuro_core::agent::SpawnAgentMode::Write,
            mitsuro_core::agent::SpawnAgentModel::Inherit,
            true,
            false,
            cancel,
        );
    state.tool_registry.child_agent_registry().record_activity(
        &live_child_id,
        Some(Some("write".to_string())),
        Some(3),
        Some(4200),
        None,
    );

    // Top-level GET /api/sessions must NOT return child sessions.
    let Json(top_level) = super::crud::list_sessions(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        axum::extract::Query(super::crud::ListSessionsQuery {
            working_dir: None,
            include_archived: true,
        }),
    )
    .await
    .expect("list_sessions");
    let top_ids: Vec<&str> = top_level.iter().map(|s| s.id.as_str()).collect();
    assert!(top_ids.contains(&parent_id.as_str()));
    assert!(!top_ids.contains(&live_child_id.as_str()));
    assert!(!top_ids.contains(&done_child_id.as_str()));

    // Parent-scoped GET /api/sessions/:id/children returns both, running first.
    let Json(children) = super::children::list_session_children(
        State(state.clone()),
        Some(current_user("alice", state.working_dir.as_ref())),
        Path(parent_id.clone()),
    )
    .await
    .expect("list_session_children");
    assert_eq!(children.len(), 2);
    assert_eq!(children[0].child_session_id, live_child_id);
    assert_eq!(children[0].title, "Art Builder");
    assert_eq!(children[0].status, "running");
    assert_eq!(children[0].current_tool.as_deref(), Some("write"));
    assert_eq!(children[0].tool_calls, 3);
    assert_eq!(children[0].tokens_used, 4200);

    assert_eq!(children[1].child_session_id, done_child_id);
    assert_eq!(children[1].status, "completed");
    assert_eq!(children[1].tool_calls, 9);
    assert_eq!(children[1].tokens_used, 21188);
    assert!(children[1]
        .summary
        .as_deref()
        .is_some_and(|s| s.contains("Updated index.html.")));
}
