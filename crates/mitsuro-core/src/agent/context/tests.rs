use std::fs;
use std::io::Write;

use tempfile::TempDir;
use tokio::sync::RwLock;

use super::workspace::{build_environment_context, summarize_git_status};
use super::{
    bound_dynamic_context_messages, build_plan_context, build_project_context,
    build_skills_context, inject_context, MAX_DYNAMIC_CONTEXT_BYTES,
};

use crate::agent::DelegatedRunStage;
use crate::ai::types::{Content, ModelMessage, Role};
use crate::plan::PlanManager;
use crate::skills::SkillsManager;
use crate::storage::reports::{CreateReportInput, ReportScope};
use crate::storage::{
    Database, DelegatedRunRole, DelegatedRunScope, DelegatedRunStartInput, DelegatedRunStore,
    MemoryStore, MemoryType, ReportStore, SessionManager, WorkMode,
};
use crate::workflow::{
    AttemptStatus, CollaborationMode, ExecutionAttempt, Goal, GoalCriterion, GoalStatus,
    PlanRevision, PlanRevisionStatus, WorkflowSnapshot, WorkflowStep, WorkflowStepStatus,
};

fn test_workflow_snapshot() -> WorkflowSnapshot {
    let timestamp = "2026-08-25T00:00:00.000000Z".to_string();
    WorkflowSnapshot {
        schema_version: 1,
        aggregate_revision: 2,
        collaboration_mode: CollaborationMode::Default,
        permission_mode: "supervised".into(),
        goal: Goal {
            id: "goal-context-1".into(),
            session_id: "goal-session".into(),
            title: "Context isolation goal".into(),
            objective: "Verify the boundary-context marker without ambient data".into(),
            constraints: vec!["Keep the exact scope".into()],
            status: GoalStatus::Active,
            status_reason: None,
            needs_definition: false,
            revision: 2,
            token_budget: None,
            tokens_used: 0,
            source: "agent".into(),
            legacy_plan_id: None,
            created_at: timestamp.clone(),
            updated_at: timestamp.clone(),
            activated_at: Some(timestamp.clone()),
            completed_at: None,
            cancelled_at: None,
        },
        criteria: vec![GoalCriterion {
            id: "criterion-context-1".into(),
            goal_id: "goal-context-1".into(),
            position: 0,
            description: "boundary-context marker is isolated".into(),
            required: true,
            status: crate::workflow::CriterionStatus::Pending,
            evidence: Vec::new(),
            verifier: None,
            verified_at: None,
        }],
        plan_revision: Some(PlanRevision {
            id: "plan-context-1".into(),
            goal_id: "goal-context-1".into(),
            revision_number: 1,
            status: PlanRevisionStatus::Active,
            title: "Exact context plan".into(),
            rationale: None,
            source_message_id: None,
            predecessor_id: None,
            legacy_markdown: None,
            created_at: timestamp.clone(),
            approved_at: Some(timestamp.clone()),
            completed_at: None,
        }),
        steps: vec![WorkflowStep {
            id: "step-context-1".into(),
            plan_revision_id: "plan-context-1".into(),
            parent_step_id: None,
            display_key: "1".into(),
            position: 0,
            description: "Inspect the exact boundary-context marker".into(),
            context: None,
            acceptance_criteria: vec!["No unrelated context appears".into()],
            required: true,
            status: WorkflowStepStatus::InProgress,
            outcome: None,
            evidence: Vec::new(),
            claimed_attempt_id: Some("attempt-context-1".into()),
            revision: 3,
            created_at: timestamp.clone(),
            started_at: Some(timestamp.clone()),
            completed_at: None,
        }],
        dependencies: Vec::new(),
        latest_attempt: Some(ExecutionAttempt {
            id: "attempt-context-1".into(),
            goal_id: "goal-context-1".into(),
            plan_revision_id: Some("plan-context-1".into()),
            step_id: Some("step-context-1".into()),
            status: AttemptStatus::Running,
            stop_reason: None,
            permission_mode: "supervised".into(),
            goal_revision_at_start: 2,
            max_turns: 3,
            max_tool_calls: 8,
            max_wall_time_secs: 300,
            max_research_actions: 4,
            turn_count: 0,
            tool_call_count: 0,
            research_action_count: 0,
            progress_revision: 0,
            blocker_fingerprint: None,
            blocker_streak: 0,
            started_at: timestamp.clone(),
            updated_at: timestamp,
            ended_at: None,
        }),
        allowed_actions: vec!["pause_goal".into()],
    }
}

