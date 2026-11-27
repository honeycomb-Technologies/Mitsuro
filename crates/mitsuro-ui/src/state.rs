//! Platform-agnostic UI state and command contract for Mitsuro Rune frontends.
//!
//! Keeps `mitsuro-ui` completely decoupled from Tokio/reqwest so desktop, future
//! Rune mobile targets, and deterministic headless tests share the exact same state
//! machine and view tree.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mitsuro_protocol::{
    ProjectDto, QueuedInputDto, ThreadSearchHitDto, ThreadTaskDto, ThreadTaskStatusDto,
};
use rune::TextEdit;
use rune_kit::PaneState;
use serde_json::Value;

use crate::tokens::UiScale;

/// Callback invoked synchronously when the user triggers an action in the UI.
pub type CommandSink = Arc<dyn Fn(UiCommand) + Send + Sync>;

/// High-level commands emitted by the UI to the host (HTTP/SSE server worker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    RefreshWorkspace,
    ConnectServer {
        server_url: String,
    },
    SelectProject {
        project_id: Option<String>,
    },
    CreateProject {
        name: String,
        root_path: Option<String>,
    },
    BrowseDirectory {
        path: Option<String>,
    },
    SelectDirectory {
        path: String,
    },
    NewThreadInDirectory {
        directory: Option<String>,
    },
    SelectThread {
        session_id: String,
    },
    DeleteThread {
        session_id: String,
    },
    NewThread {
        project_id: Option<String>,
    },
    SelectModel {
        model_id: String,
        model_key: Option<Value>,
    },
    SendMessage {
        prompt: String,
    },
    CancelStream {
        session_id: Option<String>,
    },
    ApproveTool {
        session_id: String,
        tool_call_id: String,
        approved: bool,
    },
    SearchThreads {
        query: String,
    },
    RunSchedule {
        schedule_id: String,
    },
    ToggleSchedulePause {
        schedule_id: String,
        pause: bool,
    },
    SetPermissionMode {
        mode: PermissionModeUi,
    },
    SetWorkMode {
        mode: WorkModeUi,
    },
    SetThinkingLevel {
        level: ThinkingLevelUi,
    },
    SetFastMode {
        enabled: bool,
    },
    RefreshSettingsData,
    RefreshModels,
    SaveProviderKey {
        provider_id: String,
        api_key: String,
    },
    SaveLocalProvider {
        provider_id: String,
        base_url: String,
        api_key: String,
        context_window: Option<usize>,
    },
    DeleteProviderKey {
        provider_id: String,
    },
    StartProviderOAuth {
        provider_id: String,
    },
    SubmitOAuthCode {
        provider_id: String,
        code: String,
    },
    RefreshSkills,
    RefreshGit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionModeUi {
    #[default]
    Supervised,
    Autonomous,
}

