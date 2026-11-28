//! Typed adapter between the v2 application and the canonical agent runtime.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{anyhow, Context, Result};
use mitsuro_core::{
    agent::{
        effective_context_window_for_runtime, plan_handler::parse_plan_confirm_choice,
        run_compaction_pipeline, AgentCancellation, AgentConfig, ChildAgentSnapshot,
        ChildCompletionEvent, CompactionManager, CompactionRequest, CompactionTrigger, LoopEvent,
        LoopInput, OrchestratorServices, RunProvenance, RunSpecBuilder,
    },
    ai::{
        client::{config::AnthropicAdaptiveEffort, AiClient, CallOptions, CodexReasoningEffort},
        models::{ModelAuthScope, ModelKey, ModelMetadata},
        providers::{ProviderId, ReasoningControl, ReasoningEffort},
        types::{Content, ContextManagement, ModelMessage, Role, ThinkingConfig},
    },
    auth::{
        anthropic_oauth_config, openai_oauth_config, AuthMethod, BrowserOAuthFlow, DeviceCodeFlow,
        OAuthTokenStore, PasteCodeOAuthFlow, PkceVerifier,
    },
    process::ProcessRegistry,
    storage::{
        Database, PendingInteractionSnapshot, ProjectSettings, SessionManager,
        SessionRecoveryState, SessionType, WorkMode,
    },
    tools::{
        load_from_clipboard_rgba, load_from_path, load_from_url, register_agent_tool,
        registry::PermissionMode,
    },
};
use tokio::sync::{mpsc, oneshot};

use crate::{
    paths,
    tui_support::{
        has_image_references, parse_input,
        utils::{DeviceCodeInfo, OAuthStatusUpdate},
        AppServices, InputSegment,
    },
    tui_v2::model::{
        artifact::PartId,
        conversation::{AttachmentKind, AttachmentPart},
    },
    tui_v2::{motion::preference::MotionPreference, presentation::theme::ThemeKind},
};