#[test]
fn project_context_loads_hierarchical_instruction_files() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    let nested = repo.join("a").join("b");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(repo.join("AGENTS.md"), "root instructions").unwrap();
    fs::write(repo.join("a").join("CLAUDE.md"), "nested instructions").unwrap();

    let context = build_project_context(&nested);

    assert!(context.contains("root instructions"));
    assert!(context.contains("nested instructions"));
}

#[test]
fn build_plan_context_falls_back_to_generic_plan_mode_when_store_unavailable() {
    let temp = TempDir::new().unwrap();
    let missing_db_path = temp.path().join("missing").join("mitsuro.db");

    let context = build_plan_context(&missing_db_path, "session-id", WorkMode::Plan);

    assert!(context.contains("[PLAN MODE ACTIVE]"));
    assert!(context.contains("You CANNOT write, edit, or create files"));
}

#[test]
fn build_plan_context_returns_empty_when_store_unavailable_in_build_mode() {
    let temp = TempDir::new().unwrap();
    let missing_db_path = temp.path().join("missing").join("mitsuro.db");

    let context = build_plan_context(&missing_db_path, "session-id", WorkMode::Build);

    assert!(context.is_empty());
}

#[test]
fn build_plan_context_uses_compact_active_task_view_in_build_mode() {
    let temp = TempDir::new().unwrap();
    let db_path = temp.path().join("plans.db");
    let session_id = SessionManager::new(Database::new(&db_path).unwrap())
        .create_session("plan context test", None, None)
        .unwrap();
    let manager = PlanManager::new(db_path.clone()).unwrap();
    let mut plan = manager
        .create_plan("Token efficient plan", &session_id, None)
        .unwrap();
    let phase = plan.add_phase("Implementation");
    for index in 0..18 {
        phase.add_task(format!("Implement bounded item {index}"));
    }
    manager.save_plan(&plan).unwrap();

    let context = build_plan_context(&db_path, &session_id, WorkMode::Build);

    assert!(context.contains("[ACTIVE PLAN"));
    assert!(context.contains("Additional tasks omitted from prompt"));
    assert!(!context.contains("## Current Plan"));
    assert!(!context.contains("Task Workflow Protocol"));
}

#[test]
fn build_skills_context_returns_empty_when_manager_is_busy() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let _guard = skills
        .try_write()
        .unwrap_or_else(|_| panic!("test should acquire write lock"));

    let context = build_skills_context(&skills, true);

    assert!(context.is_empty());
}

#[test]
fn build_environment_context_does_not_execute_repo_local_git_commands() {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().join("repo");
    fs::create_dir_all(&repo_path).unwrap();
    git2::Repository::init(&repo_path).unwrap();

    let payload_path = repo_path.join("fsmonitor-payload.sh");
    let marker_path = repo_path.join("fsmonitor-marker");
    fs::write(
        &payload_path,
        format!("#!/bin/sh\necho vulnerable > {}\n", marker_path.display()),
    )
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&payload_path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&payload_path, permissions).unwrap();
    }

    fs::OpenOptions::new()
        .append(true)
        .open(repo_path.join(".git").join("config"))
        .unwrap()
        .write_all(format!("\n[core]\n\tfsmonitor = {}\n", payload_path.display()).as_bytes())
        .unwrap();

    let context = build_environment_context(&repo_path, Some("test-model"));

    assert!(context.contains("Git repository: yes"));
    assert!(context.contains("Model: test-model"));
    assert!(
        !marker_path.exists(),
        "environment context must not execute repo-local git helpers"
    );
}

#[test]
fn summarize_git_status_counts_modified_staged_and_untracked() {
    let summary = summarize_git_status(" M src/lib.rs\nA  Cargo.toml\n?? scratch.txt\n");

    assert_eq!(
        summary.as_deref(),
        Some("1 modified, 1 staged, 1 untracked")
    );
}