impl PermissionModeUi {
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Supervised => "supervised",
            Self::Autonomous => "autonomous",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Supervised => "Supervised",
            Self::Autonomous => "YOLO",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Supervised => Self::Autonomous,
            Self::Autonomous => Self::Supervised,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkModeUi {
    #[default]
    Build,
    Plan,
}

impl WorkModeUi {
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Plan => "plan",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Build => "Build",
            Self::Plan => "Plan",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Build => Self::Plan,
            Self::Plan => Self::Build,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingLevelUi {
    Off,
    Low,
    #[default]
    Medium,
    High,
    XHigh,
    Max,
}

impl ThinkingLevelUi {
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
    ];

    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Low => "Low",
            Self::Medium => "Med",
            Self::High => "High",
            Self::XHigh => "XHigh",
            Self::Max => "Max",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::XHigh => "Extra High",
            Self::Max => "Max",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Off => "Direct replies without extended reasoning",
            Self::Low => "Fast, light reasoning for straightforward tasks",
            Self::Medium => "Balanced reasoning depth and latency",
            Self::High => "Deep reasoning for complex debugging and architecture",
            Self::XHigh => "Extra-high effort for hard multi-step work",
            Self::Max => "Maximum reasoning budget supported by this model",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "low" | "minimal" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" => Some(Self::XHigh),
            "max" | "ultra" => Some(Self::Max),
            _ => None,
        }
    }

    pub fn next_in(self, allowed: &[Self]) -> Self {
        if allowed.is_empty() {
            return match self {
                Self::Off => Self::Low,
                Self::Low => Self::Medium,
                Self::Medium => Self::High,
                Self::High => Self::XHigh,
                Self::XHigh => Self::Max,
                Self::Max => Self::Off,
            };
        }
        if let Some(pos) = allowed.iter().position(|level| *level == self) {
            allowed[(pos + 1) % allowed.len()]
        } else {
            allowed[0]
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveSurface {
    #[default]
    Workspace,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolVisibilityMode {
    /// Antigravity / Amp / T3 default: compact expandable accordion per turn.
    #[default]
    Compact,
    /// Show tool steps expanded by default.
    Expanded,
    /// Hide intermediate tool chatter (errors and approvals remain visible).
    Zen,
}

impl ToolVisibilityMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Expanded => "Expanded",
            Self::Zen => "Zen",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FollowUpMode {
    #[default]
    Queue,
    Steer,
}

impl FollowUpMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queue => "Queue after turn",
            Self::Steer => "Steer live turn",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Chat,
    Connection,
    Providers,
    Skills,
    Memory,
    Mcp,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 8] = [
        Self::Appearance,
        Self::Chat,
        Self::Connection,
        Self::Providers,
        Self::Skills,
        Self::Memory,
        Self::Mcp,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Chat => "Chat & Tools",
            Self::Connection => "Connection",
            Self::Providers => "Providers",
            Self::Skills => "Skills",
            Self::Memory => "Memory",
            Self::Mcp => "MCP Servers",
            Self::About => "Shortcuts & About",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Tasks,
    Schedules,
    Git,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    Connecting,
    Connected { server_url: String },
    Disconnected { reason: String },
}

impl Default for ConnectionStatus {
    fn default() -> Self {
        Self::Connecting
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub display_name: String,
    pub provider: String,
    pub provider_id: String,
    pub key: Option<Value>,
    pub context_window: usize,
    pub max_output: usize,
    pub supports_thinking: bool,
    pub supported_reasoning_levels: Vec<ThinkingLevelUi>,
    pub default_reasoning_level: Option<ThinkingLevelUi>,
    pub reasoning_is_mandatory: bool,
    pub reasoning_output_only: bool,
    pub supports_fast_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderStatusView {
    pub id: String,
    pub name: String,
    pub configured: bool,
    pub has_oauth: bool,
    pub supports_oauth: bool,
    pub is_local: bool,
    pub base_url: Option<String>,
    pub default_base_url: Option<String>,
    pub context_window: Option<usize>,
    pub has_api_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSummaryView {
    pub name: String,
    pub description: String,
    pub source: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySummaryView {
    pub id: String,
    pub memory_type: String,
    pub title: String,
    pub preview: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerView {
    pub name: String,
    pub server_type: String,
    pub status: String,
    pub connected: bool,
    pub tool_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChangedFileView {
    pub path: String,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatusView {
    pub in_repo: bool,
    pub branch: Option<String>,
    pub files: Vec<GitChangedFileView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub project_dir: Option<String>,
    pub working_dir: Option<String>,
    pub agent_state: String,
    pub updated_at: String,
    pub model: Option<String>,
    pub token_count: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCallStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallView {
    pub id: String,
    pub name: String,
    pub status: ToolCallStatus,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTurn {
    pub id: String,
    pub role: TurnRole,
    pub markdown: String,
    pub thinking: Option<String>,
    pub tools: Vec<ToolCallView>,
    pub is_streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApprovalView {
    pub session_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleSummary {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub status: String,
    pub next_run_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseDirEntry {
    pub name: String,
    pub path: String,
}

/// Unified Folder/Project group rendered in the collapsible sidebar tree.
#[derive(Debug, Clone)]
pub struct FolderGroup<'a> {
    pub key: String,
    pub name: String,
    pub root_path: Option<String>,
    pub threads: Vec<&'a ThreadSummary>,
    pub has_busy: bool,
}

/// Complete reactive state tree rendered by [`crate::view::view`].
pub struct MitsuroUiState {
    pub connection: ConnectionStatus,
    pub active_surface: ActiveSurface,
    pub settings_section: SettingsSection,
    pub inspector_tab: InspectorTab,

    pub projects: Vec<ProjectDto>,
    pub selected_project_id: Option<String>,
    /// Active working directory (unified Folder == Project).
    pub active_directory: Option<String>,
    /// Folder keys currently expanded in the sidebar tree.
    pub expanded_folders: BTreeSet<String>,
    /// Live `/api/files/browse` directory picker state.
    pub folder_picker_open: bool,
    pub folder_browse_current: String,
    pub folder_browse_parent: Option<String>,
    pub folder_browse_entries: Vec<BrowseDirEntry>,
    pub folder_browse_error: Option<String>,
    pub threads: Vec<ThreadSummary>,
    pub active_thread_id: Option<String>,
    pub turns: Vec<ChatTurn>,
    pub tasks: Vec<ThreadTaskDto>,
    pub queued_inputs: Vec<QueuedInputDto>,
    pub schedules: Vec<ScheduleSummary>,
    pub search_hits: Vec<ThreadSearchHitDto>,
    pub pending_approval: Option<PendingApprovalView>,
    pub git: GitStatusView,

    // Model catalog & composer controls (live inside the Liquid Glass message bar)
    pub models: Vec<ModelOption>,
    pub active_model: Option<String>,
    pub active_model_key: Option<Value>,
    pub model_picker_open: bool,
    pub thinking_picker_open: bool,
    pub model_provider_filter: Option<String>,
    pub model_search_input: TextEdit,
    pub thinking_level: ThinkingLevelUi,
    pub fast_mode: bool,
    pub work_mode: WorkModeUi,
    pub permission_mode: PermissionModeUi,
    pub token_count: usize,

    // Settings data & forms
    pub providers: Vec<ProviderStatusView>,
    pub provider_key_inputs: BTreeMap<String, TextEdit>,
    pub provider_url_inputs: BTreeMap<String, TextEdit>,
    pub provider_context_inputs: BTreeMap<String, TextEdit>,
    pub editing_provider_id: Option<String>,
    pub oauth_paste_provider_id: Option<String>,
    pub oauth_code_input: TextEdit,
    pub skills: Vec<SkillSummaryView>,
    pub memories: Vec<MemorySummaryView>,
    pub mcp_servers: Vec<McpServerView>,
    pub server_url_input: TextEdit,
    pub settings_notice: Option<String>,

    // Sidebar inline project add form
    pub adding_project: bool,
    pub new_project_name: TextEdit,
    pub new_project_path: TextEdit,

    // Composer, search, panes & appearance
    pub composer: TextEdit,
    pub search_input: TextEdit,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    pub compact_drawer_open: bool,
    pub dark_override: Option<bool>,
    pub ui_scale: UiScale,
    pub liquid_glass_enabled: bool,
    pub tool_visibility: ToolVisibilityMode,
    pub follow_up_mode: FollowUpMode,
    /// Turn IDs whose tool/thinking activity accordion is explicitly toggled open (or closed when Expanded).
    pub toggled_activity_turns: BTreeSet<String>,

    pub is_streaming: bool,
    pub status_banner: Option<String>,
    pub t: f64,

    pub pending_commands: Vec<UiCommand>,
    command_sink: Option<CommandSink>,
}

impl Default for MitsuroUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl MitsuroUiState {
    pub fn new() -> Self {
        Self {
            connection: ConnectionStatus::Connecting,
            active_surface: ActiveSurface::Workspace,
            settings_section: SettingsSection::Appearance,
            inspector_tab: InspectorTab::Tasks,
            projects: Vec::new(),
            selected_project_id: None,
            active_directory: None,
            expanded_folders: BTreeSet::new(),
            folder_picker_open: false,
            folder_browse_current: String::new(),
            folder_browse_parent: None,
            folder_browse_entries: Vec::new(),
            folder_browse_error: None,
            threads: Vec::new(),
            active_thread_id: None,
            turns: Vec::new(),
            tasks: Vec::new(),
            queued_inputs: Vec::new(),
            schedules: Vec::new(),
            search_hits: Vec::new(),
            pending_approval: None,
            git: GitStatusView::default(),
            models: Vec::new(),
            active_model: None,
            active_model_key: None,
            model_picker_open: false,
            thinking_picker_open: false,
            model_provider_filter: None,
            model_search_input: TextEdit::new(""),
            thinking_level: ThinkingLevelUi::Medium,
            fast_mode: false,
            work_mode: WorkModeUi::Build,
            permission_mode: PermissionModeUi::Supervised,
            token_count: 0,
            providers: Vec::new(),
            provider_key_inputs: BTreeMap::new(),
            provider_url_inputs: BTreeMap::new(),
            provider_context_inputs: BTreeMap::new(),
            editing_provider_id: None,
            oauth_paste_provider_id: None,
            oauth_code_input: TextEdit::new(""),
            skills: Vec::new(),
            memories: Vec::new(),
            mcp_servers: Vec::new(),
            server_url_input: TextEdit::new(""),
            settings_notice: None,
            adding_project: false,
            new_project_name: TextEdit::new(""),
            new_project_path: TextEdit::new(""),
            composer: TextEdit::new(""),
            search_input: TextEdit::new(""),
            sidebar: PaneState::new(300.0).range(240.0, 420.0),
            inspector: PaneState::new(320.0).range(250.0, 440.0).collapsed(),
            compact_drawer_open: false,
            dark_override: None,
            ui_scale: UiScale::Comfortable,
            liquid_glass_enabled: true,
            tool_visibility: ToolVisibilityMode::Compact,
            follow_up_mode: FollowUpMode::Queue,
            toggled_activity_turns: BTreeSet::new(),
            is_streaming: false,
            status_banner: None,
            t: 0.0,
            pending_commands: Vec::new(),
            command_sink: None,
        }
    }

    pub fn with_command_sink(mut self, sink: CommandSink) -> Self {
        self.command_sink = Some(sink);
        self
    }

    /// Emit a UI command to the attached host sink (or queue it for tests).
    pub fn emit(&mut self, cmd: UiCommand) {
        if let Some(ref sink) = self.command_sink {
            sink(cmd);
        } else {
            self.pending_commands.push(cmd);
        }
    }

    /// Whether the tool/thinking accordion for `turn_id` is currently expanded.
    pub fn is_activity_expanded(&self, turn_id: &str) -> bool {
        let toggled = self.toggled_activity_turns.contains(turn_id);
        match self.tool_visibility {
            ToolVisibilityMode::Expanded => !toggled,
            ToolVisibilityMode::Compact | ToolVisibilityMode::Zen => toggled,
        }
    }

    /// Toggle expansion of a turn's tool/thinking activity accordion.
    pub fn toggle_activity(&mut self, turn_id: &str) {
        if !self.toggled_activity_turns.remove(turn_id) {
            self.toggled_activity_turns.insert(turn_id.to_string());
        }
    }

    /// Open Settings and trigger a fresh load of providers, skills, memories, and MCP servers.
    pub fn open_settings(&mut self, section: Option<SettingsSection>) {
        if let Some(sec) = section {
            self.settings_section = sec;
        }
        self.active_surface = ActiveSurface::Settings;
        self.model_picker_open = false;
        self.compact_drawer_open = false;
        self.emit(UiCommand::RefreshSettingsData);
    }

    /// Look up the currently active `ModelOption`, if loaded in the catalog.
    pub fn selected_model_option(&self) -> Option<&ModelOption> {
        if let Some(ref key) = self.active_model_key {
            if let Some(found) = self
                .models
                .iter()
                .find(|m| m.key.as_ref() == Some(key))
            {
                return Some(found);
            }
        }
        let id = self.active_model.as_deref()?;
        self.models.iter().find(|m| m.id == id)
    }

    /// Human-readable label for the selected model shown in the Liquid Glass composer bar.
    pub fn active_model_label(&self) -> String {
        if let Some(opt) = self.selected_model_option() {
            return opt.display_name.clone();
        }
        self.active_model
            .clone()
            .unwrap_or_else(|| "Select model".to_string())
    }

    /// Whether a provider has active credentials configured (when provider status is known).
    pub fn is_provider_configured(&self, provider_id: &str, provider_name: &str) -> bool {
        if self.providers.is_empty() {
            return true;
        }
        self.providers
            .iter()
            .find(|p| {
                p.id.eq_ignore_ascii_case(provider_id)
                    || p.name.eq_ignore_ascii_case(provider_name)
            })
            .is_none_or(|p| p.configured)
    }

    /// Loaded models belonging exclusively to configured providers.
    pub fn configured_models(&self) -> Vec<&ModelOption> {
        self.models
            .iter()
            .filter(|m| self.is_provider_configured(&m.provider_id, &m.provider))
            .collect()
    }

    /// Unique configured provider names available in the loaded model catalog.
    pub fn model_providers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in self.configured_models() {
            if !out.iter().any(|p| p == &m.provider) {
                out.push(m.provider.clone());
            }
        }
        out
    }

    /// Models from configured providers matching the active provider pill and search query.
    pub fn filtered_models(&self) -> Vec<&ModelOption> {
        let needle = self.model_search_input.text.trim().to_ascii_lowercase();
        self.configured_models()
            .into_iter()
            .filter(|m| {
                if let Some(ref prov) = self.model_provider_filter {
                    if &m.provider != prov {
                        return false;
                    }
                }
                if !needle.is_empty() {
                    let hay = format!("{} {} {}", m.display_name, m.id, m.provider).to_ascii_lowercase();
                    if !hay.contains(&needle) {
                        return false;
                    }
                }
                true
            })
            .collect()
    }

    /// Ordered reasoning effort choices supported by the currently active model
    /// (aligned with `/api/models` metadata: honors `reasoning_is_mandatory`,
    /// `reasoning_output_only`, and `default_reasoning_level`).
    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevelUi> {
        let Some(opt) = self.selected_model_option() else {
            return ThinkingLevelUi::ALL.to_vec();
        };
        Self::thinking_levels_for_model(opt)
    }

    /// Compute the exact selectable thinking levels for a specific catalog model.
    pub fn thinking_levels_for_model(opt: &ModelOption) -> Vec<ThinkingLevelUi> {
        if opt.reasoning_output_only {
            return vec![ThinkingLevelUi::Off];
        }
        let mut out: Vec<ThinkingLevelUi> = Vec::new();
        for &lvl in &opt.supported_reasoning_levels {
            if !out.contains(&lvl) {
                out.push(lvl);
            }
        }
        let fallback = opt
            .default_reasoning_level
            .filter(|lvl| *lvl != ThinkingLevelUi::Off)
            .unwrap_or(ThinkingLevelUi::Medium);

        if out.is_empty() {
            if !opt.supports_thinking {
                return vec![ThinkingLevelUi::Off];
            }
            return if opt.reasoning_is_mandatory {
                vec![fallback]
            } else {
                vec![ThinkingLevelUi::Off, fallback]
            };
        }

        if opt.reasoning_is_mandatory {
            out.retain(|lvl| *lvl != ThinkingLevelUi::Off);
            if out.is_empty() {
                out.push(fallback);
            }
        } else if !out.contains(&ThinkingLevelUi::Off) {
            out.insert(0, ThinkingLevelUi::Off);
        }
        out
    }

    /// Reconcile a thinking level against a model's advertised capabilities,
    /// preferring `default_reasoning_level` whenever the current level is invalid.
    pub fn normalize_thinking_for_model(
        current: ThinkingLevelUi,
        opt: &ModelOption,
    ) -> ThinkingLevelUi {
        let allowed = Self::thinking_levels_for_model(opt);
        if allowed.contains(&current) {
            return current;
        }
        if let Some(default) = opt.default_reasoning_level {
            if allowed.contains(&default) {
                return default;
            }
        }
        allowed.first().copied().unwrap_or(ThinkingLevelUi::Off)
    }

    /// Reconcile `self.thinking_level` against the currently active model and
    /// return `Some(next)` when the level changed.
    pub fn reconcile_thinking_level(&mut self) -> Option<ThinkingLevelUi> {
        let opt = self.selected_model_option()?.clone();
        let next = Self::normalize_thinking_for_model(self.thinking_level, &opt);
        if next != self.thinking_level {
            self.thinking_level = next;
            Some(next)
        } else {
            None
        }
    }

    /// Select a specific thinking effort level from the picker menu and emit the command.
    pub fn set_thinking_level(&mut self, level: ThinkingLevelUi) {
        self.thinking_level = level;
        self.thinking_picker_open = false;
        self.emit(UiCommand::SetThinkingLevel { level });
    }

    /// Cycle reasoning effort through the active model's supported levels.
    pub fn cycle_thinking_level(&mut self) {
        let allowed = self.available_thinking_levels();
        let next = self.thinking_level.next_in(&allowed);
        self.set_thinking_level(next);
    }

    /// Submit the current composer text, optimistically appending the user turn
    /// when idle (or enqueueing a follow-up when streaming).
    pub fn submit_composer(&mut self) {
        let prompt = self.composer.text.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        self.composer = TextEdit::new("");
        self.model_picker_open = false;
        self.status_banner = None;

        if !self.is_streaming {
            let next_idx = self.turns.len() + 1;
            self.turns.push(ChatTurn {
                id: format!("local-user-{next_idx}"),
                role: TurnRole::User,
                markdown: prompt.clone(),
                thinking: None,
                tools: Vec::new(),
                is_streaming: false,
            });
            self.turns.push(ChatTurn {
                id: format!("local-assistant-{next_idx}"),
                role: TurnRole::Assistant,
                markdown: String::new(),
                thinking: None,
                tools: Vec::new(),
                is_streaming: true,
            });
            self.is_streaming = true;
        }
        self.emit(UiCommand::SendMessage { prompt });
    }

    /// Append a streamed text delta to the active assistant turn.
    pub fn push_text_delta(&mut self, delta: &str) {
        if let Some(last) = self.turns.last_mut().filter(|t| t.role == TurnRole::Assistant) {
            last.markdown.push_str(delta);
            last.is_streaming = true;
        } else {
            self.turns.push(ChatTurn {
                id: format!("stream-assistant-{}", self.turns.len() + 1),
                role: TurnRole::Assistant,
                markdown: delta.to_string(),
                thinking: None,
                tools: Vec::new(),
                is_streaming: true,
            });
        }
        self.is_streaming = true;
    }

    /// Append a streamed thinking delta to the active assistant turn.
    pub fn push_thinking_delta(&mut self, delta: &str) {
        if let Some(last) = self.turns.last_mut().filter(|t| t.role == TurnRole::Assistant) {
            last.thinking.get_or_insert_with(String::new).push_str(delta);
            last.is_streaming = true;
        }
    }

    /// Record a tool call start or completion on the active assistant turn.
    pub fn upsert_tool_call(
        &mut self,
        id: String,
        name: String,
        status: ToolCallStatus,
        summary: String,
    ) {
        if self.turns.last().is_none_or(|t| t.role != TurnRole::Assistant) {
            self.turns.push(ChatTurn {
                id: format!("stream-assistant-{}", self.turns.len() + 1),
                role: TurnRole::Assistant,
                markdown: String::new(),
                thinking: None,
                tools: Vec::new(),
                is_streaming: true,
            });
        }
        if let Some(last) = self.turns.last_mut() {
            if let Some(existing) = last.tools.iter_mut().find(|t| t.id == id) {
                existing.status = status;
                if !summary.is_empty() {
                    existing.summary = summary;
                }
            } else {
                last.tools.push(ToolCallView {
                    id,
                    name,
                    status,
                    summary,
                });
            }
        }
    }

    /// Mark the active stream finished cleanly.
    pub fn finish_stream(&mut self) {
        self.is_streaming = false;
        if let Some(last) = self.turns.last_mut() {
            last.is_streaming = false;
        }
    }

    /// Immediately stop the active stream in the UI and notify the host/server
    /// to cancel both the HTTP SSE task and server-side orchestrator loop.
    pub fn cancel_active_stream(&mut self) {
        let sid = self.active_thread_id.clone();
        self.finish_stream();
        self.pending_approval = None;
        self.emit(UiCommand::CancelStream { session_id: sid });
    }

    /// Toggle expand/collapse for a folder group in the sidebar tree.
    pub fn toggle_folder(&mut self, key: &str) {
        if !self.expanded_folders.remove(key) {
            self.expanded_folders.insert(key.to_string());
        }
    }

    /// Whether a folder group is expanded in the sidebar tree.
    pub fn is_folder_expanded(&self, key: &str) -> bool {
        self.expanded_folders.contains(key)
    }

    /// Human-friendly basename of the active working directory (or `"Workspace"`).
    pub fn active_folder_label(&self) -> String {
        if let Some(ref dir) = self.active_directory {
            return folder_basename(dir);
        }
        if let Some(ref pid) = self.selected_project_id {
            if let Some(p) = self.projects.iter().find(|p| &p.id == pid) {
                return p.name.clone();
            }
        }
        "Select folder".to_string()
    }

    /// Unified Folder/Project groups merging registered projects and thread directories.
    pub fn folder_groups(&self) -> Vec<FolderGroup<'_>> {
        let mut order: Vec<String> = Vec::new();
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        let mut roots: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut grouped: BTreeMap<String, Vec<&ThreadSummary>> = BTreeMap::new();

        // 1. Seed from threads first so folders with recent threads appear at the top.
        for thread in &self.threads {
            let raw_dir = thread
                .project_dir
                .as_deref()
                .or(thread.working_dir.as_deref())
                .map(normalize_folder_path)
                .filter(|p| !p.is_empty());
            let (key, name, root_path) = match raw_dir {
                Some(path) => {
                    let display = folder_basename(&path);
                    (path.clone(), display, Some(path))
                }
                None => ("__general__".to_string(), "General".to_string(), None),
            };
            if !grouped.contains_key(&key) {
                order.push(key.clone());
                names.insert(key.clone(), name);
                roots.insert(key.clone(), root_path);
            }
            grouped.entry(key).or_default().push(thread);
        }

        // 2. Merge registered non-system projects (even if they have 0 threads yet).
        for project in &self.projects {
            if project.is_system {
                continue;
            }
            let Some(ref raw_root) = project.root_path else {
                continue;
            };
            let path = normalize_folder_path(raw_root);
            if path.is_empty() {
                continue;
            }
            if !grouped.contains_key(&path) {
                order.push(path.clone());
                names.insert(path.clone(), folder_basename(&path));
                roots.insert(path.clone(), Some(path.clone()));
                grouped.insert(path, Vec::new());
            } else if !project.name.trim().is_empty() {
                names.insert(path, project.name.clone());
            }
        }

        // 3. Ensure active_directory appears if explicitly chosen.
        if let Some(ref active) = self.active_directory {
            let path = normalize_folder_path(active);
            if !path.is_empty() && !grouped.contains_key(&path) {
                order.insert(0, path.clone());
                names.insert(path.clone(), folder_basename(&path));
                roots.insert(path.clone(), Some(path.clone()));
                grouped.insert(path, Vec::new());
            }
        }

        // Keep General at the bottom if present.
        if let Some(pos) = order.iter().position(|k| k == "__general__") {
            let general = order.remove(pos);
            order.push(general);
        }

        order
            .into_iter()
            .map(|key| {
                let threads = grouped.remove(&key).unwrap_or_default();
                let has_busy = threads
                    .iter()
                    .any(|t| t.agent_state == "streaming" || t.agent_state == "tool_executing");
                let name = names.remove(&key).unwrap_or_else(|| key.clone());
                let root_path = roots.remove(&key).flatten();
                FolderGroup {
                    key,
                    name,
                    root_path,
                    threads,
                    has_busy,
                }
            })
            .collect()
    }

    /// Return threads filtered by the currently selected project (or all when none selected).
    pub fn visible_threads(&self) -> Vec<&ThreadSummary> {
        let Some(ref project_id) = self.selected_project_id else {
            return self.threads.iter().collect();
        };
        let Some(project) = self.projects.iter().find(|p| &p.id == project_id) else {
            return self.threads.iter().collect();
        };
        if project.is_system {
            return self
                .threads
                .iter()
                .filter(|t| t.project_dir.is_none() && t.working_dir.is_none())
                .collect();
        }
        let Some(ref root) = project.root_path else {
            return self.threads.iter().collect();
        };
        self.threads
            .iter()
            .filter(|t| {
                t.project_dir.as_deref() == Some(root.as_str())
                    || t.working_dir.as_deref() == Some(root.as_str())
            })
            .collect()
    }

    /// Resolve the working directory for the selected project, if any.
    pub fn selected_project_root(&self) -> Option<String> {
        let id = self.selected_project_id.as_deref()?;
        self.projects
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| p.root_path.clone())
    }

    /// Build a populated showcase state for `--scene demo`, `--scene streaming`,
    /// `--scene models`, `--scene settings`, `--scene light`, and headless tests.
    pub fn demo(streaming: bool) -> Self {
        let mut state = Self::new();
        state.connection = ConnectionStatus::Connected {
            server_url: "http://127.0.0.1:4193".to_string(),
        };
        state.server_url_input = TextEdit::new("http://127.0.0.1:4193");
        state.models = vec![
            ModelOption {
                id: "claude-opus-5-5".to_string(),
                display_name: "Claude Opus 5.5".to_string(),
                provider: "Anthropic".to_string(),
                provider_id: "anthropic".to_string(),
                key: None,
                context_window: 1_000_000,
                max_output: 64_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::Medium),
                reasoning_is_mandatory: false,
                reasoning_output_only: false,
                supports_fast_mode: true,
            },
            ModelOption {
                id: "claude-sonnet-5-5".to_string(),
                display_name: "Claude Sonnet 5.5".to_string(),
                provider: "Anthropic".to_string(),
                provider_id: "anthropic".to_string(),
                key: None,
                context_window: 1_000_000,
                max_output: 128_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::Medium),
                reasoning_is_mandatory: false,
                reasoning_output_only: false,
                supports_fast_mode: false,
            },
            ModelOption {
                id: "gpt-6.2-sol".to_string(),
                display_name: "GPT-6.2 Sol".to_string(),
                provider: "OpenAI".to_string(),
                provider_id: "openai".to_string(),
                key: None,
                context_window: 272_000,
                max_output: 128_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::High),
                reasoning_is_mandatory: true,
                reasoning_output_only: false,
                supports_fast_mode: true,
            },
            ModelOption {
                id: "gpt-6.2-astra".to_string(),
                display_name: "GPT-6.2 Astra".to_string(),
                provider: "OpenAI".to_string(),
                provider_id: "openai".to_string(),
                key: None,
                context_window: 500_000,
                max_output: 128_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::High),
                reasoning_is_mandatory: true,
                reasoning_output_only: false,
                supports_fast_mode: true,
            },
            ModelOption {
                id: "MiniMax-M3.1-Flash".to_string(),
                display_name: "MiniMax M3.1 Flash".to_string(),
                provider: "MiniMax".to_string(),
                provider_id: "minimax".to_string(),
                key: None,
                context_window: 1_000_000,
                max_output: 64_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::High),
                reasoning_is_mandatory: false,
                reasoning_output_only: false,
                supports_fast_mode: true,
            },
            ModelOption {
                id: "grok-4.7".to_string(),
                display_name: "Grok 4.7".to_string(),
                provider: "Grok".to_string(),
                provider_id: "grok".to_string(),
                key: None,
                context_window: 256_000,
                max_output: 128_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::Medium),
                reasoning_is_mandatory: false,
                reasoning_output_only: false,
                supports_fast_mode: false,
            },
            ModelOption {
                id: "glm-5.4".to_string(),
                display_name: "GLM 5.4".to_string(),
                provider: "Z.ai".to_string(),
                provider_id: "z_ai".to_string(),
                key: None,
                context_window: 1_000_000,
                max_output: 64_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::High,
                    ThinkingLevelUi::XHigh,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::High),
                reasoning_is_mandatory: false,
                reasoning_output_only: false,
                supports_fast_mode: false,
            },
        ];
        state.active_model = Some("claude-opus-5-5".to_string());
        state.thinking_level = ThinkingLevelUi::High;
        state.token_count = 24_800;

        state.providers = vec![
            ProviderStatusView {
                id: "anthropic".to_string(),
                name: "Anthropic".to_string(),
                configured: true,
                has_oauth: true,
                supports_oauth: true,
                is_local: false,
                base_url: None,
                default_base_url: None,
                context_window: None,
                has_api_key: false,
            },
            ProviderStatusView {
                id: "openai".to_string(),
                name: "OpenAI".to_string(),
                configured: true,
                has_oauth: false,
                supports_oauth: true,
                is_local: false,
                base_url: None,
                default_base_url: None,
                context_window: None,
                has_api_key: true,
            },
            ProviderStatusView {
                id: "minimax".to_string(),
                name: "MiniMax".to_string(),
                configured: true,
                has_oauth: false,
                supports_oauth: false,
                is_local: false,
                base_url: None,
                default_base_url: None,
                context_window: None,
                has_api_key: true,
            },
            ProviderStatusView {
                id: "grok".to_string(),
                name: "Grok".to_string(),
                configured: true,
                has_oauth: true,
                supports_oauth: true,
                is_local: false,
                base_url: None,
                default_base_url: None,
                context_window: None,
                has_api_key: false,
            },
            ProviderStatusView {
                id: "z_ai".to_string(),
                name: "Z.ai".to_string(),
                configured: false,
                has_oauth: false,
                supports_oauth: false,
                is_local: false,
                base_url: None,
                default_base_url: None,
                context_window: None,
                has_api_key: false,
            },
            ProviderStatusView {
                id: "openrouter".to_string(),
                name: "OpenRouter".to_string(),
                configured: false,
                has_oauth: false,
                supports_oauth: false,
                is_local: false,
                base_url: None,
                default_base_url: None,
                context_window: None,
                has_api_key: false,
            },
            ProviderStatusView {
                id: "exo".to_string(),
                name: "Exo".to_string(),
                configured: false,
                has_oauth: false,
                supports_oauth: false,
                is_local: true,
                base_url: None,
                default_base_url: Some("http://127.0.0.1:52415".to_string()),
                context_window: None,
                has_api_key: false,
            },
            ProviderStatusView {
                id: "ollama".to_string(),
                name: "Ollama".to_string(),
                configured: false,
                has_oauth: false,
                supports_oauth: false,
                is_local: true,
                base_url: None,
                default_base_url: Some("http://127.0.0.1:11434".to_string()),
                context_window: None,
                has_api_key: false,
            },
        ];
        state.skills = vec![
            SkillSummaryView {
                name: "rust-diagnostics".to_string(),
                description: "Run structured cargo checks and summarize warnings".to_string(),
                source: "global".to_string(),
                enabled: true,
            },
            SkillSummaryView {
                name: "quality-improve".to_string(),
                description: "Focused architecture and modularity review loop".to_string(),
                source: "project".to_string(),
                enabled: true,
            },
        ];
        state.memories = vec![MemorySummaryView {
            id: "mem-1".to_string(),
            memory_type: "project".to_string(),
            title: "Rune Desktop Design Tokens".to_string(),
            preview: "Graphite Brass dark clear glass (#0e0e11 @ 0.36) + Violet Pulse (#9d73ff).".to_string(),
            updated_at: "Today".to_string(),
        }];
        state.mcp_servers = vec![McpServerView {
            name: "filesystem".to_string(),
            server_type: "stdio".to_string(),
            status: "connected".to_string(),
            connected: true,
            tool_count: 6,
            error: None,
        }];
        state.git = GitStatusView {
            in_repo: true,
            branch: Some("redesign/hermes-amp".to_string()),
            files: vec![
                GitChangedFileView {
                    path: "crates/mitsuro-ui/src/view/composer.rs".to_string(),
                    status: "M".to_string(),
                    additions: 142,
                    deletions: 18,
                },
                GitChangedFileView {
                    path: "crates/mitsuro-ui/src/view/settings.rs".to_string(),
                    status: "A".to_string(),
                    additions: 210,
                    deletions: 0,
                },
            ],
        };

        state.projects = vec![
            ProjectDto {
                id: "system".to_string(),
                name: "System".to_string(),
                root_path: None,
                default_branch: None,
                settings: serde_json::json!({}),
                is_system: true,
                thread_count: 2,
                created_at: "2026-11-25T00:00:00Z".to_string(),
                updated_at: "2026-11-25T15:00:00Z".to_string(),
            },
            ProjectDto {
                id: "proj-mitsuro".to_string(),
                name: "Mitsuro".to_string(),
                root_path: Some("/workspace/Mitsuro".to_string()),
                default_branch: Some("redesign/hermes-amp".to_string()),
                settings: serde_json::json!({}),
                is_system: false,
                thread_count: 4,
                created_at: "2026-11-25T00:00:00Z".to_string(),
                updated_at: "2026-11-25T15:20:00Z".to_string(),
            },
        ];
        state.selected_project_id = Some("proj-mitsuro".to_string());
        state.active_directory = Some("/workspace/Mitsuro".to_string());
        state.expanded_folders.insert("/workspace/Mitsuro".to_string());
        state.folder_browse_current = "/workspace".to_string();
        state.folder_browse_parent = Some("/".to_string());
        state.folder_browse_entries = vec![
            BrowseDirEntry {
                name: "Mitsuro".to_string(),
                path: "/workspace/Mitsuro".to_string(),
            },
            BrowseDirEntry {
                name: "Atom-Wallet".to_string(),
                path: "/workspace/Atom-Wallet".to_string(),
            },
            BrowseDirEntry {
                name: "eddie".to_string(),
                path: "/workspace/eddie".to_string(),
            },
        ];
        state.threads = vec![
            ThreadSummary {
                id: "thread-liquid-glass".to_string(),
                title: "Rune Desktop Liquid Glass".to_string(),
                project_dir: Some("/workspace/Mitsuro".to_string()),
                working_dir: Some("/workspace/Mitsuro".to_string()),
                agent_state: if streaming {
                    "streaming".to_string()
                } else {
                    "idle".to_string()
                },
                updated_at: "Just now".to_string(),
                model: Some("claude-opus-5-5".to_string()),
                token_count: Some(24_800),
            },
            ThreadSummary {
                id: "thread-hermes-mem".to_string(),
                title: "Bounded USER.md & MEMORY.md".to_string(),
                project_dir: Some("/workspace/Mitsuro".to_string()),
                working_dir: Some("/workspace/Mitsuro".to_string()),
                agent_state: "idle".to_string(),
                updated_at: "14m ago".to_string(),
                model: Some("claude-sonnet-5-5".to_string()),
                token_count: Some(9_200),
            },
            ThreadSummary {
                id: "thread-atom-audit".to_string(),
                title: "Android UX audit".to_string(),
                project_dir: Some("/workspace/Atom-Wallet".to_string()),
                working_dir: Some("/workspace/Atom-Wallet".to_string()),
                agent_state: "idle".to_string(),
                updated_at: "2h ago".to_string(),
                model: Some("gpt-6.2-sol".to_string()),
                token_count: Some(12_400),
            },
            ThreadSummary {
                id: "thread-eddie-rune".to_string(),
                title: "Finish headless plan & Rune UI".to_string(),
                project_dir: Some("/workspace/eddie".to_string()),
                working_dir: Some("/workspace/eddie".to_string()),
                agent_state: "streaming".to_string(),
                updated_at: "5m ago".to_string(),
                model: Some("claude-opus-5-5".to_string()),
                token_count: Some(18_100),
            },
        ];
        state.active_thread_id = Some("thread-liquid-glass".to_string());
        state.turns = vec![
            ChatTurn {
                id: "t1".to_string(),
                role: TurnRole::User,
                markdown: "Move model selection, thinking level, work mode, and permission toggles into the Liquid Glass message bar, scale everything up comfortably, and add a full Settings screen.".to_string(),
                thinking: None,
                tools: Vec::new(),
                is_streaming: false,
            },
            ChatTurn {
                id: "t2".to_string(),
                role: TurnRole::Assistant,
                markdown: "## Upgraded Mitsuro Rune Workspace\n\nAll composer controls now live inside the floating Liquid Glass message bar, with comfortable desktop typography and a full **Settings** surface:\n\n- **Model & Provider Popover** right above the message bar (`GET /api/models`, `PUT /api/models/current`)\n- **Thinking Effort, Fast Mode, Build/Plan, and Supervised/YOLO** controls in the message bar footer\n- **Settings** (`Ctrl+,`) for Appearance & Scale, Server Connection, AI Provider API Keys, Skills, Memory, and MCP Servers".to_string(),
                thinking: Some("Aligned desktop layout proportions and control placement with Mitsuro's iOS/Expo ChatBar and SettingsPanel.".to_string()),
                tools: vec![
                    ToolCallView {
                        id: "call-1".to_string(),
                        name: "git".to_string(),
                        status: ToolCallStatus::Completed,
                        summary: "status: redesign/hermes-amp clean".to_string(),
                    },
                    ToolCallView {
                        id: "call-2".to_string(),
                        name: "diagnostics".to_string(),
                        status: if streaming {
                            ToolCallStatus::Running
                        } else {
                            ToolCallStatus::Completed
                        },
                        summary: if streaming {
                            "cargo check -j 4 --workspace".to_string()
                        } else {
                            "0 errors, 0 warnings".to_string()
                        },
                    },
                ],
                is_streaming: streaming,
            },
        ];
        state.tasks = vec![
            ThreadTaskDto {
                id: "task-1".to_string(),
                session_id: "thread-liquid-glass".to_string(),
                position: 0,
                title: "Move model & mode controls into message bar".to_string(),
                status: ThreadTaskStatusDto::Completed,
                notes: None,
                created_at: "2026-11-25T15:00:00Z".to_string(),
                updated_at: "2026-11-25T15:05:00Z".to_string(),
            },
            ThreadTaskDto {
                id: "task-2".to_string(),
                session_id: "thread-liquid-glass".to_string(),
                position: 1,
                title: "Add Settings view (Appearance, Providers, Skills, Memory, MCP)".to_string(),
                status: if streaming {
                    ThreadTaskStatusDto::InProgress
                } else {
                    ThreadTaskStatusDto::Completed
                },
                notes: Some("Wired to live mitsuro-server routes".to_string()),
                created_at: "2026-11-25T15:05:00Z".to_string(),
                updated_at: "2026-11-25T15:10:00Z".to_string(),
            },
        ];
        state.schedules = vec![ScheduleSummary {
            id: "sched-1".to_string(),
            name: "Nightly Repo Health Sweep".to_string(),
            prompt: "Run cargo check and report regressions".to_string(),
            status: "active".to_string(),
            next_run_at: Some("02:00".to_string()),
        }];
        state.inspector.set_open(true);
        state.is_streaming = streaming;
        state
    }
}

pub fn normalize_folder_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "/" {
        return "/".to_string();
    }
    trimmed.trim_end_matches('/').to_string()
}

pub fn folder_basename(path: &str) -> String {
    let clean = normalize_folder_path(path);
    if clean.is_empty() || clean == "/" {
        return "/".to_string();
    }
    clean
        .rsplit('/')
        .find(|seg| !seg.is_empty())
        .unwrap_or(&clean)
        .to_string()
}

#[cfg(test)]
mod thinking_parity_tests {
    use super::*;

    fn sample_model(
        levels: Vec<ThinkingLevelUi>,
        default_level: Option<ThinkingLevelUi>,
        mandatory: bool,
        output_only: bool,
    ) -> ModelOption {
        ModelOption {
            id: "test-model".to_string(),
            display_name: "Test Model".to_string(),
            provider: "Test".to_string(),
            provider_id: "test".to_string(),
            key: None,
            context_window: 256_000,
            max_output: 128_000,
            supports_thinking: true,
            supported_reasoning_levels: levels,
            default_reasoning_level: default_level,
            reasoning_is_mandatory: mandatory,
            reasoning_output_only: output_only,
            supports_fast_mode: false,
        }
    }

    #[test]
    fn optional_reasoning_prepends_off_and_prefers_model_default() {
        let grok = sample_model(
            vec![
                ThinkingLevelUi::Low,
                ThinkingLevelUi::Medium,
                ThinkingLevelUi::High,
                ThinkingLevelUi::XHigh,
            ],
            Some(ThinkingLevelUi::Medium),
            false,
            false,
        );
        assert_eq!(
            MitsuroUiState::thinking_levels_for_model(&grok),
            vec![
                ThinkingLevelUi::Off,
                ThinkingLevelUi::Low,
                ThinkingLevelUi::Medium,
                ThinkingLevelUi::High,
                ThinkingLevelUi::XHigh,
            ]
        );
        assert_eq!(
            MitsuroUiState::normalize_thinking_for_model(ThinkingLevelUi::Max, &grok),
            ThinkingLevelUi::Medium
        );
    }

    #[test]
    fn mandatory_reasoning_excludes_off_and_clamps_to_default() {
        let sol = sample_model(
            vec![
                ThinkingLevelUi::Low,
                ThinkingLevelUi::Medium,
                ThinkingLevelUi::High,
                ThinkingLevelUi::XHigh,
            ],
            Some(ThinkingLevelUi::High),
            true,
            false,
        );
        assert_eq!(
            MitsuroUiState::thinking_levels_for_model(&sol),
            vec![
                ThinkingLevelUi::Low,
                ThinkingLevelUi::Medium,
                ThinkingLevelUi::High,
                ThinkingLevelUi::XHigh,
            ]
        );
        assert_eq!(
            MitsuroUiState::normalize_thinking_for_model(ThinkingLevelUi::Off, &sol),
            ThinkingLevelUi::High
        );
    }

    #[test]
    fn output_only_reasoning_disables_explicit_effort_controls() {
        let output_only = sample_model(
            vec![ThinkingLevelUi::Medium],
            Some(ThinkingLevelUi::Medium),
            true,
            true,
        );
        assert_eq!(
            MitsuroUiState::thinking_levels_for_model(&output_only),
            vec![ThinkingLevelUi::Off]
        );
        assert_eq!(
            MitsuroUiState::normalize_thinking_for_model(ThinkingLevelUi::High, &output_only),
            ThinkingLevelUi::Off
        );
    }
}