const MAX_FILES_PER_MESSAGE: usize = 20;
const MAX_PROJECT_FILE_INDEX: usize = 20_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecentSession {
    pub session_id: String,
    pub title: String,
    pub model: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HomeSnapshot {
    pub project: String,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub provider: String,
    pub recent_sessions: Vec<RecentSession>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupProvider {
    pub id: ProviderId,
    pub label: String,
    pub connected: bool,
    pub auth_methods: Vec<AuthMethod>,
    pub models: Vec<SetupModel>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OAuthStart {
    Waiting,
    PasteCode { authorization_url: String },
}

#[derive(Debug)]
pub enum SetupServiceUpdate {
    CatalogRefresh {
        provider: ProviderId,
        result: Result<Vec<ModelMetadata>, String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupModel {
    pub key: ModelKey,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetupSnapshot {
    pub providers: Vec<SetupProvider>,
    pub selected_model: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ControlSnapshot {
    pub reasoning: Option<String>,
    pub fast_available: bool,
    pub fast_enabled: bool,
    pub permission: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AppearanceSnapshot {
    pub theme: Option<ThemeKind>,
    pub motion: Option<MotionPreference>,
}

impl Default for ControlSnapshot {
    fn default() -> Self {
        Self {
            reasoning: None,
            fast_available: false,
            fast_enabled: false,
            permission: PermissionMode::default().as_str().to_owned(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LoadedSession {
    pub session_id: String,
    pub title: String,
    pub messages: Vec<ModelMessage>,
    pub recovery: Option<SessionRecoveryState>,
    /// Last persisted agent context size (sessions.token_count).
    pub token_count: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessRow {
    pub id: String,
    pub command: String,
    pub status: String,
    pub elapsed_seconds: u64,
    pub active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanSnapshot {
    pub title: String,
    pub objective: String,
    pub status: String,
    pub completed_steps: usize,
    pub total_steps: usize,
    pub current_step: Option<String>,
    /// Ordered plan steps for the dock checklist (bullet list, not numbered).
    pub steps: Vec<PlanStepRow>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanStepRow {
    pub description: String,
    pub done: bool,
    pub active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtensionRow {
    pub category: String,
    pub id: String,
    pub name: String,
    pub origin: String,
    pub description: String,
    pub status: String,
    pub enabled: bool,
    pub toggleable: bool,
    pub skill_source: Option<mitsuro_core::skills::SkillSource>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectEntryKind {
    Directory,
    File,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectEntry {
    pub path: String,
    pub search_path: String,
    name_offset: usize,
    search_name_offset: usize,
    pub kind: ProjectEntryKind,
}

impl ProjectEntry {
    pub(crate) fn new(path: String, kind: ProjectEntryKind) -> Self {
        let search_path = path.to_lowercase();
        let name_offset = path.rfind('/').map_or(0, |idx| idx + 1);
        let search_name_offset = search_path.rfind('/').map_or(0, |idx| idx + 1);
        Self {
            path,
            search_path,
            name_offset,
            search_name_offset,
            kind,
        }
    }

    #[cfg(test)]
    pub fn name(&self) -> &str {
        &self.path[self.name_offset..]
    }

    pub fn parent(&self) -> &str {
        if self.name_offset == 0 {
            ""
        } else {
            &self.path[..self.name_offset - 1]
        }
    }

    pub fn search_name(&self) -> &str {
        &self.search_path[self.search_name_offset..]
    }

    pub fn search_parent(&self) -> &str {
        if self.search_name_offset == 0 {
            ""
        } else {
            &self.search_path[..self.search_name_offset - 1]
        }
    }

    pub const fn is_directory(&self) -> bool {
        matches!(self.kind, ProjectEntryKind::Directory)
    }
}

/// Non-blocking startup payload populated off-thread right after frame 1 paints.
pub struct StartupWarmup {
    pub project_entries: Vec<ProjectEntry>,
    pub extensions: Vec<ExtensionRow>,
    pub skill_slash_items: Vec<crate::tui_v2::input::slash::SkillSlashItem>,
    pub skill_origins: Vec<mitsuro_core::skills::SkillOriginSummary>,
    pub dock_manifests: Vec<crate::tui_v2::plugin_dock::protocol::DockPluginManifest>,
    pub dock_gb_summary: String,
}

/// Channels and canonical identity for one running turn.
pub struct StartedRun {
    pub session_id: String,
    pub title: String,
    pub events: mpsc::UnboundedReceiver<LoopEvent>,
    pub input: mpsc::UnboundedSender<LoopInput>,
}

pub struct PreparedInput {
    pub content: Vec<Content>,
    pub display_text: String,
    pub attachments: Vec<AttachmentPart>,
    pub consumed_clipboard_ids: Vec<String>,
}

/// Runtime-only state. No legacy widget, focus, layout, or presentation state
/// crosses this boundary.
pub struct RuntimeServices {
    services: AppServices,
    process_registry: Arc<ProcessRegistry>,
    working_dir: PathBuf,
    project_entries: Vec<ProjectEntry>,
    current_model: String,
    current_model_key: Option<ModelKey>,
    active_provider: ProviderId,
    permission_mode: PermissionMode,
    work_mode: WorkMode,
    reasoning_effort: Option<ReasoningEffort>,
    fast_mode: bool,
    agent_config: AgentConfig,
    cancellation: AgentCancellation,
    current_session_id: Option<String>,
    anthropic_verifier: Option<PkceVerifier>,
    setup_updates: mpsc::UnboundedSender<SetupServiceUpdate>,
}

impl RuntimeServices {
    pub async fn initialize() -> Result<(
        Self,
        mpsc::UnboundedReceiver<OAuthStatusUpdate>,
        mpsc::UnboundedReceiver<SetupServiceUpdate>,
        mpsc::UnboundedReceiver<ChildCompletionEvent>,
        mpsc::UnboundedReceiver<ChildAgentSnapshot>,
    )> {
        let working_dir = std::env::current_dir().context("resolve current working directory")?;
        let (
            mut services,
            oauth_events,
            process_registry,
            current_model,
            current_model_key,
            active_provider,
        ) = crate::tui_support::app_builder::init_services(&working_dir).await;

        if active_provider.supports_oauth() {
            // Refresh OAuth in the background so slow/offline networks never stall startup.
            let oauth_provider = active_provider;
            tokio::spawn(async move {
                if let Err(error) = mitsuro_core::auth::refresh_oauth_token(oauth_provider).await {
                    tracing::debug!(%error, "OAuth refresh was not required for TUI v2");
                }
            });
        }

        let (child_wake_tx, child_wake_events) = mpsc::unbounded_channel();
        let (child_progress_tx, child_progress_events) = mpsc::unbounded_channel();
        let child_registry = services.tool_registry.child_agent_registry();
        child_registry.set_completion_sender(child_wake_tx);
        child_registry.set_progress_sender(child_progress_tx);

        let cancellation = AgentCancellation::new();
        let initial_metadata = selected_metadata(
            &services,
            current_model_key.as_ref(),
            &current_model,
            active_provider,
        );
        if let Some(metadata) = initial_metadata.clone() {
            if let Some(client) = create_ai_client(&services, &metadata) {
                register_agent_tool(
                    &services.tool_registry,
                    Arc::new(client),
                    cancellation.clone(),
                )
                .await;
                services.cached_ai_tools = services.tool_registry.get_ai_tools_all().await;
            }
        }

        let (setup_updates, setup_events) = mpsc::unbounded_channel();
        let runtime = Self {
            services,
            process_registry,
            working_dir,
            project_entries: Vec::new(),
            current_model,
            current_model_key,
            active_provider,
            permission_mode: PermissionMode::default(),
            work_mode: WorkMode::Build,
            reasoning_effort: initial_metadata.as_ref().and_then(default_reasoning_effort),
            fast_mode: false,
            agent_config: AgentConfig::default(),
            cancellation,
            current_session_id: None,
            anthropic_verifier: None,
            setup_updates,
        };
        // Non-blocking background sync of configured local providers so live
        // loaded models (e.g. Exo instances) appear without slowing startup.
        for provider in ProviderId::all() {
            if provider.is_local() && runtime.services.credential_store.has_endpoint(provider) {
                runtime.begin_catalog_refresh(*provider);
            }
        }
        Ok((
            runtime,
            oauth_events,
            setup_events,
            child_wake_events,
            child_progress_events,
        ))
    }

    pub fn subagent_snapshots_for_current_session(&self) -> Vec<ChildAgentSnapshot> {
        let Some(session_id) = self.current_session_id.as_deref() else {
            return Vec::new();
        };
        self.services
            .tool_registry
            .child_agent_registry()
            .snapshots_for_parent(session_id)
    }

    pub fn cancel_subagent(&self, child_session_id: &str) -> bool {
        self.services
            .tool_registry
            .child_agent_registry()
            .cancel_child(child_session_id)
    }

    pub fn load_subagent_messages(&self, child_session_id: &str) -> Vec<ModelMessage> {
        self.load_conversation(child_session_id).unwrap_or_default()
    }

    pub fn current_session_id(&self) -> Option<&str> {
        self.current_session_id.as_deref()
    }

    pub fn current_model(&self) -> Option<&str> {
        (!self.current_model.trim().is_empty()).then_some(self.current_model.as_str())
    }

    pub fn current_model_key(&self) -> Option<ModelKey> {
        self.current_model_key.clone()
    }

    pub fn current_work_mode(&self) -> WorkMode {
        self.work_mode
    }

    pub fn current_permission_mode(&self) -> PermissionMode {
        self.permission_mode
    }

    pub fn current_fast_mode(&self) -> bool {
        self.fast_mode
    }

    pub fn current_thinking_level_str(&self) -> &'static str {
        match self.reasoning_effort {
            None | Some(ReasoningEffort::None) => "off",
            Some(ReasoningEffort::Minimal) => "minimal",
            Some(ReasoningEffort::Low) => "low",
            Some(ReasoningEffort::Medium) => "medium",
            Some(ReasoningEffort::High) => "high",
            Some(ReasoningEffort::XHigh) => "xhigh",
            Some(ReasoningEffort::Max) => "max",
            Some(ReasoningEffort::Ultra) => "ultra",
        }
    }

    /// Synchronize local helper context (working dir, session id, modes) when
    /// a session is opened or bound via the server bridge.
    pub fn sync_external_session_context(
        &mut self,
        session_id: Option<&str>,
        working_dir: Option<&str>,
        work_mode: Option<WorkMode>,
        permission_mode: Option<PermissionMode>,
    ) {
        self.current_session_id = session_id.map(ToOwned::to_owned);
        if let Some(mode) = work_mode {
            self.work_mode = mode;
        }
        if let Some(permission) = permission_mode {
            self.permission_mode = permission;
        }
        if let Some(dir) = working_dir
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
        {
            if dir != self.working_dir {
                self.working_dir = dir;
                self.project_entries = index_project_entries(&self.working_dir);
            }
        }
    }

    /// Durably queue a background `spawn_agent` completion wake for an actively
    /// running parent turn. Returns `Ok(None)` when already queued/deduplicated.
    pub fn queue_child_wake_steering(
        &self,
        event: &ChildCompletionEvent,
    ) -> Result<Option<LoopInput>> {
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        let pending_id = format!("child-wake-{}", event.child_session_id);
        let launch_workspace = event
            .project_dir
            .clone()
            .unwrap_or_else(|| event.working_dir.clone());
        let content = vec![Content::text(event.to_parent_steering_text())];
        let content_json = serde_json::to_string(&content)?;
        let inserted = manager.queue_pending_steering_once(
            &event.parent_session_id,
            &pending_id,
            &content_json,
        )?;
        if !inserted {
            return Ok(None);
        }
        Ok(Some(LoopInput::ChildWake {
            pending_id,
            launch_workspace,
            content,
        }))
    }

    /// Persist a background `spawn_agent` completion wake for an idle parent
    /// session, and start a synthesis turn when that parent session is currently
    /// open in this TUI.
    pub fn deliver_idle_child_wake(
        &mut self,
        event: &ChildCompletionEvent,
    ) -> Result<Option<StartedRun>> {
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        let pending_id = format!("child-wake-{}", event.child_session_id);
        let launch_workspace = event
            .project_dir
            .clone()
            .unwrap_or_else(|| event.working_dir.clone());
        let content = vec![Content::text(event.to_parent_steering_text())];
        let content_json = serde_json::to_string(&content)?;
        if manager.has_pending_steering(&event.parent_session_id, &pending_id)? {
            let _ = manager.promote_pending_child_wake(
                &event.parent_session_id,
                &pending_id,
                &launch_workspace,
            )?;
        } else {
            manager.save_message(&event.parent_session_id, "user", &content_json)?;
        }

        if self.current_session_id.as_deref() != Some(event.parent_session_id.as_str()) {
            return Ok(None);
        }

        let title = manager
            .get_session(&event.parent_session_id)?
            .map_or_else(|| "Conversation".to_owned(), |session| session.title);
        let metadata = self
            .selected_metadata()
            .ok_or_else(|| anyhow!("No exact model is selected."))?;
        let client = create_ai_client(&self.services, &metadata).ok_or_else(|| {
            anyhow!(
                "No valid authentication is available for {}.",
                metadata.display_name
            )
        })?;
        let conversation = self.load_conversation(&event.parent_session_id)?;
        let started = self.start_resolved_run(
            event.parent_session_id.clone(),
            title,
            metadata,
            client,
            conversation,
            None,
            None,
        )?;
        Ok(Some(started))
    }

    pub fn prepare_input(
        &self,
        text: &str,
        message_id: &str,
        pending_clipboard_images: &mut HashMap<String, (usize, usize, Vec<u8>)>,
    ) -> Result<PreparedInput> {
        prepare_user_input(
            text,
            &self.working_dir,
            message_id,
            pending_clipboard_images,
        )
    }

    pub fn start_run(&mut self, text: &str, content: Vec<Content>) -> Result<StartedRun> {
        let metadata = self
            .selected_metadata()
            .ok_or_else(|| anyhow!("No exact model is selected. Open setup to choose one."))?;
        let client = create_ai_client(&self.services, &metadata).ok_or_else(|| {
            anyhow!(
                "No valid authentication is available for {}.",
                metadata.display_name
            )
        })?;

        self.cancellation.reset();
        let (session_id, title) = self.ensure_session(text, &metadata)?;
        let user_message = ModelMessage {
            role: Role::User,
            content,
        };
        let mut conversation = self.load_conversation(&session_id)?;
        conversation.push(user_message.clone());

        self.start_resolved_run(
            session_id,
            title,
            metadata,
            client,
            conversation,
            Some(&user_message),
            None,
        )
    }

    pub fn continue_interaction(
        &mut self,
        tool_call_id: &str,
        response: &str,
    ) -> Result<StartedRun> {
        let session_id = self
            .current_session_id
            .clone()
            .ok_or_else(|| anyhow!("No conversation is active."))?;
        let metadata = self
            .selected_metadata()
            .ok_or_else(|| anyhow!("No exact model is selected."))?;
        let client = create_ai_client(&self.services, &metadata).ok_or_else(|| {
            anyhow!(
                "No valid authentication is available for {}.",
                metadata.display_name
            )
        })?;
        let manager = SessionManager::new(Database::new(&paths::config_dir().join("mitsuro.db"))?);
        let (recovery, pending) = manager
            .claim_awaiting_interaction(&session_id, tool_call_id, response)?
            .ok_or_else(|| anyhow!("This decision is no longer awaiting a response."))?;
        self.permission_mode = recovery.permission_mode.unwrap_or(self.permission_mode);
        let execution_tool_allowlist = recovery
            .execution_tool_allowlist
            .map(|names| names.into_iter().collect::<HashSet<_>>());

        let prepare = (|| -> Result<(String, Vec<ModelMessage>)> {
            let session = manager
                .get_session(&session_id)?
                .ok_or_else(|| anyhow!("The active session no longer exists."))?;
            match pending {
                PendingInteractionSnapshot::PlanConfirm { .. } => {
                    let choice = parse_plan_confirm_choice(response);
                    let text = if choice.as_deref() == Some("execute") {
                        self.work_mode = WorkMode::Build;
                        manager.update_session_work_mode(&session_id, self.work_mode)?;
                        "The plan has been approved. Begin executing the plan, starting with Task 1.1."
                    } else {
                        if let Some(plan_manager) = &self.services.plan_manager {
                            plan_manager.abandon_plan(&session_id)?;
                        }
                        "The plan has been abandoned. What would you like to do instead?"
                    };
                    self.save_user_text_once(&session_id, text)?;
                }
                PendingInteractionSnapshot::AskUserQuestion { .. } => {
                    let mut messages = self.load_conversation(&session_id)?;
                    let mut merged = false;
                    if let Some(last) = messages.last_mut() {
                        if let Some(output) =
                            last.content.iter_mut().find_map(|content| match content {
                                Content::ToolResult {
                                    tool_use_id,
                                    output,
                                    ..
                                } if tool_use_id == tool_call_id => Some(output),
                                _ => None,
                            })
                        {
                            *output = serde_json::Value::String(response.to_owned());
                            manager.update_last_message(
                                &session_id,
                                "user",
                                &serde_json::to_string(&last.content)?,
                            )?;
                            merged = true;
                        }
                    }
                    if !merged {
                        let message = ModelMessage {
                            role: Role::User,
                            content: vec![Content::ToolResult {
                                tool_use_id: tool_call_id.to_owned(),
                                output: serde_json::Value::String(response.to_owned()),
                                is_error: None,
                            }],
                        };
                        self.save_message(&session_id, &message)?;
                    }
                }
                PendingInteractionSnapshot::ToolApproval { .. } => {
                    anyhow::bail!("Tool approvals must resolve on the active run channel.");
                }
            }
            Ok((session.title, self.load_conversation(&session_id)?))
        })();

        let started = prepare.and_then(|(title, conversation)| {
            self.start_resolved_run(
                session_id.clone(),
                title,
                metadata,
                client,
                conversation,
                None,
                execution_tool_allowlist,
            )
        });
        if started.is_err() {
            let _ = manager.yield_awaiting_interaction_claim(&session_id, tool_call_id, response);
        }
        started
    }

    #[allow(clippy::too_many_arguments)]
    fn start_resolved_run(
        &mut self,
        session_id: String,
        title: String,
        metadata: ModelMetadata,
        client: AiClient,
        conversation: Vec<ModelMessage>,
        message_to_persist: Option<&ModelMessage>,
        execution_tool_allowlist: Option<HashSet<String>>,
    ) -> Result<StartedRun> {
        self.cancellation.reset();
        let project_settings = ProjectSettings::load(&self.working_dir);
        let has_active_plan =
            mitsuro_core::workflow::WorkflowManager::new(paths::config_dir().join("mitsuro.db"))
                .ok()
                .and_then(|manager| manager.get_snapshot(&session_id).ok().flatten())
                .is_some_and(|snapshot| {
                    snapshot.goal.status == mitsuro_core::workflow::GoalStatus::Active
                        && snapshot.plan_revision.is_some()
                })
                || self
                    .services
                    .plan_manager
                    .as_ref()
                    .and_then(|manager| manager.get_active_plan(&session_id).ok())
                    .flatten()
                    .is_some();
        let tools = mitsuro_core::tools::registry::ToolRequestPolicy::code(
            self.permission_mode,
            self.work_mode == WorkMode::Plan,
            has_active_plan,
            true,
            project_settings.disabled_tools.as_deref().unwrap_or(&[]),
        )
        .filter(self.services.cached_ai_tools.clone());
        let reasoning_effort = (metadata.reasoning_control != Some(ReasoningControl::OutputOnly))
            .then_some(self.reasoning_effort)
            .flatten();
        let reasoning_enabled =
            reasoning_effort.is_some_and(|effort| effort != ReasoningEffort::None);
        let thinking = reasoning_enabled.then(ThinkingConfig::default);
        let codex_reasoning_effort = (metadata.reasoning_control
            == Some(ReasoningControl::OpenAiEffort))
        .then(|| reasoning_effort.and_then(codex_effort))
        .flatten();
        let anthropic_adaptive_effort = (metadata.reasoning_control
            == Some(ReasoningControl::AnthropicAdaptive))
        .then(|| reasoning_effort.and_then(anthropic_effort))
        .flatten();
        let context_management = match (reasoning_enabled, !tools.is_empty()) {
            (true, _) => Some(ContextManagement::default_for_thinking_and_tools()),
            (false, true) => Some(ContextManagement::default_tools_only()),
            (false, false) => None,
        };
        let options = CallOptions {
            tools: (!tools.is_empty()).then_some(tools),
            thinking,
            enable_caching: true,
            context_management,
            session_id: Some(session_id.clone()),
            reasoning_effort,
            codex_reasoning_effort,
            codex_parallel_tool_calls: true,
            anthropic_adaptive_effort,
            reasoning_format: metadata.reasoning_format,
            reasoning_control: metadata.reasoning_control,
            fast_mode: self.fast_mode && metadata.fast_mode.is_some(),
            fast_mode_format: metadata.fast_mode,
            ..Default::default()
        };
        let mode_aware_code_tools = options.tools.is_some();
        let db_path = paths::config_dir().join("mitsuro.db");
        let ai_client = Arc::new(client);
        let run_spec = RunSpecBuilder::new(
            RunProvenance::Tui,
            session_id.clone(),
            self.working_dir.clone(),
            SessionType::Code,
        )
        .project_dir(Some(self.working_dir.clone()))
        .permission_mode(self.permission_mode)
        .execution_tool_allowlist(execution_tool_allowlist)
        .run_budget(self.agent_config.primary_run_budget_override())
        .stream_idle_timeout(self.agent_config.stream_idle_timeout())
        .initial_work_mode(self.work_mode)
        .mode_aware_code_tools(mode_aware_code_tools)
        .generate_title(message_to_persist.is_some() && conversation.len() <= 1)
        .call_options(options)
        .build(ai_client.as_ref())?;
        let runtime = OrchestratorServices {
            ai_client,
            tool_registry: self.services.tool_registry.clone(),
            process_registry: self.process_registry.clone(),
            db_path,
            skills_manager: self.services.skills_manager.clone(),
        };
        // Persist only after every fallible run contract has resolved. A
        // rejected contract must never leave a duplicate user message behind.
        if let Some(message) = message_to_persist {
            self.save_message(&session_id, message)?;
        }
        let (events, input) = run_spec.start(runtime, conversation);

        Ok(StartedRun {
            session_id,
            title,
            events,
            input,
        })
    }

    pub fn is_ready(&self) -> bool {
        self.selected_metadata()
            .is_some_and(|metadata| create_ai_client(&self.services, &metadata).is_some())
    }

    /// Detach from the active session without deleting it. The next submitted
    /// prompt creates a fresh canonical code conversation.
    pub fn begin_new_conversation(&mut self) {
        self.current_session_id = None;
    }

    pub fn begin_compaction(
        &self,
        preservation_hints: Option<String>,
    ) -> Result<oneshot::Receiver<Result<(), String>>> {
        let session_id = self
            .current_session_id
            .clone()
            .ok_or_else(|| anyhow!("No active conversation to compact."))?;
        let conversation = self.load_conversation(&session_id)?;
        if conversation.is_empty() {
            anyhow::bail!("No conversation to compact.");
        }
        let metadata = self
            .selected_metadata()
            .ok_or_else(|| anyhow!("No exact model is selected."))?;
        let client = create_ai_client(&self.services, &metadata)
            .ok_or_else(|| anyhow!("No valid authentication is available for compaction."))?;
        let working_dir = self.working_dir.clone();
        let project_dir = working_dir.to_string_lossy().into_owned();
        let db_path = paths::config_dir().join("mitsuro.db");
        let effective_context = effective_context_window_for_runtime(
            client.config().uses_chatgpt_codex_format(),
            metadata.context_window,
        );
        let manager = CompactionManager::for_model(
            metadata.provider,
            metadata.api_format,
            &metadata.id,
            effective_context,
        );
        let model = metadata.id;
        let (sender, receiver) = oneshot::channel();
        tokio::spawn(async move {
            let result = run_compaction_pipeline(CompactionRequest {
                db_path: &db_path,
                session_id: &session_id,
                conversation: &conversation,
                working_dir: &working_dir,
                ai_client: Some(&client),
                model: Some(&model),
                trigger: CompactionTrigger::Manual {
                    preservation_hints,
                    direction: None,
                },
                compaction_manager: manager,
                request_budget: None,
                last_usage_prompt_tokens: None,
                messages_after_usage: 0,
                summary_override: None,
                project_dir: Some(&project_dir),
                user_id: None,
            })
            .await
            .map(|_| ())
            .map_err(|error| error.to_string());
            let _ = sender.send(result);
        });
        Ok(receiver)
    }

    pub fn reload_current_session(&mut self) -> Result<LoadedSession> {
        let session_id = self
            .current_session_id
            .clone()
            .ok_or_else(|| anyhow!("No active conversation."))?;
        self.open_session(&session_id)
    }

    pub fn load_current_session_tree(&self) -> Result<mitsuro_core::storage::SessionTree> {
        let session_id = self
            .current_session_id
            .as_deref()
            .ok_or_else(|| anyhow!("No active conversation."))?;
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        manager.load_session_tree(session_id)
    }

    pub fn switch_current_session_branch(
        &mut self,
        target_message_id: i64,
        summarize_abandoned: bool,
    ) -> Result<(mitsuro_core::storage::BranchSwitchResult, LoadedSession)> {
        let session_id = self
            .current_session_id
            .clone()
            .ok_or_else(|| anyhow!("No active conversation."))?;
        let switched = {
            let manager = self
                .services
                .session_manager
                .as_ref()
                .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
            let summary = if summarize_abandoned {
                manager.summarize_abandoned_branch(&session_id, target_message_id)?
            } else {
                None
            };
            manager.switch_session_branch(&session_id, target_message_id, summary.as_deref())?
        };
        mitsuro_core::ai::client::cancel_session_cache_keepalive(&session_id);
        let loaded = self.open_session(&session_id)?;
        Ok((switched, loaded))
    }

    pub fn home_snapshot(&self) -> HomeSnapshot {
        let working_dir = self.working_dir.to_string_lossy();
        let recent_sessions = self
            .services
            .session_manager
            .as_ref()
            .and_then(|manager| manager.list_sessions(Some(working_dir.as_ref())).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|session| session.session_type == SessionType::Code)
            .take(5)
            .map(|session| RecentSession {
                session_id: session.id,
                title: session.title,
                model: session.model,
            })
            .collect();
        let branch = read_git_branch_fast(&self.working_dir);
        HomeSnapshot {
            project: self
                .working_dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("workspace")
                .to_owned(),
            branch,
            model: self
                .selected_metadata()
                .map(|metadata| metadata.display_name),
            provider: self.active_provider.to_string(),
            recent_sessions,
        }
    }

    pub fn session_snapshot(&self) -> Vec<RecentSession> {
        let working_dir = self.working_dir.to_string_lossy();
        self.services
            .session_manager
            .as_ref()
            .and_then(|manager| manager.list_sessions(Some(working_dir.as_ref())).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|session| session.session_type == SessionType::Code)
            .take(200)
            .map(|session| RecentSession {
                session_id: session.id,
                title: session.title,
                model: session.model,
            })
            .collect()
    }

    pub fn process_snapshot(&self) -> Vec<ProcessRow> {
        let mut processes = self.process_registry.try_list().unwrap_or_default();
        processes.sort_by_key(|process| std::cmp::Reverse(process.started_at));
        processes
            .into_iter()
            .map(|process| {
                let status = process.display_status().to_owned();
                let elapsed_seconds = process.duration().as_secs();
                let active = process.is_active();
                ProcessRow {
                    id: process.id,
                    command: process.command,
                    status,
                    elapsed_seconds,
                    active,
                }
            })
            .collect()
    }

    pub fn stop_process(&self, process_id: &str) -> Result<()> {
        futures::executor::block_on(self.process_registry.kill(process_id))
    }

    pub fn project_entry_snapshot(&self) -> Vec<ProjectEntry> {
        self.project_entries.clone()
    }

    pub fn set_project_entries(&mut self, entries: Vec<ProjectEntry>) {
        self.project_entries = entries;
    }

    /// Run filesystem-heavy startup work (file index, skills refresh, plugin dock
    /// discovery) on background threads so frame 1 paints with minimal latency.
    pub fn begin_startup_warmup(&self) -> oneshot::Receiver<StartupWarmup> {
        let working_dir = self.working_dir.clone();
        let mcp_manager = self.services.mcp_manager.clone();
        let skills_manager = self.services.skills_manager.clone();
        let user_hook_manager = self.services.user_hook_manager.clone();
        let (tx, rx) = oneshot::channel();
        tokio::spawn(async move {
            let cwd_for_fs = working_dir.clone();
            let fs_task = tokio::task::spawn_blocking(move || {
                let entries = index_project_entries(&cwd_for_fs);
                let manifests = crate::tui_v2::plugin_dock::protocol::discover_external_plugins(
                    Some(&cwd_for_fs),
                );
                let gb_summary = crate::tui_v2::plugin_dock::emulator::launcher_summary();
                (entries, manifests, gb_summary)
            });

            // Single-pass skills refresh + MCP + hooks snapshot.
            let (extensions, skill_slash_items, skill_origins) = {
                let mut rows = Vec::new();
                for server in mcp_manager.list_servers().await {
                    let connected =
                        matches!(server.status, mitsuro_core::mcp::McpServerStatus::Connected);
                    rows.push(ExtensionRow {
                        category: "MCP".to_owned(),
                        id: server.name.clone(),
                        name: server.name,
                        origin: "mcp".to_owned(),
                        description: String::new(),
                        status: server.status.to_string(),
                        enabled: connected,
                        toggleable: server.enabled,
                        skill_source: None,
                    });
                }
                let (skills, origins) = {
                    let mut guard = skills_manager.write().await;
                    guard.refresh();
                    let list = guard.list_skills();
                    let origins = guard.list_origins();
                    (list, origins)
                };
                let slash_items: Vec<_> = skills
                    .iter()
                    .filter(|skill| skill.permission != mitsuro_core::skills::SkillPermission::Deny)
                    .map(|skill| crate::tui_v2::input::slash::SkillSlashItem {
                        name: skill.name.clone(),
                        description: skill.description.clone(),
                        origin: skill.origin.clone(),
                    })
                    .collect();
                rows.extend(skills.into_iter().map(|skill| ExtensionRow {
                    category: "Skill".to_owned(),
                    id: skill.name.clone(),
                    name: skill.name,
                    origin: skill.origin,
                    description: skill.description,
                    status: if skill.enabled {
                        skill.permission.to_string()
                    } else {
                        "disabled".to_owned()
                    },
                    enabled: skill.enabled,
                    toggleable: true,
                    skill_source: Some(skill.source),
                }));
                let hooks = user_hook_manager.read().await;
                rows.extend(hooks.hooks().iter().map(|hook| {
                    ExtensionRow {
                        category: "Hook".to_owned(),
                        id: hook.id.clone(),
                        name: format!("{} · {}", hook.hook_type, hook.tool_pattern),
                        origin: if hook.is_package_hook() {
                            "package".to_owned()
                        } else {
                            "user".to_owned()
                        },
                        description: String::new(),
                        status: if hook.is_package_hook() {
                            if hook.enabled {
                                "enabled by package"
                            } else {
                                "disabled by package"
                            }
                        } else if hook.enabled {
                            "enabled"
                        } else {
                            "disabled"
                        }
                        .to_owned(),
                        enabled: hook.enabled,
                        toggleable: !hook.is_package_hook(),
                        skill_source: None,
                    }
                }));
                rows.sort_by(|left, right| {
                    left.category
                        .cmp(&right.category)
                        .then_with(|| left.name.cmp(&right.name))
                });
                (rows, slash_items, origins)
            };

            let (project_entries, dock_manifests, dock_gb_summary) = fs_task
                .await
                .unwrap_or_else(|_| (Vec::new(), Vec::new(), "gb/gbc".to_owned()));
            let _ = tx.send(StartupWarmup {
                project_entries,
                extensions,
                skill_slash_items,
                skill_origins,
                dock_manifests,
                dock_gb_summary,
            });
        });
        rx
    }

    pub fn plan_snapshot(&self) -> Option<PlanSnapshot> {
        let session_id = self.current_session_id.as_deref()?;
        let db_path = paths::config_dir().join("mitsuro.db");

        // Prefer durable workflow Goal + steps (canonical plan surface).
        if let Ok(manager) = mitsuro_core::workflow::WorkflowManager::new(db_path) {
            if let Ok(Some(snapshot)) = manager.get_snapshot(session_id) {
                let completed_steps = snapshot
                    .steps
                    .iter()
                    .filter(|step| {
                        step.status == mitsuro_core::workflow::WorkflowStepStatus::Completed
                    })
                    .count();
                let current_step = snapshot
                    .steps
                    .iter()
                    .find(|step| {
                        step.status == mitsuro_core::workflow::WorkflowStepStatus::InProgress
                    })
                    .map(|step| step.description.clone());
                let steps = snapshot
                    .steps
                    .iter()
                    .map(|step| {
                        use mitsuro_core::workflow::WorkflowStepStatus;
                        PlanStepRow {
                            description: step.description.clone(),
                            done: matches!(step.status, WorkflowStepStatus::Completed),
                            active: matches!(step.status, WorkflowStepStatus::InProgress),
                        }
                    })
                    .collect();
                // Show even when steps are empty (goal created, plan proposed later).
                return Some(PlanSnapshot {
                    title: snapshot.goal.title,
                    objective: snapshot.goal.objective,
                    status: snapshot.goal.status.to_string(),
                    completed_steps,
                    total_steps: snapshot.steps.len(),
                    current_step,
                    steps,
                });
            }
        }

        // Fallback: legacy PlanManager session plan (task tools / older sessions).
        let plan = self
            .services
            .plan_manager
            .as_ref()
            .and_then(|manager| manager.get_active_plan(session_id).ok())
            .flatten()?;
        let tasks: Vec<_> = plan
            .phases
            .iter()
            .flat_map(|phase| phase.tasks.iter())
            .collect();
        let completed_steps = tasks.iter().filter(|task| task.completed).count();
        let current_step = tasks
            .iter()
            .find(|task| !task.completed)
            .map(|task| task.description.clone());
        let steps: Vec<PlanStepRow> = tasks
            .iter()
            .enumerate()
            .map(|(index, task)| PlanStepRow {
                description: task.description.clone(),
                done: task.completed,
                active: !task.completed
                    && tasks.iter().position(|candidate| !candidate.completed) == Some(index),
            })
            .collect();
        Some(PlanSnapshot {
            title: plan.title.clone(),
            objective: plan
                .phases
                .first()
                .map(|phase| phase.name.clone())
                .unwrap_or_default(),
            status: "active".to_owned(),
            completed_steps,
            total_steps: tasks.len(),
            current_step,
            steps,
        })
    }

    pub async fn extension_snapshot(&self) -> Vec<ExtensionRow> {
        let mut rows = Vec::new();
        for server in self.services.mcp_manager.list_servers().await {
            let connected = matches!(server.status, mitsuro_core::mcp::McpServerStatus::Connected);
            rows.push(ExtensionRow {
                category: "MCP".to_owned(),
                id: server.name.clone(),
                name: server.name,
                origin: "mcp".to_owned(),
                description: String::new(),
                status: server.status.to_string(),
                enabled: connected,
                toggleable: server.enabled,
                skill_source: None,
            });
        }
        let skills = self.services.skills_manager.write().await.list_skills();
        rows.extend(skills.into_iter().map(|skill| ExtensionRow {
            category: "Skill".to_owned(),
            id: skill.name.clone(),
            name: skill.name,
            origin: skill.origin,
            description: skill.description,
            status: if skill.enabled {
                skill.permission.to_string()
            } else {
                "disabled".to_owned()
            },
            enabled: skill.enabled,
            toggleable: true,
            skill_source: Some(skill.source),
        }));
        let hooks = self.services.user_hook_manager.read().await;
        rows.extend(hooks.hooks().iter().map(|hook| {
            ExtensionRow {
                category: "Hook".to_owned(),
                id: hook.id.clone(),
                name: format!("{} · {}", hook.hook_type, hook.tool_pattern),
                origin: if hook.is_package_hook() {
                    "package".to_owned()
                } else {
                    "user".to_owned()
                },
                description: String::new(),
                status: if hook.is_package_hook() {
                    if hook.enabled {
                        "enabled by package"
                    } else {
                        "disabled by package"
                    }
                } else if hook.enabled {
                    "enabled"
                } else {
                    "disabled"
                }
                .to_owned(),
                enabled: hook.enabled,
                toggleable: !hook.is_package_hook(),
                skill_source: None,
            }
        }));
        rows.sort_by(|left, right| {
            left.category
                .cmp(&right.category)
                .then_with(|| left.name.cmp(&right.name))
        });
        rows
    }

    pub fn skill_slash_items(&self) -> Vec<crate::tui_v2::input::slash::SkillSlashItem> {
        let skills =
            futures::executor::block_on(self.services.skills_manager.write()).list_skills();
        skills
            .into_iter()
            .filter(|skill| skill.permission != mitsuro_core::skills::SkillPermission::Deny)
            .map(|skill| crate::tui_v2::input::slash::SkillSlashItem {
                name: skill.name,
                description: skill.description,
                origin: skill.origin,
            })
            .collect()
    }

    pub fn skill_origins_snapshot(&self) -> Vec<mitsuro_core::skills::SkillOriginSummary> {
        futures::executor::block_on(self.services.skills_manager.write()).list_origins()
    }

    pub fn toggle_skill_origin(&mut self, origin: &str, enabled: bool) -> Result<()> {
        futures::executor::block_on(self.services.skills_manager.write()).set_origin_enabled(
            origin,
            enabled,
            mitsuro_core::skills::SkillWriteScope::Global,
        )
    }

    /// Resolve an explicit user `/<skill-name> [args]` invocation into
    /// `(prompt_payload, clean_display_override)` without advertising unrelated skills.
    pub fn resolve_skill_invocation(
        &self,
        skill_name: &str,
        arguments: &str,
    ) -> Result<(String, String)> {
        let (info, body) = futures::executor::block_on(self.services.skills_manager.write())
            .load_skill_for_user(skill_name)?;
        let base_dir = info
            .path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| info.path.display().to_string());
        let trimmed_args = arguments.trim();
        let display = if trimmed_args.is_empty() {
            format!("/{}", info.name)
        } else {
            format!("/{} {}", info.name, trimmed_args)
        };
        let mut prompt = format!(
            "<skill name=\"{}\" origin=\"{}\" base_dir=\"{}\">\n{}\n</skill>",
            info.name,
            info.origin,
            base_dir,
            body.trim()
        );
        if !trimmed_args.is_empty() {
            prompt.push_str("\n\nUser request:\n");
            prompt.push_str(trimmed_args);
        } else {
            prompt.push_str("\n\nApply the skill instructions above to the current conversation.");
        }
        Ok((prompt, display))
    }

    pub fn begin_registry_browse(
        &self,
        experimental: bool,
    ) -> oneshot::Receiver<Result<Vec<mitsuro_core::skills::RemoteSkillEntry>, String>> {
        let skills_manager = self.services.skills_manager.clone();
        let (sender, receiver) = oneshot::channel();
        tokio::spawn(async move {
            let installed: HashSet<String> = skills_manager
                .write()
                .await
                .list_skills()
                .into_iter()
                .map(|s| s.name)
                .collect();
            let client = reqwest::Client::new();
            let result =
                mitsuro_core::skills::list_openai_registry(&client, experimental, &installed)
                    .await
                    .map_err(|error| error.to_string());
            let _ = sender.send(result);
        });
        receiver
    }

    pub fn begin_registry_install(
        &self,
        spec: String,
    ) -> oneshot::Receiver<Result<mitsuro_core::skills::InstalledSkillReport, String>> {
        let skills_manager = self.services.skills_manager.clone();
        let (sender, receiver) = oneshot::channel();
        tokio::spawn(async move {
            let parsed = match mitsuro_core::skills::parse_install_spec(&spec) {
                Ok(parsed) => parsed,
                Err(error) => {
                    let _ = sender.send(Err(error.to_string()));
                    return;
                }
            };
            let client = reqwest::Client::new();
            let mut guard = skills_manager.write().await;
            let result = mitsuro_core::skills::install_skill_from_spec(
                &client,
                &mut guard,
                &parsed,
                mitsuro_core::skills::SkillWriteScope::Global,
                true,
            )
            .await
            .map_err(|error| error.to_string());
            let _ = sender.send(result);
        });
        receiver
    }

    pub fn toggle_extension(&mut self, extension: &ExtensionRow) -> Result<()> {
        if !extension.toggleable {
            anyhow::bail!("{} is informational in this view.", extension.name);
        }
        match extension.category.as_str() {
            "Skill" => {
                let scope = match extension.skill_source {
                    Some(mitsuro_core::skills::SkillSource::Project) => {
                        mitsuro_core::skills::SkillWriteScope::Project
                    }
                    _ => mitsuro_core::skills::SkillWriteScope::Global,
                };
                futures::executor::block_on(self.services.skills_manager.write())
                    .set_skill_enabled_in_scope(&extension.id, !extension.enabled, scope)?;
            }
            "Hook" => {
                let database = Database::new(&paths::config_dir().join("mitsuro.db"))?;
                futures::executor::block_on(self.services.user_hook_manager.write())
                    .toggle(&database, &extension.id)?;
            }
            _ => anyhow::bail!("{} cannot be toggled here.", extension.name),
        }
        Ok(())
    }

    pub fn begin_mcp_toggle(
        &self,
        extension: &ExtensionRow,
    ) -> Result<oneshot::Receiver<Result<(), String>>> {
        if extension.category != "MCP" || !extension.toggleable {
            anyhow::bail!("{} cannot be toggled here.", extension.name);
        }
        let manager = self.services.mcp_manager.clone();
        let registry = self.services.tool_registry.clone();
        let id = extension.id.clone();
        let disconnect = extension.enabled;
        let (sender, receiver) = oneshot::channel();
        tokio::spawn(async move {
            let result = if disconnect {
                manager.disconnect(&id).await;
                Ok(())
            } else {
                match manager.connect_explicit(&id).await {
                    Ok(()) => {
                        mitsuro_core::mcp::tool::register_mcp_tools(manager, &registry).await;
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                }
            };
            let _ = sender.send(result);
        });
        Ok(receiver)
    }

    pub async fn refresh_extension_runtime(&mut self) -> Vec<ExtensionRow> {
        self.services.cached_ai_tools = self.services.tool_registry.get_ai_tools_all().await;
        self.extension_snapshot().await
    }

    pub fn open_session(&mut self, session_id: &str) -> Result<LoadedSession> {
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        let session = manager
            .get_session(session_id)?
            .ok_or_else(|| anyhow!("The selected session no longer exists."))?;
        if session.session_type != SessionType::Code {
            anyhow::bail!("Only code conversations can be opened in this TUI.");
        }
        if let Some(key) = session.model_key.as_ref() {
            if let Some(metadata) = self.services.model_registry.try_get_model_by_key(key) {
                if let Some(client) = create_ai_client(&self.services, &metadata) {
                    let registry = self.services.tool_registry.clone();
                    let cancellation = self.cancellation.clone();
                    futures::executor::block_on(register_agent_tool(
                        &registry,
                        Arc::new(client),
                        cancellation,
                    ));
                    self.services.cached_ai_tools =
                        futures::executor::block_on(registry.get_ai_tools_all());
                }
                self.reasoning_effort = default_reasoning_effort(&metadata);
                self.active_provider = metadata.provider;
                self.current_model = metadata.id;
                self.current_model_key = Some(key.clone());
                self.fast_mode = false;
            }
        }
        let messages = self.load_conversation(session_id)?;
        let recovery = manager.load_recovery_state(session_id)?;
        self.current_session_id = Some(session.id.clone());
        self.work_mode = session.work_mode;
        self.permission_mode = session.permission_mode;
        // Session working_dir is runtime source-of-truth for git/project chrome.
        if let Some(dir) = session
            .working_dir
            .as_deref()
            .filter(|dir| !dir.is_empty())
            .map(std::path::PathBuf::from)
        {
            if dir != self.working_dir {
                self.working_dir = dir;
                self.project_entries = index_project_entries(&self.working_dir);
            }
        }
        Ok(LoadedSession {
            session_id: session.id,
            title: session.title,
            messages,
            recovery,
            token_count: session.token_count,
        })
    }

    /// Persist a user-edited session title for the active conversation.
    pub fn update_session_title(&self, session_id: &str, title: &str) -> Result<()> {
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        manager.update_session_title(session_id, title)?;
        Ok(())
    }

    /// Selected model context window size (0 when unknown).
    pub fn context_window(&self) -> usize {
        self.selected_metadata()
            .map(|metadata| {
                let is_codex = metadata.provider == ProviderId::OpenAI
                    && metadata.auth_scope == Some(ModelAuthScope::OAuth);
                effective_context_window_for_runtime(is_codex, metadata.context_window)
            })
            .unwrap_or(0)
    }

    /// Working directory used for git / project chrome.
    pub fn working_dir(&self) -> &std::path::Path {
        &self.working_dir
    }

    pub async fn setup_snapshot(&self) -> SetupSnapshot {
        let authenticated = self
            .services
            .credential_store
            .providers_with_auth()
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        let (_, models_by_provider) = self
            .services
            .model_registry
            .get_organized_models(ProviderId::all())
            .await;
        SetupSnapshot {
            providers: ProviderId::all()
                .iter()
                .copied()
                .map(|provider| SetupProvider {
                    id: provider,
                    label: provider.to_string(),
                    connected: authenticated.contains(&provider),
                    auth_methods: provider.auth_methods(),
                    models: models_by_provider
                        .get(&provider)
                        .into_iter()
                        .flatten()
                        .map(|metadata| SetupModel {
                            key: metadata.key(),
                            label: metadata.display_name.clone(),
                        })
                        .collect(),
                })
                .collect(),
            selected_model: self
                .selected_metadata()
                .map(|metadata| metadata.display_name),
        }
    }

    pub fn connect_provider(&mut self, provider: ProviderId, credential: String) -> Result<()> {
        if provider.is_local() {
            return self.connect_local_provider(provider, credential);
        }
        let credential = credential.trim();
        if credential.is_empty() {
            anyhow::bail!("Credential cannot be empty.");
        }
        self.services
            .credential_store
            .set(provider, credential.to_owned());
        self.services.credential_store.save()?;
        self.active_provider = provider;
        self.current_model.clear();
        self.current_model_key = None;
        Ok(())
    }

    pub fn connect_local_provider(
        &mut self,
        provider: ProviderId,
        raw_input: String,
    ) -> Result<()> {
        let parsed = parse_local_endpoint_input(&raw_input, provider.default_base_url())?;
        self.services
            .credential_store
            .set_endpoint(provider, parsed.base_url);
        if let Some(key_update) = parsed.api_key {
            match key_update {
                Some(key) => self.services.credential_store.set(provider, key),
                None => {
                    self.services.credential_store.set(provider, String::new());
                }
            }
        }
        self.services
            .credential_store
            .set_context_window(provider, parsed.context_window);
        self.services.credential_store.save()?;
        self.active_provider = provider;
        self.current_model.clear();
        self.current_model_key = None;
        Ok(())
    }

    pub fn disconnect_provider(&mut self, provider: ProviderId) -> Result<()> {
        self.services.credential_store.remove(&provider);
        self.services.credential_store.save()?;
        if provider.supports_oauth() {
            let _ = OAuthTokenStore::remove_persisted(&provider);
        }
        if provider.is_local() {
            futures::executor::block_on(self.services.model_registry.clear_provider(provider));
        }
        if let Some(preferences) = &self.services.preferences {
            let _ = preferences.clear_model_cache(provider);
        }
        if self.active_provider == provider
            || self
                .current_model_key
                .as_ref()
                .is_some_and(|key| key.provider == provider)
        {
            self.current_model.clear();
            self.current_model_key = None;
            self.reasoning_effort = None;
            self.fast_mode = false;
        }
        Ok(())
    }

    pub fn default_or_saved_local_input(&self, provider: ProviderId) -> Option<String> {
        let url = self
            .services
            .credential_store
            .resolve_endpoint(&provider)
            .or_else(|| provider.default_base_url().map(ToOwned::to_owned))?;
        match self.services.credential_store.get_context_window(&provider) {
            Some(limit) => Some(format!("{url} ctx={limit}")),
            None => Some(url),
        }
    }

    pub fn start_oauth_flow(
        &mut self,
        provider: ProviderId,
        method: AuthMethod,
    ) -> Result<OAuthStart> {
        let status_tx = self.services.oauth_status_tx.clone();
        match method {
            AuthMethod::ApiKey => anyhow::bail!("API keys use the credential input flow."),
            AuthMethod::LocalEndpoint => {
                anyhow::bail!("Local endpoints use the endpoint URL input flow.")
            }
            AuthMethod::OAuthBrowser if provider == ProviderId::Anthropic => {
                let flow = PasteCodeOAuthFlow::new(anthropic_oauth_config());
                let (authorization_url, verifier, _state) = flow.get_auth_url()?;
                mitsuro_core::auth::open_browser(&authorization_url)
                    .context("open the Anthropic authorization page")?;
                self.anthropic_verifier = Some(verifier);
                Ok(OAuthStart::PasteCode { authorization_url })
            }
            AuthMethod::OAuthBrowser if provider == ProviderId::Grok => {
                tokio::spawn(async move {
                    let update = match mitsuro_core::auth::force_grok_browser_login().await {
                        Ok(token) => OAuthStatusUpdate {
                            provider,
                            success: true,
                            message: "Authentication successful".to_owned(),
                            device_code: None,
                            token: Some(mitsuro_core::auth::grok_auth_token_to_oauth_data(&token)),
                        },
                        Err(error) => OAuthStatusUpdate {
                            provider,
                            success: false,
                            message: format!("Grok OAuth failed: {error}"),
                            device_code: None,
                            token: None,
                        },
                    };
                    let _ = status_tx.send(update);
                });
                Ok(OAuthStart::Waiting)
            }
            AuthMethod::OAuthBrowser if provider == ProviderId::OpenAI => {
                tokio::spawn(async move {
                    let update = match BrowserOAuthFlow::new(openai_oauth_config()).run().await {
                        Ok(token) => OAuthStatusUpdate {
                            provider,
                            success: true,
                            message: "Authentication successful".to_owned(),
                            device_code: None,
                            token: Some(token),
                        },
                        Err(error) => OAuthStatusUpdate {
                            provider,
                            success: false,
                            message: format!("OAuth failed: {error}"),
                            device_code: None,
                            token: None,
                        },
                    };
                    let _ = status_tx.send(update);
                });
                Ok(OAuthStart::Waiting)
            }
            AuthMethod::OAuthDevice if provider == ProviderId::OpenAI => {
                tokio::spawn(async move {
                    let flow = DeviceCodeFlow::new(openai_oauth_config());
                    match flow.request_code().await {
                        Ok(code) => {
                            let _ = status_tx.send(OAuthStatusUpdate {
                                provider,
                                success: true,
                                message: "Enter the code in your browser".to_owned(),
                                device_code: Some(DeviceCodeInfo {
                                    user_code: code.user_code.clone(),
                                    verification_uri: code.verification_uri.clone(),
                                }),
                                token: None,
                            });
                            let update =
                                match flow.poll_for_token(&code.device_code, code.interval).await {
                                    Ok(token) => OAuthStatusUpdate {
                                        provider,
                                        success: true,
                                        message: "Authentication successful".to_owned(),
                                        device_code: None,
                                        token: Some(token),
                                    },
                                    Err(error) => OAuthStatusUpdate {
                                        provider,
                                        success: false,
                                        message: format!("Device authentication failed: {error}"),
                                        device_code: None,
                                        token: None,
                                    },
                                };
                            let _ = status_tx.send(update);
                        }
                        Err(error) => {
                            let _ = status_tx.send(OAuthStatusUpdate {
                                provider,
                                success: false,
                                message: format!("Failed to request a device code: {error}"),
                                device_code: None,
                                token: None,
                            });
                        }
                    }
                });
                Ok(OAuthStart::Waiting)
            }
            _ => anyhow::bail!("{provider} does not support {method}."),
        }
    }

    pub fn submit_anthropic_oauth_code(
        &mut self,
        provider: ProviderId,
        pasted_code: String,
    ) -> Result<()> {
        if provider != ProviderId::Anthropic {
            anyhow::bail!("Paste-code OAuth is only available for Anthropic.");
        }
        let verifier = self
            .anthropic_verifier
            .take()
            .ok_or_else(|| anyhow!("The authorization verifier expired. Start again."))?;
        let pasted_code = pasted_code.trim();
        if pasted_code.is_empty() {
            anyhow::bail!("Paste the authorization code before continuing.");
        }
        let (code, state) = pasted_code
            .split_once('#')
            .map_or((pasted_code.to_owned(), None), |(code, state)| {
                (code.to_owned(), Some(state.to_owned()))
            });
        let status_tx = self.services.oauth_status_tx.clone();
        tokio::spawn(async move {
            let flow = PasteCodeOAuthFlow::new(anthropic_oauth_config());
            let update = match flow.exchange_code(&code, state.as_deref(), &verifier).await {
                Ok(token) => OAuthStatusUpdate {
                    provider,
                    success: true,
                    message: "Authentication successful".to_owned(),
                    device_code: None,
                    token: Some(token),
                },
                Err(error) => OAuthStatusUpdate {
                    provider,
                    success: false,
                    message: format!("Token exchange failed: {error}"),
                    device_code: None,
                    token: None,
                },
            };
            let _ = status_tx.send(update);
        });
        Ok(())
    }

    pub fn complete_oauth(
        &mut self,
        provider: ProviderId,
        token: mitsuro_core::auth::OAuthTokenData,
    ) -> Result<bool> {
        OAuthTokenStore::set_persisted(provider, token)?;
        self.activate_provider(provider);
        Ok(self.begin_catalog_refresh(provider))
    }

    pub fn begin_catalog_refresh(&self, provider: ProviderId) -> bool {
        if !mitsuro_core::ai::catalog::supports_dynamic_models(provider) {
            return false;
        }
        let credentials = self.services.credential_store.clone();
        let sender = self.setup_updates.clone();
        tokio::spawn(async move {
            let result =
                mitsuro_core::ai::catalog::fetch_dynamic_models_for_store(provider, &credentials)
                    .await
                    .map_err(|error| error.to_string());
            let _ = sender.send(SetupServiceUpdate::CatalogRefresh { provider, result });
        });
        true
    }

    pub async fn apply_catalog_refresh(
        &mut self,
        provider: ProviderId,
        models: Vec<ModelMetadata>,
    ) -> Result<()> {
        self.services
            .model_registry
            .set_models(provider, models.clone())
            .await;
        if let Some(preferences) = &self.services.preferences {
            preferences.cache_models(provider, &models)?;
        }
        Ok(())
    }

    pub fn activate_provider(&mut self, provider: ProviderId) {
        self.active_provider = provider;
        if self
            .current_model_key
            .as_ref()
            .is_none_or(|key| key.provider != provider)
        {
            self.current_model.clear();
            self.current_model_key = None;
        }
    }

    pub fn select_model(&mut self, key: &ModelKey) -> Result<()> {
        let metadata = self
            .services
            .model_registry
            .try_get_model_by_key(key)
            .ok_or_else(|| anyhow!("The selected model is no longer in the catalog."))?;
        if metadata.provider != self.active_provider {
            anyhow::bail!("The selected model does not belong to the active provider.");
        }
        let client = create_ai_client(&self.services, &metadata).ok_or_else(|| {
            anyhow!("The selected model cannot authenticate with this connection.")
        })?;
        let registry = self.services.tool_registry.clone();
        let cancellation = self.cancellation.clone();
        // Model selection is a synchronous UI boundary, while registry locks
        // are async. These futures only acquire in-memory locks; completing
        // them here guarantees the first submitted turn cannot race an Agent
        // tool that still points at the prior model.
        futures::executor::block_on(register_agent_tool(
            &registry,
            Arc::new(client),
            cancellation,
        ));
        self.services.cached_ai_tools = futures::executor::block_on(registry.get_ai_tools_all());
        self.current_model = metadata.id.clone();
        self.current_model_key = Some(metadata.key());
        self.reasoning_effort = default_reasoning_effort(&metadata);
        self.fast_mode = false;
        if let Some(preferences) = &self.services.preferences {
            preferences.set_current_model_key(&metadata.key())?;
        }
        Ok(())
    }

    pub fn controls_snapshot(&self) -> ControlSnapshot {
        let metadata = self.selected_metadata();
        ControlSnapshot {
            reasoning: self.reasoning_effort.map(reasoning_effort_label),
            fast_available: metadata
                .as_ref()
                .is_some_and(|metadata| metadata.fast_mode.is_some()),
            fast_enabled: self.fast_mode,
            permission: self.permission_mode.as_str().to_owned(),
        }
    }

    pub fn appearance_snapshot(&self) -> AppearanceSnapshot {
        let Some(preferences) = &self.services.preferences else {
            return AppearanceSnapshot::default();
        };
        AppearanceSnapshot {
            theme: preferences
                .get("mitsuro_tui_v2_theme")
                .as_deref()
                .and_then(parse_theme_kind),
            motion: preferences
                .get("mitsuro_tui_v2_motion")
                .as_deref()
                .and_then(parse_motion_preference),
        }
    }

    pub fn persist_theme(&self, theme: ThemeKind) -> Result<()> {
        if let Some(preferences) = &self.services.preferences {
            preferences.set("mitsuro_tui_v2_theme", theme_kind_key(theme))?;
        }
        Ok(())
    }

    pub fn persist_motion(&self, motion: MotionPreference) -> Result<()> {
        if let Some(preferences) = &self.services.preferences {
            preferences.set("mitsuro_tui_v2_motion", motion_preference_key(motion))?;
        }
        Ok(())
    }

    pub fn cycle_reasoning(&mut self) -> ControlSnapshot {
        let Some(metadata) = self.selected_metadata() else {
            return self.controls_snapshot();
        };
        if metadata.reasoning_control == Some(ReasoningControl::OutputOnly) {
            self.reasoning_effort = None;
            return self.controls_snapshot();
        }
        let mut levels: Vec<ReasoningEffort> = metadata
            .supported_reasoning_levels
            .into_iter()
            .filter(|level| *level != ReasoningEffort::Ultra)
            .collect();
        if !metadata.reasoning_is_mandatory && !levels.contains(&ReasoningEffort::None) {
            levels.insert(0, ReasoningEffort::None);
        }
        if levels.is_empty() {
            self.reasoning_effort = None;
            return self.controls_snapshot();
        }
        let current = self
            .reasoning_effort
            .and_then(|effort| levels.iter().position(|candidate| *candidate == effort));
        self.reasoning_effort = Some(levels[current.map_or(0, |index| (index + 1) % levels.len())]);
        self.controls_snapshot()
    }

    pub fn toggle_fast_mode(&mut self) -> ControlSnapshot {
        if self
            .selected_metadata()
            .is_some_and(|metadata| metadata.fast_mode.is_some())
        {
            self.fast_mode = !self.fast_mode;
        } else {
            self.fast_mode = false;
        }
        self.controls_snapshot()
    }

    pub fn toggle_permission_mode(&mut self) -> ControlSnapshot {
        let next = match self.permission_mode {
            PermissionMode::Supervised => PermissionMode::Autonomous,
            PermissionMode::Autonomous => PermissionMode::Supervised,
        };
        self.set_permission_mode(next)
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) -> ControlSnapshot {
        self.permission_mode = mode;
        if let (Some(manager), Some(session_id)) = (
            self.services.session_manager.as_ref(),
            self.current_session_id.as_deref(),
        ) {
            if let Err(error) =
                manager.update_session_permission_mode(session_id, self.permission_mode)
            {
                tracing::warn!(%error, %session_id, "Failed to persist TUI v2 permission mode");
            }
        }
        self.controls_snapshot()
    }

    pub async fn select_model_by_slug(&mut self, slug: &str) -> Result<()> {
        let key = self
            .services
            .model_registry
            .resolve_legacy_key(slug)
            .await
            .map_err(|err| anyhow!("Could not resolve model '{slug}': {err:?}"))?;
        self.activate_provider(key.provider);
        self.select_model(&key)
    }

    pub fn toggle_work_mode(&mut self) -> WorkMode {
        self.work_mode = match self.work_mode {
            WorkMode::Plan => WorkMode::Build,
            WorkMode::Build => WorkMode::Plan,
        };
        if let (Some(manager), Some(session_id)) = (
            self.services.session_manager.as_ref(),
            self.current_session_id.as_deref(),
        ) {
            if let Err(error) = manager.update_session_work_mode(session_id, self.work_mode) {
                tracing::warn!(%error, %session_id, "Failed to persist TUI v2 work mode");
            }
        }
        self.work_mode
    }

    pub async fn shutdown(&self) {
        self.process_registry.kill_all().await;
    }

    fn selected_metadata(&self) -> Option<ModelMetadata> {
        selected_metadata(
            &self.services,
            self.current_model_key.as_ref(),
            &self.current_model,
            self.active_provider,
        )
    }

    fn ensure_session(
        &mut self,
        first_message: &str,
        metadata: &ModelMetadata,
    ) -> Result<(String, String)> {
        if let Some(session_id) = &self.current_session_id {
            let title = self
                .services
                .session_manager
                .as_ref()
                .and_then(|manager| manager.get_session(session_id).ok().flatten())
                .map_or_else(|| "Conversation".to_owned(), |session| session.title);
            return Ok((session_id.clone(), title));
        }

        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        let title = SessionManager::generate_title_from_content(first_message);
        let working_dir = self.working_dir.to_string_lossy();
        let session_id =
            manager.create_session(&title, Some(&metadata.id), Some(working_dir.as_ref()))?;
        manager.update_session_model_selection(
            &session_id,
            Some(&metadata.key()),
            metadata.catalog_revision.as_deref(),
        )?;
        manager.update_session_permission_mode(&session_id, self.permission_mode)?;
        manager.update_session_work_mode(&session_id, self.work_mode)?;
        self.current_session_id = Some(session_id.clone());
        Ok((session_id, title))
    }

    fn save_message(&self, session_id: &str, message: &ModelMessage) -> Result<()> {
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        manager.save_message(
            session_id,
            "user",
            &serde_json::to_string(&message.content)?,
        )?;
        Ok(())
    }

    fn save_user_text_once(&self, session_id: &str, text: &str) -> Result<()> {
        let already_persisted = self
            .load_conversation(session_id)?
            .last()
            .is_some_and(|message| {
                message.role == Role::User
                    && matches!(
                        message.content.as_slice(),
                        [Content::Text { text: existing, .. }] if existing == text
                    )
            });
        if already_persisted {
            return Ok(());
        }

        self.save_message(
            session_id,
            &ModelMessage {
                role: Role::User,
                content: vec![Content::text(text.to_owned())],
            },
        )
    }

    fn load_conversation(&self, session_id: &str) -> Result<Vec<ModelMessage>> {
        let manager = self
            .services
            .session_manager
            .as_ref()
            .ok_or_else(|| anyhow!("Session storage is unavailable."))?;
        let mut messages = Vec::new();
        for (role, content) in manager.load_session_messages(session_id)? {
            if role != "user" && role != "assistant" {
                continue;
            }
            messages.push(ModelMessage {
                role: if role == "assistant" {
                    Role::Assistant
                } else {
                    Role::User
                },
                content: serde_json::from_str(&content)?,
            });
        }
        Ok(messages)
    }
}

/// Read current git branch directly from `.git/HEAD` without spawning a subprocess.
fn read_git_branch_fast(start: &Path) -> Option<String> {
    let mut dir = Some(start);
    while let Some(current) = dir {
        let dot_git = current.join(".git");
        let head_path = if dot_git.is_dir() {
            dot_git.join("HEAD")
        } else if dot_git.is_file() {
            let content = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir = content.trim().strip_prefix("gitdir:")?.trim();
            let resolved = Path::new(gitdir);
            if resolved.is_absolute() {
                resolved.join("HEAD")
            } else {
                current.join(resolved).join("HEAD")
            }
        } else {
            dir = current.parent();
            continue;
        };
        let head = std::fs::read_to_string(head_path).ok()?;
        let trimmed = head.trim();
        if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
            if !branch.is_empty() {
                return Some(branch.to_owned());
            }
        }
        return None;
    }
    None
}

fn index_project_entries(root: &Path) -> Vec<ProjectEntry> {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .standard_filters(true)
        .hidden(true)
        .follow_links(false)
        .filter_entry(|entry| {
            entry.file_name().to_str().is_none_or(|name| {
                !matches!(
                    name,
                    ".git"
                        | "node_modules"
                        | "target"
                        | "dist"
                        | "build"
                        | "__pycache__"
                        | ".venv"
                        | "venv"
                )
            })
        });
    let mut files = builder
        .build()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type().and_then(|kind| {
                if kind.is_dir() {
                    Some(ProjectEntryKind::Directory)
                } else if kind.is_file() {
                    Some(ProjectEntryKind::File)
                } else {
                    None
                }
            })?;
            let path = entry.path().strip_prefix(root).ok()?;
            (!path.as_os_str().is_empty())
                .then(|| ProjectEntry::new(path.to_string_lossy().into_owned(), kind))
        })
        .take(MAX_PROJECT_FILE_INDEX)
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files.dedup_by(|left, right| left.path == right.path);
    files
}

fn prepare_user_input(
    text: &str,
    working_dir: &Path,
    message_id: &str,
    pending_clipboard_images: &mut HashMap<String, (usize, usize, Vec<u8>)>,
) -> Result<PreparedInput> {
    if !has_image_references(text) {
        return Ok(PreparedInput {
            content: vec![Content::text(text.to_owned())],
            display_text: text.to_owned(),
            attachments: Vec::new(),
            consumed_clipboard_ids: Vec::new(),
        });
    }

    let mut content = Vec::new();
    let mut text_parts = Vec::new();
    let mut attachments = Vec::new();
    let mut consumed_clipboard_ids = Vec::new();
    let mut file_count = 0usize;
    for segment in parse_input(text, working_dir) {
        match segment {
            InputSegment::Text(value) => {
                if !value.is_empty() {
                    text_parts.push(value.clone());
                    content.push(Content::text(value));
                }
            }
            InputSegment::ImagePath(path) => {
                file_count = file_count.saturating_add(1);
                check_file_limit(file_count)?;
                let loaded = load_from_path(&path)?;
                attachments.push(attachment_from_content(
                    &loaded.content,
                    loaded.display_name,
                    message_id,
                    attachments.len(),
                ));
                content.push(loaded.content);
            }
            InputSegment::ImageUrl(url) => {
                file_count = file_count.saturating_add(1);
                check_file_limit(file_count)?;
                let loaded = load_from_url(&url)?;
                attachments.push(attachment_from_content(
                    &loaded.content,
                    loaded.display_name,
                    message_id,
                    attachments.len(),
                ));
                content.push(loaded.content);
            }
            InputSegment::ClipboardImage(reference) => {
                let clipboard_id = reference.strip_prefix("clipboard:").unwrap_or(&reference);
                if let Some((width, height, bytes)) = pending_clipboard_images.get(clipboard_id) {
                    file_count = file_count.saturating_add(1);
                    check_file_limit(file_count)?;
                    let loaded = load_from_clipboard_rgba(*width, *height, bytes)?;
                    let display_name = format!(
                        "clipboard-{}.png",
                        clipboard_id.chars().take(8).collect::<String>()
                    );
                    attachments.push(attachment_from_content(
                        &loaded.content,
                        display_name,
                        message_id,
                        attachments.len(),
                    ));
                    content.push(loaded.content);
                    consumed_clipboard_ids.push(clipboard_id.to_owned());
                } else {
                    let value = format!("[{reference}]");
                    text_parts.push(value.clone());
                    content.push(Content::text(value));
                }
            }
        }
    }

    if content.is_empty() {
        anyhow::bail!("The message did not contain any usable text or attachments.");
    }
    Ok(PreparedInput {
        content,
        display_text: text_parts.join(" "),
        attachments,
        consumed_clipboard_ids,
    })
}

fn check_file_limit(count: usize) -> Result<()> {
    if count > MAX_FILES_PER_MESSAGE {
        anyhow::bail!("Too many files (max {MAX_FILES_PER_MESSAGE} per message)");
    }
    Ok(())
}

fn attachment_from_content(
    content: &Content,
    label: String,
    message_id: &str,
    index: usize,
) -> AttachmentPart {
    let (kind, media_type, url, embedded) = match content {
        Content::Image { image, detail: _ } => (
            AttachmentKind::Image,
            image.media_type.clone(),
            image.url.clone(),
            image.base64.is_some(),
        ),
        Content::Document { source } => (
            AttachmentKind::Document,
            Some(source.media_type.clone()),
            source.url.clone(),
            source.data.is_some(),
        ),
        _ => unreachable!("attachment loader returned non-attachment content"),
    };
    AttachmentPart {
        id: PartId::from_semantic(format!("{message_id}/attachment:{index}")),
        kind,
        label,
        media_type,
        url,
        embedded,
    }
}

struct ParsedLocalEndpointInput {
    base_url: String,
    /// `None` preserves existing key, `Some(None)` clears it, `Some(Some(k))` sets it.
    api_key: Option<Option<String>>,
    context_window: Option<usize>,
}

fn parse_local_endpoint_input(
    raw_input: &str,
    default_url: Option<&str>,
) -> Result<ParsedLocalEndpointInput> {
    let min_ctx = mitsuro_core::ai::local_catalog::MIN_LOCAL_CONTEXT_WINDOW;
    let mut url_token: Option<&str> = None;
    let mut api_key: Option<Option<String>> = None;
    let mut context_window: Option<usize> = None;

    for token in raw_input.split_whitespace() {
        if let Some(value) = token
            .strip_prefix("ctx=")
            .or_else(|| token.strip_prefix("context="))
        {
            let trimmed = value.trim();
            if trimmed.eq_ignore_ascii_case("auto")
                || trimmed.eq_ignore_ascii_case("none")
                || trimmed == "0"
            {
                context_window = None;
            } else {
                let parsed = trimmed.parse::<usize>().map_err(|_| {
                    anyhow!("Invalid context limit '{trimmed}' (expected e.g. ctx=10240)")
                })?;
                if parsed < min_ctx {
                    anyhow::bail!("Context limit must be at least {min_ctx} tokens.");
                }
                context_window = Some(parsed);
            }
        } else if let Some(value) = token
            .strip_prefix("key=")
            .or_else(|| token.strip_prefix("api_key="))
        {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                api_key = Some(None);
            } else {
                api_key = Some(Some(trimmed.to_owned()));
            }
        } else if url_token.is_none() {
            url_token = Some(token);
        } else {
            anyhow::bail!("Unexpected token '{token}'. Use: <url> [ctx=10240] [key=token]");
        }
    }

    let effective = url_token
        .or(default_url)
        .ok_or_else(|| anyhow!("Endpoint URL cannot be empty."))?;
    let base_url = mitsuro_core::ai::local_catalog::normalize_local_base_url(effective)?;
    Ok(ParsedLocalEndpointInput {
        base_url,
        api_key,
        context_window,
    })
}

fn selected_metadata(
    services: &AppServices,
    key: Option<&ModelKey>,
    model: &str,
    provider: ProviderId,
) -> Option<ModelMetadata> {
    let key = key?;
    (key.model_id == model && key.provider == provider)
        .then(|| services.model_registry.try_get_model_by_key(key))
        .flatten()
}

fn create_ai_client(services: &AppServices, metadata: &ModelMetadata) -> Option<AiClient> {
    let credential = if metadata.provider == ProviderId::Anthropic {
        mitsuro_core::auth::resolve_anthropic_auth(&services.credential_store).credential
    } else if metadata.provider == ProviderId::OpenAI {
        crate::tui_support::auth::resolve_openai_auth_for_metadata(
            metadata,
            &services.credential_store,
        )
        .credential
    } else if metadata.provider == ProviderId::Grok {
        mitsuro_core::auth::resolve_grok_auth(&services.credential_store).credential
    } else if metadata.provider.is_opencode() {
        services
            .credential_store
            .get_auth(&metadata.provider)
            .or_else(|| {
                std::env::var(metadata.provider.api_key_env_var())
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            })
            .or_else(|| {
                (metadata.provider == ProviderId::OpenCode)
                    .then(|| std::env::var("OPENCODE_CONSOLE_API_KEY").ok())
                    .flatten()
                    .filter(|value| !value.trim().is_empty())
            })
    } else {
        services.credential_store.get_auth(&metadata.provider)
    }?;

    let config =
        crate::tui_support::auth::create_client_config(metadata, &services.credential_store);
    AiClient::new_with_resolved_model(config, credential, metadata.resolve_runtime()).ok()
}

fn reasoning_effort_label(effort: ReasoningEffort) -> String {
    match effort {
        ReasoningEffort::None => "reasoning off",
        ReasoningEffort::Minimal => "reasoning minimal",
        ReasoningEffort::Low => "reasoning low",
        ReasoningEffort::Medium => "reasoning medium",
        ReasoningEffort::High => "reasoning high",
        ReasoningEffort::XHigh => "reasoning xhigh",
        ReasoningEffort::Max => "reasoning max",
        ReasoningEffort::Ultra => "reasoning ultra",
    }
    .to_owned()
}

const fn theme_kind_key(theme: ThemeKind) -> &'static str {
    match theme {
        ThemeKind::MitsuroDark => "mitsuro_dark",
        ThemeKind::MitsuroLight => "mitsuro_light",
        ThemeKind::TerminalAdaptive => "terminal_adaptive",
        ThemeKind::HighContrast => "high_contrast",
    }
}

fn parse_theme_kind(value: &str) -> Option<ThemeKind> {
    match value {
        "mitsuro_dark" => Some(ThemeKind::MitsuroDark),
        "mitsuro_light" => Some(ThemeKind::MitsuroLight),
        "terminal_adaptive" => Some(ThemeKind::TerminalAdaptive),
        "high_contrast" => Some(ThemeKind::HighContrast),
        _ => None,
    }
}

const fn motion_preference_key(motion: MotionPreference) -> &'static str {
    match motion {
        MotionPreference::Full => "full",
        MotionPreference::Reduced => "reduced",
        MotionPreference::Off => "off",
    }
}

fn parse_motion_preference(value: &str) -> Option<MotionPreference> {
    match value {
        "full" => Some(MotionPreference::Full),
        "reduced" => Some(MotionPreference::Reduced),
        "off" => Some(MotionPreference::Off),
        _ => None,
    }
}

fn default_reasoning_effort(metadata: &ModelMetadata) -> Option<ReasoningEffort> {
    metadata.default_reasoning_level.or_else(|| {
        metadata
            .reasoning_is_mandatory
            .then(|| metadata.supported_reasoning_levels.first().copied())
            .flatten()
    })
}

fn codex_effort(effort: ReasoningEffort) -> Option<CodexReasoningEffort> {
    match effort {
        ReasoningEffort::None => None,
        ReasoningEffort::Minimal => Some(CodexReasoningEffort::Minimal),
        ReasoningEffort::Low => Some(CodexReasoningEffort::Low),
        ReasoningEffort::Medium => Some(CodexReasoningEffort::Medium),
        ReasoningEffort::High => Some(CodexReasoningEffort::High),
        ReasoningEffort::XHigh => Some(CodexReasoningEffort::XHigh),
        ReasoningEffort::Max | ReasoningEffort::Ultra => Some(CodexReasoningEffort::Max),
    }
}

fn anthropic_effort(effort: ReasoningEffort) -> Option<AnthropicAdaptiveEffort> {
    match effort {
        ReasoningEffort::None => None,
        ReasoningEffort::Minimal | ReasoningEffort::Low => Some(AnthropicAdaptiveEffort::Low),
        ReasoningEffort::Medium => Some(AnthropicAdaptiveEffort::Medium),
        ReasoningEffort::High => Some(AnthropicAdaptiveEffort::High),
        ReasoningEffort::XHigh => Some(AnthropicAdaptiveEffort::XHigh),
        ReasoningEffort::Max | ReasoningEffort::Ultra => Some(AnthropicAdaptiveEffort::Max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_entry_index_is_relative_bounded_and_respects_ignored_directories() {
        let root = tempfile::tempdir().expect("temporary project");
        std::fs::create_dir_all(root.path().join("src")).expect("src directory");
        std::fs::create_dir_all(root.path().join("target")).expect("target directory");
        std::fs::write(root.path().join("src/main.rs"), "fn main() {}").expect("source fixture");
        std::fs::write(root.path().join("target/generated.rs"), "generated")
            .expect("ignored fixture");
        std::fs::write(root.path().join(".secret"), "hidden").expect("hidden fixture");

        let files = index_project_entries(root.path());
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "src");
        assert!(files[0].is_directory());
        assert_eq!(files[1].path, "src/main.rs");
        assert_eq!(files[1].name(), "main.rs");
        assert!(!Path::new(&files[1].path).is_absolute());
        assert!(files.len() <= MAX_PROJECT_FILE_INDEX);
    }

    #[test]
    fn started_run_is_the_only_live_channel_boundary() {
        fn assert_send<T: Send>() {}
        assert_send::<StartedRun>();
    }

    #[test]
    fn provider_effort_mappings_are_explicit_and_bounded() {
        assert_eq!(codex_effort(ReasoningEffort::None), None);
        assert_eq!(
            codex_effort(ReasoningEffort::Ultra),
            Some(CodexReasoningEffort::Max)
        );
        assert_eq!(anthropic_effort(ReasoningEffort::None), None);
        assert_eq!(
            anthropic_effort(ReasoningEffort::Ultra),
            Some(AnthropicAdaptiveEffort::Max)
        );
        assert_eq!(
            reasoning_effort_label(ReasoningEffort::XHigh),
            "reasoning xhigh"
        );
    }

    #[test]
    fn prepared_input_preserves_text_order_without_rendering_payloads() {
        let mut clipboard = HashMap::new();
        let prepared = prepare_user_input(
            "Review [https://example.com/screen.png] carefully",
            Path::new("/workspace"),
            "local-7",
            &mut clipboard,
        )
        .expect("URL attachments do not require network access");

        assert_eq!(prepared.display_text, "Review carefully");
        assert_eq!(prepared.content.len(), 3);
        assert_eq!(prepared.attachments.len(), 1);
        assert_eq!(prepared.attachments[0].kind, AttachmentKind::Image);
        assert_eq!(
            prepared.attachments[0].url.as_deref(),
            Some("https://example.com/screen.png")
        );
        assert!(!format!("{:?}", prepared.attachments).contains("base64"));
    }

    #[test]
    fn clipboard_attachment_is_consumed_only_after_the_caller_commits() {
        let mut clipboard = HashMap::from([("clip-1".to_owned(), (1, 1, vec![0, 0, 0, 255]))]);
        let prepared = prepare_user_input(
            "Describe [clipboard:clip-1]",
            Path::new("/workspace"),
            "local-8",
            &mut clipboard,
        )
        .expect("valid RGBA clipboard image");

        assert!(clipboard.contains_key("clip-1"));
        assert_eq!(prepared.consumed_clipboard_ids, ["clip-1"]);
        assert_eq!(prepared.attachments.len(), 1);
        assert!(prepared.attachments[0].embedded);
    }

    #[test]
    fn v2_appearance_keys_round_trip_without_legacy_theme_aliases() {
        for theme in [
            ThemeKind::MitsuroDark,
            ThemeKind::MitsuroLight,
            ThemeKind::TerminalAdaptive,
            ThemeKind::HighContrast,
        ] {
            assert_eq!(parse_theme_kind(theme_kind_key(theme)), Some(theme));
        }
        for motion in [
            MotionPreference::Full,
            MotionPreference::Reduced,
            MotionPreference::Off,
        ] {
            assert_eq!(
                parse_motion_preference(motion_preference_key(motion)),
                Some(motion)
            );
        }
        assert_eq!(parse_theme_kind("krusty"), None);
    }

    #[test]
    fn default_reasoning_and_codex_runtime_context_match_core_contracts() {
        let mut grok = ModelMetadata::new("grok-4.7", "Grok 4.7", ProviderId::Grok)
            .with_context(256_000, 128_000);
        grok.supported_reasoning_levels = vec![
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
        ];
        grok.default_reasoning_level = Some(ReasoningEffort::Medium);
        assert_eq!(
            default_reasoning_effort(&grok),
            Some(ReasoningEffort::Medium)
        );
        assert_eq!(
            effective_context_window_for_runtime(false, 256_000),
            256_000
        );
        assert_eq!(effective_context_window_for_runtime(true, 500_000), 500_000);
        assert_eq!(effective_context_window_for_runtime(true, 272_000), 272_000);
        assert_eq!(
            effective_context_window_for_runtime(true, 1_050_000),
            872_000
        );

        let mut exo_toggle = ModelMetadata::new(
            "mlx-community/Qwen3.5-9B-4bit",
            "Qwen3.5-9B-4bit",
            ProviderId::Exo,
        )
        .with_transport(mitsuro_core::ai::models::ApiFormat::OpenAI)
        .with_thinking(mitsuro_core::ai::providers::ReasoningFormat::OpenAI)
        .with_reasoning_levels(
            vec![ReasoningEffort::None, ReasoningEffort::High],
            Some(ReasoningEffort::High),
            false,
        )
        .with_reasoning_control(ReasoningControl::Boolean);
        assert_eq!(
            default_reasoning_effort(&exo_toggle),
            Some(ReasoningEffort::High)
        );
        exo_toggle.reasoning_control = Some(ReasoningControl::OutputOnly);
        exo_toggle.supported_reasoning_levels.clear();
        exo_toggle.default_reasoning_level = None;
        assert_eq!(default_reasoning_effort(&exo_toggle), None);
    }

    #[test]
    fn parse_local_endpoint_input_handles_url_ctx_and_optional_key() {
        let bare = parse_local_endpoint_input("http://127.0.0.1:52415/v1/", None).unwrap();
        assert_eq!(bare.base_url, "http://127.0.0.1:52415");
        assert_eq!(bare.context_window, None);
        assert_eq!(bare.api_key, None);

        let with_opts =
            parse_local_endpoint_input("http://100.64.0.5:52415 ctx=10240 key=lan-secret", None)
                .unwrap();
        assert_eq!(with_opts.base_url, "http://100.64.0.5:52415");
        assert_eq!(with_opts.context_window, Some(10_240));
        assert_eq!(with_opts.api_key, Some(Some("lan-secret".to_owned())));

        let fallback_url =
            parse_local_endpoint_input("ctx=12288", Some("http://127.0.0.1:52415")).unwrap();
        assert_eq!(fallback_url.base_url, "http://127.0.0.1:52415");
        assert_eq!(fallback_url.context_window, Some(12_288));

        assert!(parse_local_endpoint_input("http://127.0.0.1:52415 ctx=512", None).is_err());
    }
}