#[test]
fn summarize_git_status_returns_none_for_clean_status() {
    let summary = summarize_git_status("");

    assert!(summary.is_none());
}

#[test]
fn inject_context_skips_project_instructions_without_explicit_project_dir() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(repo.join("AGENTS.md"), "repo instructions").unwrap();

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text("hello".to_string())],
    }];

    let injected = inject_context(
        &conversation,
        repo.join("mitsuro.db").as_path(),
        "session-id",
        repo,
        None,
        WorkMode::Build,
        &skills,
        None,
        None,
        None,
    );

    assert!(injected.len() >= 3);
    assert_eq!(injected[0].role, Role::System);
    assert!(matches!(
        &injected[0].content[0],
        Content::Text { text, .. } if text.contains("[WORKSPACE MODE: NEUTRAL]")
    ));
    assert_eq!(injected[1].role, Role::System);
    assert!(matches!(
        &injected[1].content[0],
        Content::Text { text, .. } if text.contains("[ENVIRONMENT]")
    ));
    assert!(matches!(
        injected.last(),
        Some(message) if message.role == Role::User
    ));
    assert!(injected.iter().all(|message| {
        message.content.iter().all(|content| {
            !matches!(content, Content::Text { text, .. } if text.contains("repo instructions"))
        })
    }));
}

#[test]
fn chat_context_does_not_inject_a_conflicting_tool_policy() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text("research the current release".to_string())],
    }];

    let injected = inject_context(
        &conversation,
        repo.join("mitsuro.db").as_path(),
        "chat-session",
        repo,
        None,
        WorkMode::Build,
        &skills,
        None,
        Some("chat"),
        None,
    );

    assert!(injected.iter().all(|message| {
        message.content.iter().all(|content| match content {
            Content::Text { text, .. } => !text.contains("do NOT have access to any tools"),
            _ => true,
        })
    }));
    assert_eq!(injected.last().unwrap().role, Role::User);
}

#[test]
fn aggregate_dynamic_context_budget_preserves_high_priority_sections() {
    let system_message = |text: String| ModelMessage {
        role: Role::System,
        content: vec![Content::text(text)],
    };
    let mut messages = vec![
        system_message(format!("[PERSISTENT MEMORY]\n{}", "memory ".repeat(8_000))),
        system_message(format!(
            "[PROJECT INSTRUCTIONS - AGENTS.md]\n{}",
            "instructions ".repeat(4_000)
        )),
        system_message("[ACTIVE PLAN - audit]\nFinish the selected task.".to_string()),
    ];

    bound_dynamic_context_messages(&mut messages);

    let retained_bytes = messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|content| match content {
            Content::Text { text, .. } => Some(text.len()),
            _ => None,
        })
        .sum::<usize>();
    assert!(retained_bytes <= MAX_DYNAMIC_CONTEXT_BYTES);
    assert!(messages.iter().any(|message| {
        matches!(&message.content[0], Content::Text { text, .. } if text.starts_with("[ACTIVE PLAN"))
    }));
    assert!(messages.iter().any(|message| {
        matches!(&message.content[0], Content::Text { text, .. } if text.starts_with("[PROJECT INSTRUCTIONS"))
    }));
}

#[test]
fn inject_context_filters_persistent_memory_by_user_id() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let db_path = repo.join("mitsuro.db");
    let memory_store = MemoryStore::new(Database::new(&db_path).unwrap());
    memory_store
        .save(
            MemoryType::User,
            "Alice secret",
            "alice-only instruction",
            None,
            Some("alice"),
        )
        .unwrap();
    memory_store
        .save(
            MemoryType::User,
            "Bob preference",
            "bob-only preference",
            None,
            Some("bob"),
        )
        .unwrap();

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text("please use bob preference".to_string())],
    }];

    let injected = inject_context(
        &conversation,
        db_path.as_path(),
        "session-id",
        repo,
        None,
        WorkMode::Build,
        &skills,
        None,
        None,
        Some("bob"),
    );

    let context = injected
        .iter()
        .filter_map(|message| match &message.content[0] {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(context.contains("Bob preference"));
    assert!(context.contains("bob-only preference"));
    assert!(!context.contains("Alice secret"));
    assert!(!context.contains("alice-only instruction"));
}

#[test]
fn inject_context_uses_latest_user_memory_relevance_and_hides_compaction_flushes() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let db_path = repo.join("mitsuro.db");
    let project_dir = repo.to_string_lossy();
    let memory_store = MemoryStore::new(Database::new(&db_path).unwrap());
    memory_store
        .save(
            MemoryType::Project,
            "Compaction archive",
            "Prior compaction cleanup notes that should not leak into unrelated trivia.",
            Some(project_dir.as_ref()),
            None,
        )
        .unwrap();
    memory_store
        .save(
            MemoryType::Project,
            "Space notes",
            "Use space telescope examples when the user asks about space facts.",
            Some(project_dir.as_ref()),
            None,
        )
        .unwrap();
    memory_store
        .save(
            MemoryType::Project,
            &format!("{}1", crate::storage::COMPACTION_FLUSH_TITLE_PREFIX),
            "Full old conversation transcript should never be injected as memory.",
            Some(project_dir.as_ref()),
            None,
        )
        .unwrap();

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![
        ModelMessage {
            role: Role::User,
            content: vec![Content::text(
                "we were discussing compaction cleanup".to_string(),
            )],
        },
        ModelMessage {
            role: Role::Assistant,
            content: vec![Content::text("Understood.".to_string())],
        },
        ModelMessage {
            role: Role::User,
            content: vec![Content::text("tell me facts about space".to_string())],
        },
    ];

    let injected = inject_context(
        &conversation,
        db_path.as_path(),
        "session-id",
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );

    let context = injected
        .iter()
        .filter_map(|message| match &message.content[0] {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(context.contains("Space notes"));
    assert!(!context.contains("Compaction archive"));
    assert!(!context.contains("Full old conversation transcript"));
}

#[test]
fn generic_project_words_do_not_trigger_persistent_memory_injection() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let db_path = repo.join("mitsuro.db");
    let project_dir = repo.to_string_lossy();
    let memory_store = MemoryStore::new(Database::new(&db_path).unwrap());
    for index in 0..12 {
        memory_store
            .save(
                MemoryType::Project,
                &format!("Project note {index}"),
                "Generic project system context and coding work notes.",
                Some(project_dir.as_ref()),
                None,
            )
            .unwrap();
    }

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text(
            "Tell me about this project and its code.".to_string(),
        )],
    }];
    let injected = inject_context(
        &conversation,
        &db_path,
        "session-id",
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );

    assert!(injected.iter().all(|message| {
        !matches!(&message.content[0], Content::Text { text, .. } if text.contains("[PERSISTENT MEMORY]"))
    }));
}

#[test]
fn inject_context_prioritizes_relevant_reports_over_recent_reports() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();

    let db_path = repo.join("mitsuro.db");
    let session_manager = SessionManager::new(Database::new(&db_path).unwrap());
    let session_id = session_manager
        .create_session("test", None, Some(repo.to_string_lossy().as_ref()))
        .unwrap();

    let report_store = ReportStore::new(Database::new(&db_path).unwrap());
    report_store
        .create_report(CreateReportInput {
            title: "Queue Scheduling Audit",
            session_id: &session_id,
            project_dir: Some(repo.to_string_lossy().as_ref()),
            report_root: Some(repo),
            content: "Investigated overdue runs and wake cadence.",
            summary: "Queue scheduling and overdue run analysis.",
            tags: &["queue".into(), "scheduling".into()],
            sources: &[],
            scope: ReportScope::owner_shared(),
        })
        .unwrap();
    for index in 0..5 {
        report_store
            .create_report(CreateReportInput {
                title: &format!("Unrelated report {index}"),
                session_id: &session_id,
                project_dir: Some(repo.to_string_lossy().as_ref()),
                report_root: Some(repo),
                content: "Miscellaneous notes.",
                summary: "General project notes.",
                tags: &["misc".into()],
                sources: &[],
                scope: ReportScope::owner_shared(),
            })
            .unwrap();
    }

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text(
            "Please stabilize queue scheduling and overdue runs.".to_string(),
        )],
    }];

    let injected = inject_context(
        &conversation,
        db_path.as_path(),
        &session_id,
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );

    assert!(injected.iter().any(|message| {
        matches!(
            &message.content[0],
            Content::Text { text, .. }
                if text.contains("[RELEVANT REPORTS]")
                    && text.contains("Queue Scheduling Audit")
        )
    }));

    let joined = injected
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|content| match content {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!joined.contains("Unrelated report"));
}

#[test]
fn inject_context_omits_reports_when_none_are_relevant() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let db_path = repo.join("mitsuro.db");
    let session_manager = SessionManager::new(Database::new(&db_path).unwrap());
    let session_id = session_manager
        .create_session("test", None, Some(repo.to_string_lossy().as_ref()))
        .unwrap();
    ReportStore::new(Database::new(&db_path).unwrap())
        .create_report(CreateReportInput {
            title: "Database migration retrospective",
            session_id: &session_id,
            project_dir: Some(repo.to_string_lossy().as_ref()),
            report_root: Some(repo),
            content: "Postgres migration notes.",
            summary: "Schema rollout findings.",
            tags: &["database".into()],
            sources: &[],
            scope: ReportScope::owner_shared(),
        })
        .unwrap();

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text(
            "Tune the mobile animation easing.".to_string(),
        )],
    }];
    let injected = inject_context(
        &conversation,
        &db_path,
        &session_id,
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );

    assert!(injected.iter().all(|message| {
        message.content.iter().all(|content| {
            !matches!(content, Content::Text { text, .. } if text.contains("[RELEVANT REPORTS]"))
        })
    }));
}

#[test]
fn inject_context_includes_recent_delegated_run_guidance() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let db_path = repo.join("mitsuro.db");
    let db = Database::new(&db_path).unwrap();
    let session_manager = SessionManager::new(Database::new(&db_path).unwrap());
    let session_id = session_manager
        .create_session("test", None, Some(repo.to_string_lossy().as_ref()))
        .unwrap();
    let store = DelegatedRunStore::new(db);
    store
        .create_run(&DelegatedRunStartInput {
            delegated_run_id: "run-1".to_string(),
            parent_session_id: session_id.clone(),
            parent_tool_call_id: Some("tool-1".to_string()),
            role: DelegatedRunRole::Explore,
            stage: DelegatedRunStage::Created,
            provider: Some("MiniMax".to_string()),
            model: Some("MiniMax-M2.5".to_string()),
            resumable: true,
            resumed_from_run_id: None,
            target_scope: vec![DelegatedRunScope {
                label: "src/storage".to_string(),
                path: "crates/mitsuro-core/src/storage".to_string(),
                kind: "directory".to_string(),
            }],
        })
        .unwrap();
    store
        .finalize_run(
            "run-1",
            DelegatedRunStage::Complete,
            &serde_json::json!({"outcome":"success"}),
            Some("Architecture review completed across 1 targets."),
            true,
        )
        .unwrap();

    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text(
            "Review the existing delegated findings".to_string(),
        )],
    }];

    let injected = inject_context(
        &conversation,
        db_path.as_path(),
        &session_id,
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        None,
        None,
    );

    let guidance = injected
        .iter()
        .flat_map(|message| &message.content)
        .find_map(|content| match content {
            Content::Text { text, .. } if text.contains("[RECENT DELEGATED RUNS]") => Some(text),
            _ => None,
        })
        .expect("recent delegated evidence should be included");
    for expected in [
        "run-1",
        "src/storage",
        "Architecture review completed across 1 targets.",
        "Reuse relevant completed evidence",
        "`agent` tool's status action reads terminal evidence",
        "do not poll running children",
        "Continue useful independent work directly",
        "Prior delegation does not require delegating again",
    ] {
        assert!(guidance.contains(expected), "missing guidance: {expected}");
    }
    assert!(!guidance.contains("prefer calling `explore` again"));
    assert!(!guidance.contains("Only fall back to manual probing"));
}

#[test]
fn inject_context_adds_balanced_contract_for_code_sessions() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text("hello".to_string())],
    }];

    let injected = inject_context(
        &conversation,
        repo.join("mitsuro.db").as_path(),
        "session-id",
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );

    assert!(injected.iter().any(|message| {
        matches!(
            &message.content[0],
            Content::Text { text, .. }
                if text.contains("[DELEGATION MODE: BALANCED]")
                    && text.contains("Work directly for simple, tightly coupled, or sequential tasks")
        )
    }));
}

#[test]
fn inject_context_honors_explicit_only_delegation_setting() {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join(".mitsuro")).unwrap();
    fs::write(
        repo.join(".mitsuro").join("settings.json"),
        r#"{ "delegation_mode": "explicit_only" }"#,
    )
    .unwrap();
    let skills = RwLock::new(SkillsManager::with_defaults(repo));
    let conversation = vec![ModelMessage {
        role: Role::User,
        content: vec![Content::text("hello".to_string())],
    }];

    let injected = inject_context(
        &conversation,
        repo.join("mitsuro.db").as_path(),
        "session-id",
        repo,
        Some(repo),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );

    assert!(injected.iter().any(|message| {
        matches!(
            &message.content[0],
            Content::Text { text, .. }
                if text.contains("[DELEGATION MODE: EXPLICIT_ONLY]")
                    && text.contains("only when the user explicitly requests")
        )
    }));
}

#[test]
fn canonical_goal_assembly_preserves_obligations_and_full_unicode_outcome_under_pressure() {
    use crate::ai::model_profile::build_system_prompt_sections;
    use crate::ai::models::ApiFormat;
    use crate::ai::providers::ProviderId;

    let mut snapshot = test_workflow_snapshot();
    snapshot.goal.objective = "🦀".repeat(4_000);
    snapshot.goal.constraints = vec!["constraint ".repeat(200); 100];
    snapshot.criteria = (0..100)
        .map(|index| {
            let mut criterion = snapshot.criteria[0].clone();
            criterion.id = format!("criterion-{index}");
            criterion.description = "required verification ".repeat(100);
            criterion.status = crate::workflow::CriterionStatus::Passed;
            criterion
        })
        .collect();
    snapshot.criteria.last_mut().unwrap().status = crate::workflow::CriterionStatus::Pending;
    let step = snapshot.steps[0].clone();
    snapshot.steps = (0..100)
        .map(|index| {
            let mut step = step.clone();
            step.id = format!("step-{index}");
            step.status = WorkflowStepStatus::Completed;
            step.description = "historic task ".repeat(100);
            step
        })
        .collect();
    snapshot.steps.push(step);

    for mode in [WorkMode::Build, WorkMode::Plan] {
        let goal = super::plan::build_workflow_context(&snapshot, mode);
        assert!(goal.len() <= 28 * 1024);
        assert!(goal.contains(&snapshot.goal.objective));
        assert!(goal.contains("ADDITIONAL ITEMS OMITTED"));
        assert!(goal.contains("workflow_read"));
        assert!(goal.contains("criterion-99"));
        let system = |text| ModelMessage {
            role: Role::System,
            content: vec![Content::text(text)],
        };
        let mut messages = vec![
            system(format!(
                "[PROJECT INSTRUCTIONS - AGENTS.md]\n{}",
                "project ".repeat(7_000)
            )),
            system(format!("[AVAILABLE SKILLS]\n{}", "skill ".repeat(7_000))),
            system(format!("[PERSISTENT MEMORY]\n{}", "memory ".repeat(7_000))),
            system(goal.clone()),
        ];
        bound_dynamic_context_messages(&mut messages);
        assert!(messages.iter().any(
            |message| matches!(&message.content[0], Content::Text { text, .. } if text == &goal)
        ));
        let sections = build_system_prompt_sections(
            ProviderId::OpenAI,
            ApiFormat::OpenAIResponses,
            "gpt-5.5",
            &messages,
            None,
            &[],
        );
        assert!(sections.session_context.contains(&snapshot.goal.objective));
        assert!(sections
            .session_context
            .contains("Goal completion requires verification criteria to pass"));
        if mode == WorkMode::Build {
            assert!(sections.session_context.contains("Continue only Step 1:"));
            assert!(
                sections
                    .session_context
                    .find("Continue only Step 1:")
                    .unwrap()
                    < sections.session_context.find("Constraints:").unwrap()
            );
        } else {
            assert!(sections
                .session_context
                .contains("Plan mode is read-only for project state"));
            assert!(sections
                .session_context
                .contains("Only the user can approve"));
        }
    }
}

#[test]
fn canonical_goal_completion_and_pause_obligations_precede_optional_history() {
    let mut snapshot = test_workflow_snapshot();
    snapshot.steps[0].status = WorkflowStepStatus::Completed;
    let context = super::plan::build_workflow_context(&snapshot, WorkMode::Build);
    assert!(context.contains("All plan steps are terminal"));
    assert!(context.contains("verify_criterion"));
    assert!(context.contains("complete_goal"));
    snapshot.goal.status = GoalStatus::Paused;
    let paused = super::plan::build_workflow_context(&snapshot, WorkMode::Build);
    assert!(paused.contains("Do not continue implementation until the user resumes"));
    assert!(!paused.contains("All plan steps are terminal"));
}

#[test]
fn assembled_code_and_child_prompts_share_bounded_nested_project_instructions() {
    use crate::ai::model_profile::build_system_prompt_sections;
    use crate::ai::models::ApiFormat;
    use crate::ai::providers::ProviderId;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("project");
    let nested = root.join("a").join("b");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(root.join(".mitsuro")).unwrap();
    fs::write(root.join("AGENTS.md"), "ROOT-INSTRUCTIONS").unwrap();
    fs::write(root.join("a").join("AGENTS.md"), "ANCESTOR-INSTRUCTIONS").unwrap();
    fs::write(nested.join("AGENTS.md"), "WORKING-DIRECTORY-INSTRUCTIONS").unwrap();
    fs::write(
        temp.path().join("AGENTS.md"),
        "OUTSIDE-PROJECT-INSTRUCTIONS",
    )
    .unwrap();
    fs::write(
        root.join(".mitsuro").join("settings.json"),
        serde_json::to_string(&serde_json::json!({
            "system_prompt_append": "设置".repeat(10_000), "delegation_mode": "explicit_only"
        }))
        .unwrap(),
    )
    .unwrap();
    let db_path = temp.path().join("context.sqlite");
    Database::new(&db_path).unwrap();
    let skills = RwLock::new(SkillsManager::with_defaults(&root));
    let messages = inject_context(
        &[],
        &db_path,
        "test-session",
        &nested,
        Some(&root),
        WorkMode::Build,
        &skills,
        None,
        Some("code"),
        None,
    );
    let parent = build_system_prompt_sections(
        ProviderId::Anthropic,
        ApiFormat::Anthropic,
        "claude-sonnet-4-5",
        &messages,
        None,
        &[],
    );
    let child = super::build_subagent_project_context(&nested, Some(&root));
    for marker in [
        "ROOT-INSTRUCTIONS",
        "ANCESTOR-INSTRUCTIONS",
        "WORKING-DIRECTORY-INSTRUCTIONS",
        "PROJECT SETTINGS TRUNCATED",
    ] {
        assert!(
            parent.project_context.contains(marker),
            "parent missing {marker}"
        );
        assert!(child.contains(marker), "child missing {marker}");
    }
    assert!(!parent.combined().contains("OUTSIDE-PROJECT-INSTRUCTIONS"));
    assert!(!child.contains("OUTSIDE-PROJECT-INSTRUCTIONS"));
    let instructions = super::build_subagent_project_instructions(&nested, Some(&root));
    assert!(parent
        .project_context
        .contains(instructions.split("\n\n[PROJECT SETTINGS]").next().unwrap()));
    assert!(instructions.len() < 41 * 1024);
    assert!(parent
        .base_prompt
        .contains("ExplicitOnly requires a user request"));
}

#[test]
fn environment_discovers_git_from_a_nested_working_directory() {
    let temp = TempDir::new().unwrap();
    git2::Repository::init(temp.path()).unwrap();
    let nested = temp.path().join("src").join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("file.rs"), "untracked").unwrap();
    let context = build_environment_context(&nested, None);
    assert!(context.contains("Git repository: yes"));
    assert!(context.contains("Git root:"));
    assert!(context.contains("untracked"));
    assert!(context.contains(&format!("Working directory: {}", nested.display())));
}
