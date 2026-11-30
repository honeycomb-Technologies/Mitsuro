//! Platform-agnostic UI state and command contract for Mitsuro Rune frontends.
//!
//! Keeps `mitsuro-ui` completely decoupled from Tokio/reqwest so desktop, future
//! Rune mobile targets, and deterministic headless tests share the exact same state
//! machine and view tree.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mitsuro_protocol::{
    ProjectDto, QueuedInputDto, SessionDraftDto, SyncPresenceClientDto, SyncSessionSummaryDto,
    ThreadSearchHitDto, ThreadTaskDto, ThreadTaskStatusDto,
};
use rune::{Image, ImageCache, NativeSurface, TextEdit, Waker};
use rune_kit::PaneState;
use serde_json::Value;

use crate::artifacts::{
    build_artifact_html_document, collect_transcript_artifacts, ArtifactKind, ArtifactOrigin,
    ArtifactRecord, ArtifactViewMode,
};
use crate::terminal::{TerminalEmulator, TerminalViewportSnapshot};
use crate::tokens::{FontPreset, UiScale};
use crate::work_phase::{
    extract_markdown_image_refs, resolve_workspace_image_path, ChildAgentStatus, ChildAgentView,
    WorkStep,
};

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
        epoch: u64,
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
        epoch: u64,
        session_id: Option<String>,
        permission: Option<PermissionModeUi>,
        queued: bool,
        steer: bool,
        prompt: String,
    },
    UpdateDraft {
        draft_key: String,
        session_id: Option<String>,
        text: String,
        cursor_offset: Option<u32>,
    },
    CancelQueuedInput {
        session_id: String,
        input_id: String,
    },
    CancelStream {
        session_id: Option<String>,
    },
    ApproveTool {
        session_id: String,
        tool_call_id: String,
        approved: bool,
    },
    SubmitToolResult {
        epoch: u64,
        session_id: String,
        tool_call_id: String,
        result: String,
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
    ToggleSkill {
        name: String,
        enabled: bool,
    },
    RefreshGit,
    SetGitScope {
        scope: GitDiffScopeUi,
    },
    InitGitRepo,
    FetchGitRepo,
    DraftGitShipMessage,
    ShipGitChanges {
        message: Option<String>,
        mode_pr: bool,
        cleanup_worktree: bool,
    },
    CheckoutGitBranch {
        branch: String,
    },
    CreateGitWorktree {
        name: String,
    },
    RemoveGitWorktree {
        worktree_path: String,
    },
    SwitchWorkspaceDir {
        path: String,
    },
    LoadGitDiff {
        file_path: String,
    },
    RefreshArtifacts,
    LoadArtifact {
        report_id: String,
    },
    LoadArtifactFile {
        artifact_id: String,
        path: String,
    },
    PromoteArtifactToMemory {
        report_id: String,
    },
    PreviewArtifactInBrowser {
        artifact_id: String,
        title: String,
        html: String,
        workspace_path: Option<String>,
    },
    OpenMarkdownLink {
        url: String,
    },
    RunTerminalCommand {
        command: String,
    },
    CreateTerminal {
        tab_id: String,
        working_dir: Option<String>,
        cols: u16,
        rows: u16,
    },
    CloseTerminal {
        tab_id: String,
    },
    TerminalInput {
        tab_id: String,
        bytes: Vec<u8>,
    },
    TerminalResize {
        tab_id: String,
        cols: u16,
        rows: u16,
    },
    TerminalScroll {
        tab_id: String,
        delta_lines: i32,
    },
    TerminalClear {
        tab_id: String,
    },
    ReconnectTerminal {
        tab_id: String,
    },
    OpenExternalGhostty {
        working_dir: Option<String>,
    },
    RefreshProcesses,
    KillProcess {
        process_id: String,
    },
    RefreshPreview,
    BrowserNavigate {
        url: String,
        new_tab: bool,
    },
    BrowserSelectTab {
        session_id: String,
    },
    BrowserCloseTab {
        session_id: String,
    },
    BrowserBack,
    BrowserForward,
    BrowserReload,
    BrowserTakeControl {
        session_id: String,
    },
    BrowserToggleViewport {
        session_id: String,
        mode: String,
    },
    BrowserResize {
        width: u32,
        height: u32,
    },
    ArtifactResize {
        width: u32,
        height: u32,
    },
    BrowserMouseEvent {
        session_id: String,
        event_type: String,
        x_milli: i32,
        y_milli: i32,
        button: String,
        click_count: u8,
        delta_x_milli: i32,
        delta_y_milli: i32,
    },
    BrowserKeyEvent {
        session_id: String,
        event_type: String,
        key: String,
        code: String,
        text: Option<String>,
    },
    OpenNativeWebView {
        title: String,
        url: Option<String>,
        html: Option<String>,
        dark: bool,
    },
    SetRemoteAccess {
        enabled: bool,
    },
    RevealRemoteToken,
    RotateRemoteToken,
    CopyRemotePairingLink,
    RestartLocalServer,
    RefreshDevicePairing,
    CreateDevicePairingQr,
    ApproveDevicePairing {
        invitation_id: String,
    },
    CancelDevicePairing {
        invitation_id: String,
    },
    RevokePairedDevice {
        device_id: String,
    },
    /// Open a delegated child subagent's live/persisted transcript inside the workspace.
    OpenSubagent {
        child_session_id: String,
        title: String,
    },
    /// Refresh live/persisted child subagents (`GET /api/sessions/:id/children`).
    RefreshSubagents {
        session_id: String,
    },
    /// Fetch a remote workspace image via `GET /api/files/preview?path=...` for inline Markdown.
    FetchMarkdownImage {
        src: String,
        resolved_path: String,
    },
    /// Persist desktop appearance & readability preferences locally.
    SaveUiPrefs,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
    Changes,
    Artifacts,
    Terminal,
    Preview,
    Tasks,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConnectionStatus {
    #[default]
    Connecting,
    Connected {
        server_url: String,
    },
    Disconnected {
        reason: String,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitDiffScopeUi {
    #[default]
    WorkingTree,
    Branch,
}

impl GitDiffScopeUi {
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::WorkingTree => "working_tree",
            Self::Branch => "branch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranchView {
    pub name: String,
    pub is_current: bool,
    pub upstream: Option<String>,
    pub is_remote: bool,
    pub checked_out_worktree: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeView {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_current: bool,
    pub is_main: bool,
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
    pub repo_root: Option<String>,
    pub main_repo_root: Option<String>,
    pub branch: Option<String>,
    pub default_branch: Option<String>,
    pub upstream: Option<String>,
    pub has_remote: bool,
    pub is_unborn_head: bool,
    pub is_linked_worktree: bool,
    pub pr_number: Option<u64>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub total_changes: usize,
    pub scope: GitDiffScopeUi,
    pub base_ref: Option<String>,
    pub files: Vec<GitChangedFileView>,
    pub branches: Vec<GitBranchView>,
    pub worktrees: Vec<GitWorktreeView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileDiffView {
    pub path: String,
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSummaryView {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub tags: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactDetailView {
    pub id: String,
    pub title: String,
    pub content: String,
    pub summary: String,
    pub tags: Vec<String>,
    pub sources: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalEntryView {
    pub id: String,
    pub command: String,
    pub output: String,
    pub is_error: bool,
    pub running: bool,
}

/// Live PTY terminal tab backed by `libghostty-vt` (`apps/desktop/rune/src/ghostty.rs`).
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalTabView {
    pub id: String,
    pub server_id: Option<String>,
    pub label: String,
    pub working_dir: Option<String>,
    pub connected: bool,
    pub backend_label: String,
    pub exited_code: Option<i32>,
    pub error: Option<String>,
    pub viewport: TerminalViewportSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSummaryView {
    pub id: String,
    pub command: String,
    pub status: String,
    pub elapsed_secs: u64,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewPortView {
    pub port: u16,
    pub name: String,
    pub url: String,
    pub description: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTabView {
    pub id: String,
    pub url: Option<String>,
    pub title: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnRole {
    User,
    Assistant,
    Notice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NoticeTone {
    #[default]
    Neutral,
    Compaction,
    Info,
    Warning,
    Success,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CitationView {
    pub title: String,
    pub url: String,
    pub cited_text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolFamily {
    Bash,
    Read,
    Edit,
    Search,
    Agent,
    #[default]
    Generic,
}

impl ToolFamily {
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "bash" | "shell" | "terminal" => Self::Bash,
            "read" | "read_file" => Self::Read,
            "edit" | "write" | "write_file" | "str_replace" | "apply_patch" | "multiedit"
            | "multi_edit" | "patch" => Self::Edit,
            "grep" | "glob" | "search" | "list" | "list_files" | "ls" | "web_search"
            | "web_fetch" | "fetch" => Self::Search,
            "spawn_agent" | "agent" | "subagent" | "explore" | "plan" | "verify" | "build" => {
                Self::Agent
            }
            _ => Self::Generic,
        }
    }

    pub fn display_label(name: &str) -> String {
        match name.trim().to_ascii_lowercase().as_str() {
            "bash" | "shell" | "terminal" => "Bash".to_string(),
            "read" | "read_file" => "Read".to_string(),
            "write" | "write_file" => "Write".to_string(),
            "edit" | "str_replace" | "apply_patch" | "multiedit" | "multi_edit" => {
                "Edit".to_string()
            }
            "grep" | "search" => "Search".to_string(),
            "glob" | "list" | "list_files" | "ls" => "Files".to_string(),
            "web_search" => "Web Search".to_string(),
            "web_fetch" | "fetch" => "Web Fetch".to_string(),
            "spawn_agent" | "agent" | "subagent" => "Agent".to_string(),
            "diagnostics" => "Diagnostics".to_string(),
            "git" => "Git".to_string(),
            "" => "Tool".to_string(),
            other => other.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolCallStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ToolCallView {
    pub id: String,
    pub name: String,
    pub family: ToolFamily,
    pub status: ToolCallStatus,
    pub summary: String,
    pub meta: Option<String>,
    pub command: Option<String>,
    pub file_path: Option<String>,
    pub diff: Option<String>,
    pub output: Option<String>,
    pub args_preview: Option<String>,
    pub additions: Option<usize>,
    pub deletions: Option<usize>,
    pub child_session_id: Option<String>,
}

impl ToolCallView {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        status: ToolCallStatus,
        summary: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let family = ToolFamily::from_name(&name);
        Self {
            id: id.into(),
            name,
            family,
            status,
            summary: summary.into(),
            meta: None,
            command: None,
            file_path: None,
            diff: None,
            output: None,
            args_preview: None,
            additions: None,
            deletions: None,
            child_session_id: None,
        }
    }

    pub fn has_expandable_body(&self) -> bool {
        self.diff.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.output.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .command
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || self
                .args_preview
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChatTurn {
    pub id: String,
    pub role: TurnRole,
    pub markdown: String,
    pub thinking: Option<String>,
    pub tools: Vec<ToolCallView>,
    pub work_steps: Vec<WorkStep>,
    pub citations: Vec<CitationView>,
    pub notice_tone: NoticeTone,
    pub is_streaming: bool,
}

impl ChatTurn {
    pub fn user(id: impl Into<String>, markdown: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            role: TurnRole::User,
            markdown: markdown.into(),
            thinking: None,
            tools: Vec::new(),
            work_steps: Vec::new(),
            citations: Vec::new(),
            notice_tone: NoticeTone::Neutral,
            is_streaming: false,
        }
    }

    pub fn assistant(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            role: TurnRole::Assistant,
            markdown: String::new(),
            thinking: None,
            tools: Vec::new(),
            work_steps: Vec::new(),
            citations: Vec::new(),
            notice_tone: NoticeTone::Neutral,
            is_streaming: false,
        }
    }

    pub fn notice(id: impl Into<String>, label: impl Into<String>, tone: NoticeTone) -> Self {
        Self {
            id: id.into(),
            role: TurnRole::Notice,
            markdown: label.into(),
            thinking: None,
            tools: Vec::new(),
            work_steps: Vec::new(),
            citations: Vec::new(),
            notice_tone: tone,
            is_streaming: false,
        }
    }
}

/// Active drill-down view inspecting a delegated child subagent's live or persisted transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentInspectView {
    pub child_session_id: String,
    pub title: String,
    pub status: ChildAgentStatus,
    pub mode: String,
    pub model: String,
    pub tool_calls: usize,
    pub tokens_used: usize,
    pub loading: bool,
    pub turns: Vec<ChatTurn>,
}

/// Active fullscreen image lightbox overlay opened by clicking an inline Markdown visualization.
#[derive(Clone, Debug)]
pub struct LightboxImageView {
    pub src: String,
    pub alt: String,
    pub image: Image,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApprovalView {
    pub session_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub summary: String,
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionOptionUi {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionItemUi {
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOptionUi>,
    pub multi_select: bool,
    pub selected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanTaskPreviewUi {
    pub description: String,
    pub completed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingInteractionUi {
    ToolApproval(PendingApprovalView),
    AskUserQuestion {
        session_id: String,
        tool_call_id: String,
        questions: Vec<QuestionItemUi>,
    },
    PlanConfirm {
        session_id: String,
        tool_call_id: String,
        title: String,
        task_count: usize,
        tasks: Vec<PlanTaskPreviewUi>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryNoticeView {
    pub headline: String,
    pub detail: String,
    pub resumable_objective: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerAccessView {
    pub local_url: String,
    pub remote_access_enabled: bool,
    pub remote_access_token_available: bool,
    pub revealed_token: Option<String>,
    pub remote_launch_url: Option<String>,
    pub tailscale_status: String,
    pub tailscale_url: Option<String>,
    pub tailscale_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerRuntimeView {
    pub version: Option<String>,
    pub pid: Option<u32>,
    pub active_agent_streams: usize,
    pub update_available_local: bool,
    pub desktop_version: String,
    pub restarting: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DevicePairingView {
    pub active_invitation: Option<mitsuro_protocol::PairingInvitationDto>,
    pub active_qr: Option<mitsuro_protocol::QrMatrix>,
    pub active_pair_uri: Option<String>,
    pub pending: Vec<mitsuro_protocol::PendingDeviceDto>,
    pub devices: Vec<mitsuro_protocol::PairedDeviceDto>,
    pub loading: bool,
    pub error: Option<String>,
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
    pub pending_interaction: Option<PendingInteractionUi>,
    pub ask_user_custom_inputs: BTreeMap<usize, TextEdit>,
    pub recovery_notice: Option<RecoveryNoticeView>,
    pub git: GitStatusView,
    pub git_scope: GitDiffScopeUi,
    pub git_ship_open: bool,
    pub git_ship_message: TextEdit,
    pub git_ship_mode_pr: bool,
    pub git_ship_drafting: bool,
    pub git_ship_busy: bool,
    pub git_switcher_open: bool,
    pub git_new_worktree_input: TextEdit,
    pub git_busy: bool,
    pub git_notice: Option<String>,
    pub git_error: Option<String>,
    pub selected_diff_file: Option<String>,
    pub git_file_diffs: BTreeMap<String, GitFileDiffView>,
    pub loading_diff_file: Option<String>,
    pub artifacts: Vec<ArtifactSummaryView>,
    pub active_artifact: Option<ArtifactDetailView>,
    pub active_artifact_record: Option<ArtifactRecord>,
    pub artifact_view_mode: ArtifactViewMode,
    pub artifact_preview_surface: NativeSurface,
    pub artifact_preview_session_id: Option<String>,
    pub artifact_preview_has_frame: bool,
    pub artifact_preview_loading: bool,
    pub artifact_preview_error: Option<String>,
    pub artifact_preview_device_size: (f32, f32),
    pub artifact_preview_layout_rect: [f32; 4],
    pub artifact_cache: BTreeMap<String, String>,
    pub terminal_entries: Vec<TerminalEntryView>,
    pub terminal_input: TextEdit,
    pub terminal_tabs: Vec<TerminalTabView>,
    pub active_terminal_tab: Option<String>,
    pub terminal_focused: bool,
    pub terminal_last_grid: (u16, u16),
    pub processes: Vec<ProcessSummaryView>,
    pub preview_ports: Vec<PreviewPortView>,
    pub browser_tabs: Vec<BrowserTabView>,
    pub active_browser_tab: Option<String>,
    pub browser_surface: NativeSurface,
    pub browser_backend_label: String,
    pub browser_connected: bool,
    pub browser_has_frame: bool,
    pub browser_has_control: bool,
    pub browser_viewport_mode: String,
    pub browser_device_size: (f32, f32),
    pub browser_layout_rect: [f32; 4],
    pub browser_error: Option<String>,
    pub browser_busy: bool,
    pub browser_focused: bool,
    pub native_webview_open: bool,
    pub preview_url_input: TextEdit,
    pub inspector_wide: bool,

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
    pub server_access: Option<ServerAccessView>,
    pub server_runtime: ServerRuntimeView,
    pub device_pairing: DevicePairingView,
    pub settings_notice: Option<String>,

    // Sidebar inline project add form
    pub adding_project: bool,
    pub new_project_name: TextEdit,
    pub new_project_path: TextEdit,

    // Composer, search, panes & appearance
    pub composer: TextEdit,
    pub epoch: u64,
    drafts: BTreeMap<String, TextEdit>,
    last_emitted_composer_text: String,
    pub active_draft_revision: u64,
    pub remote_typist: Option<String>,
    pub active_viewers: Vec<SyncPresenceClientDto>,
    pending_submit: bool,
    permission_override: Option<PermissionModeUi>,
    pub search_input: TextEdit,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    pub compact_drawer_open: bool,
    pub dark_override: Option<bool>,
    pub ui_scale: UiScale,
    pub font_preset: FontPreset,
    /// Keyboard zoom offset (`Ctrl+=` / `Ctrl+-` / `Ctrl+0`), clamped to `-4..=+6` (6% per step).
    pub zoom_steps: i8,
    pub liquid_glass_enabled: bool,
    pub tool_visibility: ToolVisibilityMode,
    pub follow_up_mode: FollowUpMode,
    /// Authoritative parent-scoped delegated child subagents (`GET /api/sessions/:id/children`).
    pub child_agents: Vec<ChildAgentView>,
    pub subagent_dock_expanded: bool,
    pub subagent_archive_expanded: bool,
    /// Optional drill-down transcript view for an inspected delegated child subagent.
    pub active_subagent: Option<SubagentInspectView>,
    /// Phase / turn IDs whose Amp work phase accordion is explicitly toggled.
    pub toggled_activity_turns: BTreeSet<String>,
    /// Individual reasoning block IDs explicitly expanded inside a work phase.
    pub expanded_thought_ids: BTreeSet<String>,
    /// Individual tool call IDs explicitly expanded inside an activity accordion.
    pub expanded_tool_ids: BTreeSet<String>,
    /// Off-thread Rune image cache for inline workspace visualizations (`sandbox:/...`, GIF, PNG, SVG).
    pub image_cache: Option<Arc<ImageCache>>,
    pub markdown_images: BTreeMap<String, Image>,
    pub markdown_images_requested: BTreeSet<String>,
    pub lightbox_image: Option<LightboxImageView>,
    /// Whether the transcript scroll viewport is currently pinned at the bottom.
    pub transcript_at_bottom: bool,
    /// Turn ID most recently copied via the quiet Copy action.
    pub copied_turn_id: Option<String>,
    /// Active sidebar thread context menu `(thread_id, window_point)`.
    pub thread_context_menu: Option<(String, rune::PointerPress)>,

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
            inspector_tab: InspectorTab::Changes,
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
            pending_interaction: None,
            ask_user_custom_inputs: BTreeMap::new(),
            recovery_notice: None,
            git: GitStatusView::default(),
            git_scope: GitDiffScopeUi::WorkingTree,
            git_ship_open: false,
            git_ship_message: TextEdit::new(""),
            git_ship_mode_pr: false,
            git_ship_drafting: false,
            git_ship_busy: false,
            git_switcher_open: false,
            git_new_worktree_input: TextEdit::new(""),
            git_busy: false,
            git_notice: None,
            git_error: None,
            selected_diff_file: None,
            git_file_diffs: BTreeMap::new(),
            loading_diff_file: None,
            artifacts: Vec::new(),
            active_artifact: None,
            active_artifact_record: None,
            artifact_view_mode: ArtifactViewMode::Preview,
            artifact_preview_surface: NativeSurface::new(),
            artifact_preview_session_id: None,
            artifact_preview_has_frame: false,
            artifact_preview_loading: false,
            artifact_preview_error: None,
            artifact_preview_device_size: (960.0, 720.0),
            artifact_preview_layout_rect: [0.0, 0.0, 520.0, 640.0],
            artifact_cache: BTreeMap::new(),
            terminal_entries: Vec::new(),
            terminal_input: TextEdit::new(""),
            terminal_tabs: Vec::new(),
            active_terminal_tab: None,
            terminal_focused: false,
            terminal_last_grid: (80, 24),
            processes: Vec::new(),
            preview_ports: Vec::new(),
            browser_tabs: Vec::new(),
            active_browser_tab: None,
            browser_surface: NativeSurface::new(),
            browser_backend_label: "Atlas".to_string(),
            browser_connected: false,
            browser_has_frame: false,
            browser_has_control: false,
            browser_viewport_mode: "desktop".to_string(),
            browser_device_size: (1280.0, 800.0),
            browser_layout_rect: [0.0, 0.0, 400.0, 600.0],
            browser_error: None,
            browser_busy: false,
            browser_focused: false,
            native_webview_open: false,
            preview_url_input: TextEdit::new("http://127.0.0.1:5173"),
            inspector_wide: false,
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
            server_access: None,
            server_runtime: ServerRuntimeView {
                desktop_version: env!("CARGO_PKG_VERSION").to_string(),
                ..ServerRuntimeView::default()
            },
            device_pairing: DevicePairingView::default(),
            settings_notice: None,
            adding_project: false,
            new_project_name: TextEdit::new(""),
            new_project_path: TextEdit::new(""),
            composer: TextEdit::new(""),
            epoch: 0,
            drafts: BTreeMap::new(),
            last_emitted_composer_text: String::new(),
            active_draft_revision: 0,
            remote_typist: None,
            active_viewers: Vec::new(),
            pending_submit: false,
            permission_override: None,
            search_input: TextEdit::new(""),
            sidebar: PaneState::new(268.0).range(200.0, 440.0),
            inspector: PaneState::new(420.0).range(300.0, 920.0).collapsed(),
            compact_drawer_open: false,
            dark_override: None,
            ui_scale: UiScale::Auto,
            font_preset: FontPreset::InterMono,
            zoom_steps: 0,
            liquid_glass_enabled: false,
            tool_visibility: ToolVisibilityMode::Compact,
            follow_up_mode: FollowUpMode::Queue,
            child_agents: Vec::new(),
            subagent_dock_expanded: false,
            subagent_archive_expanded: false,
            active_subagent: None,
            toggled_activity_turns: BTreeSet::new(),
            expanded_thought_ids: BTreeSet::new(),
            expanded_tool_ids: BTreeSet::new(),
            image_cache: None,
            markdown_images: BTreeMap::new(),
            markdown_images_requested: BTreeSet::new(),
            lightbox_image: None,
            transcript_at_bottom: true,
            copied_turn_id: None,
            thread_context_menu: None,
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
        if let UiCommand::SetPermissionMode { mode } = cmd {
            self.permission_override = Some(mode);
        }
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

    /// Whether an individual tool call's rich detail panel is expanded.
    pub fn is_tool_expanded(&self, tool_id: &str) -> bool {
        self.expanded_tool_ids.contains(tool_id)
    }

    /// Toggle expansion of an individual tool call detail panel.
    pub fn toggle_tool(&mut self, tool_id: &str) {
        if !self.expanded_tool_ids.remove(tool_id) {
            self.expanded_tool_ids.insert(tool_id.to_string());
        }
    }

    /// Whether an individual reasoning body inside a work phase is expanded.
    pub fn is_thought_expanded(&self, thought_id: &str) -> bool {
        self.expanded_thought_ids.contains(thought_id)
    }

    /// Toggle expansion of an individual reasoning body inside a work phase.
    pub fn toggle_thought(&mut self, thought_id: &str) {
        if !self.expanded_thought_ids.remove(thought_id) {
            self.expanded_thought_ids.insert(thought_id.to_string());
        }
    }

    /// Initialize the off-thread Rune `ImageCache` once during `AppSpec::setup`.
    pub fn init_image_cache(&mut self, waker: Waker) {
        if self.image_cache.is_none() {
            self.image_cache = Some(Arc::new(ImageCache::new(waker)));
        }
        self.sync_markdown_images_for_turns();
    }

    /// Pure render-time lookup of a decoded inline Markdown image.
    pub fn lookup_markdown_image(&self, src: &str) -> Option<Image> {
        self.markdown_images.get(src).cloned()
    }

    /// Scan current transcript turns (and any open subagent transcript) for Markdown image refs
    /// and kick off off-thread decoding (local file) or remote server fetch (never during `view()`).
    pub fn sync_markdown_images_for_turns(&mut self) {
        let mut refs = Vec::new();
        for turn in &self.turns {
            if turn.role == TurnRole::Assistant && turn.markdown.contains("![") {
                refs.extend(extract_markdown_image_refs(&turn.markdown));
            }
        }
        if let Some(ref sub) = self.active_subagent {
            for turn in &sub.turns {
                if turn.role == TurnRole::Assistant && turn.markdown.contains("![") {
                    refs.extend(extract_markdown_image_refs(&turn.markdown));
                }
            }
        }
        let working_dir = self.active_directory.clone();
        for img_ref in refs {
            if self.markdown_images.contains_key(&img_ref.src)
                || self.markdown_images_requested.contains(&img_ref.src)
            {
                continue;
            }
            let Some(resolved) = resolve_workspace_image_path(&img_ref.src, working_dir.as_deref())
            else {
                continue;
            };
            self.markdown_images_requested.insert(img_ref.src.clone());
            let path = std::path::Path::new(&resolved);
            if path.is_file() {
                if let Some(ref cache) = self.image_cache {
                    let img = cache.file(path, 760.0, 2.0);
                    self.markdown_images.insert(img_ref.src, img);
                    continue;
                }
            }
            self.emit(UiCommand::FetchMarkdownImage {
                src: img_ref.src,
                resolved_path: resolved,
            });
        }
    }

    /// Store fetched workspace image bytes (from remote Honey `/api/files/preview`) into `ImageCache`.
    pub fn store_markdown_image_bytes(&mut self, src: String, bytes: Vec<u8>, content_type: &str) {
        if let Some(ref cache) = self.image_cache {
            let img = cache.load_mime(bytes, content_type, 760.0, 2.0);
            self.markdown_images.insert(src, img);
        }
    }

    /// Decode fetched image bytes and open Desktop's native full-screen lightbox directly.
    pub fn open_image_lightbox_bytes(
        &mut self,
        src: String,
        alt: String,
        bytes: Vec<u8>,
        content_type: &str,
    ) {
        if let Some(ref cache) = self.image_cache {
            let img = cache.load_mime(bytes, content_type, 1600.0, 2.0);
            self.markdown_images.insert(src.clone(), img.clone());
            self.lightbox_image = Some(LightboxImageView {
                src,
                alt,
                image: img,
            });
        }
    }

    /// Adjust keyboard zoom (`Ctrl+=` / `Ctrl+-`) and persist preferences.
    pub fn adjust_zoom(&mut self, delta: i8) {
        let next = self.zoom_steps.saturating_add(delta).clamp(-4, 6);
        if next != self.zoom_steps {
            self.zoom_steps = next;
            self.emit(UiCommand::SaveUiPrefs);
        }
    }

    /// Reset keyboard zoom (`Ctrl+0`) back to baseline and persist preferences.
    pub fn reset_zoom(&mut self) {
        if self.zoom_steps != 0 {
            self.zoom_steps = 0;
            self.emit(UiCommand::SaveUiPrefs);
        }
    }

    /// Open a delegated child subagent transcript inside the workspace.
    pub fn open_subagent(&mut self, child_session_id: String, title: String) {
        if self.active_thread_id.as_deref() == Some(child_session_id.as_str()) {
            return;
        }
        let existing_meta = self
            .child_agents
            .iter()
            .find(|c| c.child_session_id == child_session_id);
        self.active_subagent = Some(SubagentInspectView {
            child_session_id: child_session_id.clone(),
            title: title.clone(),
            status: existing_meta
                .map(|m| m.status)
                .unwrap_or(ChildAgentStatus::Completed),
            mode: existing_meta
                .map(|m| m.mode.clone())
                .unwrap_or_else(|| "write".to_string()),
            model: existing_meta
                .map(|m| m.model.clone())
                .unwrap_or_else(|| "inherit".to_string()),
            tool_calls: existing_meta.map(|m| m.tool_calls).unwrap_or(0),
            tokens_used: existing_meta.map(|m| m.tokens_used).unwrap_or(0),
            loading: true,
            turns: Vec::new(),
        });
        self.subagent_dock_expanded = false;
        self.subagent_archive_expanded = false;
        self.emit(UiCommand::OpenSubagent {
            child_session_id,
            title,
        });
    }

    /// Return from an inspected subagent transcript back to the main parent thread.
    pub fn close_subagent(&mut self) {
        self.active_subagent = None;
    }

    /// Upsert a live child subagent snapshot (from SSE `agent_background_started`/`completed`).
    pub fn upsert_child_agent(&mut self, child: ChildAgentView) {
        if self.active_thread_id.as_deref() == Some(child.child_session_id.as_str()) {
            return;
        }
        if let Some(existing) = self
            .child_agents
            .iter_mut()
            .find(|c| c.child_session_id == child.child_session_id)
        {
            *existing = child.clone();
        } else {
            self.child_agents.insert(0, child.clone());
        }
        if let Some(ref mut open) = self.active_subagent {
            if open.child_session_id == child.child_session_id {
                open.status = child.status;
                open.tool_calls = open.tool_calls.max(child.tool_calls);
                open.tokens_used = open.tokens_used.max(child.tokens_used);
            }
        }
    }

    /// Open the right workbench panel on a specific tab and trigger fresh data loading.
    pub fn open_workbench_tab(&mut self, tab: InspectorTab) {
        self.inspector_tab = tab;
        self.inspector.set_open(true);
        match tab {
            InspectorTab::Changes => {
                self.git_file_diffs.clear();
                self.emit(UiCommand::RefreshGit);
            }
            InspectorTab::Artifacts => self.emit(UiCommand::RefreshArtifacts),
            InspectorTab::Terminal => {
                if self.terminal_tabs.is_empty() {
                    self.create_terminal_tab();
                }
                self.emit(UiCommand::RefreshProcesses);
            }
            InspectorTab::Preview => {
                if !self.browser_has_frame {
                    self.browser_busy = true;
                }
                self.emit(UiCommand::RefreshPreview);
            }
            InspectorTab::Tasks => {}
        }
    }

    /// Toggle the right workbench between standard (`420px`) and wide artifact/browser/terminal split (`580px`).
    pub fn toggle_inspector_width(&mut self) {
        self.inspector_wide = !self.inspector_wide;
        let target = if self.inspector_wide { 580.0 } else { 420.0 };
        self.inspector.set_width(target);
        self.inspector.set_open(true);
    }

    /// Create a new live `libghostty-vt` PTY terminal tab (up to 4 concurrent tabs).
    pub fn create_terminal_tab(&mut self) {
        if self.terminal_tabs.len() >= 4 {
            if let Some(last) = self.terminal_tabs.last() {
                self.active_terminal_tab = Some(last.id.clone());
            }
            return;
        }
        let next_num = self.terminal_tabs.len() + 1;
        let tab_id = format!("pty-{}", next_num + (self.epoch as usize) * 10);
        let (cols, rows) = self.terminal_last_grid;
        let working_dir = self.active_directory.clone();
        self.terminal_tabs.push(TerminalTabView {
            id: tab_id.clone(),
            server_id: None,
            label: format!("Terminal {next_num}"),
            working_dir: working_dir.clone(),
            connected: false,
            backend_label: "libghostty-vt".to_string(),
            exited_code: None,
            error: None,
            viewport: TerminalViewportSnapshot {
                cols,
                rows,
                ..TerminalViewportSnapshot::default()
            },
        });
        self.active_terminal_tab = Some(tab_id.clone());
        self.emit(UiCommand::CreateTerminal {
            tab_id,
            working_dir,
            cols,
            rows,
        });
    }

    /// Close a terminal tab and request PTY teardown on the host.
    pub fn close_terminal_tab(&mut self, tab_id: &str) {
        let idx = self.terminal_tabs.iter().position(|t| t.id == tab_id);
        self.terminal_tabs.retain(|t| t.id != tab_id);
        if self.active_terminal_tab.as_deref() == Some(tab_id) {
            self.active_terminal_tab = idx
                .and_then(|i| {
                    self.terminal_tabs
                        .get(i.saturating_sub(1))
                        .or_else(|| self.terminal_tabs.first())
                })
                .map(|t| t.id.clone());
        }
        self.emit(UiCommand::CloseTerminal {
            tab_id: tab_id.to_string(),
        });
    }

    /// Currently active PTY terminal tab, if any.
    pub fn active_terminal(&self) -> Option<&TerminalTabView> {
        let id = self.active_terminal_tab.as_deref()?;
        self.terminal_tabs
            .iter()
            .find(|t| t.id == id)
            .or_else(|| self.terminal_tabs.first())
    }

    /// Fast, allocation-free count of artifacts for the right workbench tab badge.
    pub fn artifact_count(&self) -> usize {
        let mut count = self.artifacts.len();
        for turn in &self.turns {
            if turn.role != TurnRole::Assistant {
                continue;
            }
            if turn.markdown.contains("<artifact") {
                count += turn.markdown.matches("<artifact").count();
            } else if turn.markdown.contains("```") {
                for lang in ["```html", "```svg", "```mermaid", "```jsx", "```tsx"] {
                    count += turn.markdown.matches(lang).count();
                }
            }
            for tool in &turn.tools {
                if matches!(
                    tool.name.as_str(),
                    "write" | "write_file" | "create_file" | "edit" | "str_replace"
                ) && tool
                    .file_path
                    .as_deref()
                    .is_some_and(|p| crate::artifacts::ArtifactKind::from_extension(p).is_some())
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// Unified list of loadable artifacts from conversation turns, agent-written files, and server reports.
    pub fn all_artifacts(&self) -> Vec<ArtifactRecord> {
        let mut out = collect_transcript_artifacts(&self.turns);
        for item in &mut out {
            if item.content.is_none() {
                if let Some(cached) = self.artifact_cache.get(&item.id) {
                    item.content = Some(cached.clone());
                }
            }
        }
        for rep in &self.artifacts {
            let id = format!("report-{}", rep.id);
            let cached = self.artifact_cache.get(&id).cloned().or_else(|| {
                self.active_artifact
                    .as_ref()
                    .filter(|d| d.id == rep.id)
                    .map(|d| d.content.clone())
            });
            out.push(ArtifactRecord {
                id,
                title: rep.title.clone(),
                summary: rep.summary.clone(),
                kind: ArtifactKind::Markdown,
                language: "markdown".to_string(),
                content: cached,
                tags: rep.tags.clone(),
                sources: Vec::new(),
                created_at: rep.created_at.clone(),
                file_path: None,
                origin: ArtifactOrigin::ServerReport {
                    report_id: rep.id.clone(),
                },
                loading: false,
            });
        }
        out
    }

    /// Open any artifact (conversation HTML/SVG/Mermaid/React, workspace file, or server report)
    /// into the right workbench Artifact Viewer, loading remote content and live WebView preview as needed.
    pub fn open_artifact(&mut self, mut record: ArtifactRecord) {
        if matches!(record.kind, ArtifactKind::Image | ArtifactKind::Binary) {
            if let Some(path) = record.file_path.clone() {
                self.open_markdown_link(&path);
                return;
            }
        }
        let is_media_browser_kind = matches!(record.kind, ArtifactKind::Pdf | ArtifactKind::Video);
        if record.content.is_none() && !is_media_browser_kind {
            if let Some(cached) = self.artifact_cache.get(&record.id) {
                record.content = Some(cached.clone());
            }
        }
        let needs_load = record.content.is_none() && !is_media_browser_kind;
        if needs_load {
            record.loading = true;
        }
        let default_mode = if record.kind.supports_inline_preview() {
            ArtifactViewMode::Preview
        } else {
            ArtifactViewMode::Code
        };
        self.artifact_view_mode = default_mode;
        self.artifact_preview_error = None;
        self.inspector_tab = InspectorTab::Artifacts;
        self.inspector.set_open(true);
        if !self.inspector_wide
            && matches!(
                record.kind,
                ArtifactKind::Html
                    | ArtifactKind::Pdf
                    | ArtifactKind::Video
                    | ArtifactKind::Svg
                    | ArtifactKind::React
            )
        {
            self.inspector_wide = true;
            self.inspector.set_width(540.0);
            self.inspector.set_open(true);
        }

        let origin = record.origin.clone();
        let art_id = record.id.clone();
        let art_title = record.title.clone();
        let art_kind = record.kind;
        let art_workspace_path = record.file_path.clone();
        let dark = self.dark_override.unwrap_or(true);
        let maybe_html = if is_media_browser_kind {
            Some(String::new())
        } else {
            (!needs_load
                && matches!(
                    art_kind,
                    ArtifactKind::Html | ArtifactKind::Svg | ArtifactKind::React
                ))
            .then(|| build_artifact_html_document(&record, dark))
        };

        self.active_artifact_record = Some(record);

        if needs_load {
            match origin {
                ArtifactOrigin::ServerReport { report_id } => {
                    self.emit(UiCommand::LoadArtifact { report_id });
                }
                ArtifactOrigin::WorkspaceFile { path } => {
                    self.emit(UiCommand::LoadArtifactFile {
                        artifact_id: art_id,
                        path,
                    });
                }
                ArtifactOrigin::ConversationTurn { .. } => {}
            }
        } else if let Some(html) = maybe_html {
            self.artifact_preview_loading = true;
            self.artifact_preview_has_frame = false;
            self.emit(UiCommand::PreviewArtifactInBrowser {
                artifact_id: art_id,
                title: art_title,
                html,
                workspace_path: art_workspace_path,
            });
        }
    }

    /// Handle a clicked link inside an assistant Markdown message (workspace PDF,
    /// multi-file HTML gallery, image lightbox, binary download, code file, or web URL).
    pub fn open_markdown_link(&mut self, url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        self.emit(UiCommand::OpenMarkdownLink {
            url: trimmed.to_string(),
        });
    }

    /// Pop out an artifact into a real native OS WebView window (WebKitGTK).
    pub fn open_artifact_in_webview(&mut self, record: &ArtifactRecord) {
        let dark = self.dark_override.unwrap_or(true);
        let html = build_artifact_html_document(record, dark);
        let workspace_url = matches!(
            record.kind,
            ArtifactKind::Html | ArtifactKind::Pdf | ArtifactKind::Video
        )
        .then(|| record.file_path.as_ref())
        .flatten()
        .map(|p| format!("workspace-file://{p}"));
        self.native_webview_open = true;
        self.emit(UiCommand::OpenNativeWebView {
            title: format!("{} — Mitsuro Artifact", record.title),
            url: workspace_url,
            html: Some(html),
            dark,
        });
    }

    /// Open a URL in a real native OS WebView window (WebKitGTK).
    pub fn open_url_in_webview(&mut self, url: String) {
        let dark = self.dark_override.unwrap_or(true);
        self.native_webview_open = true;
        self.emit(UiCommand::OpenNativeWebView {
            title: format!("{url} — Mitsuro WebView"),
            url: Some(url),
            html: None,
            dark,
        });
    }

    /// Navigate the embedded Atlas browser viewport to the URL in `preview_url_input`.
    pub fn submit_preview_url(&mut self, new_tab: bool) {
        let raw = self.preview_url_input.text.trim().to_string();
        if raw.is_empty() {
            return;
        }
        let url = if raw.starts_with("http://") || raw.starts_with("https://") {
            raw
        } else if raw.starts_with(':') {
            format!("http://127.0.0.1{raw}")
        } else if raw.starts_with("localhost") || raw.starts_with("127.0.0.1") {
            format!("http://{raw}")
        } else {
            format!("https://{raw}")
        };
        self.preview_url_input = TextEdit::new(url.clone());
        self.browser_busy = true;
        self.browser_error = None;
        self.emit(UiCommand::BrowserNavigate { url, new_tab });
    }

    /// Select a changed file in the Diff Viewer and request its patch if not yet cached.
    pub fn select_diff_file(&mut self, file_path: &str) {
        self.selected_diff_file = Some(file_path.to_string());
        if !self.git_file_diffs.contains_key(file_path) {
            self.loading_diff_file = Some(file_path.to_string());
            self.emit(UiCommand::LoadGitDiff {
                file_path: file_path.to_string(),
            });
        }
    }

    /// Switch git diff scope (`WorkingTree` vs `Branch`) and reload changes & diffs.
    pub fn set_git_scope(&mut self, scope: GitDiffScopeUi) {
        if self.git_scope == scope {
            return;
        }
        self.git_scope = scope;
        self.git.scope = scope;
        self.git_file_diffs.clear();
        self.selected_diff_file = None;
        self.loading_diff_file = None;
        self.emit(UiCommand::SetGitScope { scope });
    }

    /// Open or close the inline Amp-style Ship composer, auto-drafting a commit message on open.
    pub fn toggle_git_ship(&mut self) {
        self.git_error = None;
        self.git_ship_open = !self.git_ship_open;
        if self.git_ship_open
            && self.git_ship_message.text.trim().is_empty()
            && self.git.total_changes > 0
            && !self.git_ship_drafting
        {
            self.git_ship_drafting = true;
            self.emit(UiCommand::DraftGitShipMessage);
        }
    }

    /// Submit a Ship request using the current commit message & mode.
    pub fn submit_git_ship(&mut self) {
        if self.git_ship_busy {
            return;
        }
        let message = self.git_ship_message.text.trim().to_string();
        let mode_pr = self.git_ship_mode_pr;
        let cleanup_worktree = !mode_pr && self.git.is_linked_worktree;
        self.git_ship_busy = true;
        self.git_error = None;
        self.git_notice = None;
        self.emit(UiCommand::ShipGitChanges {
            message: (!message.is_empty()).then_some(message),
            mode_pr,
            cleanup_worktree,
        });
    }

    /// Create a new isolated linked worktree from `git_new_worktree_input`.
    pub fn submit_new_worktree(&mut self) {
        if self.git_busy {
            return;
        }
        let name = self.git_new_worktree_input.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.git_busy = true;
        self.git_error = None;
        self.git_notice = None;
        self.emit(UiCommand::CreateGitWorktree { name });
    }

    /// Execute the current workspace terminal command input.
    pub fn submit_terminal_command(&mut self) {
        let cmd = self.terminal_input.text.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        self.terminal_input = TextEdit::new("");
        let id = format!("term-{}", self.terminal_entries.len() + 1);
        self.terminal_entries.push(TerminalEntryView {
            id,
            command: cmd.clone(),
            output: String::new(),
            is_error: false,
            running: true,
        });
        self.emit(UiCommand::RunTerminalCommand { command: cmd });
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
            if let Some(found) = self.models.iter().find(|m| m.key.as_ref() == Some(key)) {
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
                p.id.eq_ignore_ascii_case(provider_id) || p.name.eq_ignore_ascii_case(provider_name)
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
                    let hay =
                        format!("{} {} {}", m.display_name, m.id, m.provider).to_ascii_lowercase();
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

    pub fn if_current(&mut self, epoch: u64, f: impl FnOnce(&mut Self)) {
        if self.epoch == epoch {
            f(self);
        }
    }

    pub fn select_context(&mut self, id: Option<String>) {
        self.epoch += 1;
        self.pending_submit = false;
        let previous = std::mem::replace(&mut self.composer, TextEdit::new(""));
        if let Some(old) = self.active_thread_id.take() {
            if !previous.text.is_empty() {
                self.drafts.insert(old, previous);
            }
        } else if id.is_none() {
            self.composer = previous;
        }
        if let Some(draft) = id.as_ref().and_then(|id| self.drafts.remove(id)) {
            self.composer = draft;
        }
        self.active_thread_id = id;
        self.last_emitted_composer_text = self.composer.text.clone();
        self.active_draft_revision = 0;
        self.remote_typist = None;
        self.active_viewers.clear();
        self.permission_override = None;
        self.permission_mode = PermissionModeUi::Supervised;
        self.is_streaming = false;
        self.pending_interaction = None;
        self.ask_user_custom_inputs.clear();
        self.recovery_notice = None;
        self.status_banner = None;
        self.turns.clear();
        self.tasks.clear();
        self.queued_inputs.clear();
        self.token_count = 0;
        self.toggled_activity_turns.clear();
        self.expanded_thought_ids.clear();
        self.expanded_tool_ids.clear();
        self.child_agents.clear();
        self.subagent_dock_expanded = false;
        self.subagent_archive_expanded = false;
        self.active_subagent = None;
        self.lightbox_image = None;
        self.transcript_at_bottom = true;
        self.copied_turn_id = None;
        self.thread_context_menu = None;
    }

    /// Canonical live draft key for the active conversation or new-thread directory scope.
    pub fn active_draft_key(&self) -> String {
        draft_key_for_context(
            self.active_thread_id.as_deref(),
            self.active_directory.as_deref(),
        )
    }

    /// Emit an outbound live draft update whenever the local user edits `self.composer`.
    pub fn sync_local_composer_draft(&mut self) {
        if self.composer.text == self.last_emitted_composer_text {
            return;
        }
        let text = self.composer.text.clone();
        self.last_emitted_composer_text = text.clone();
        self.remote_typist = None;
        let draft_key = self.active_draft_key();
        let session_id = self.active_thread_id.clone();
        let cursor_offset = Some(self.composer.focus as u32);
        self.emit(UiCommand::UpdateDraft {
            draft_key,
            session_id,
            text,
            cursor_offset,
        });
    }

    /// Apply a remote live draft frame received from `/ws/sync` without echoing back.
    pub fn apply_remote_draft(&mut self, draft: &SessionDraftDto) {
        if draft.draft_key != self.active_draft_key() {
            return;
        }
        if draft.revision > 0 && draft.revision < self.active_draft_revision {
            return;
        }
        self.active_draft_revision = draft.revision;
        let was_focused = self.composer.focused;
        let mut next = TextEdit::new(&draft.text);
        next.focused = was_focused;
        if let Some(offset) = draft.cursor_offset {
            let mut clamped = (offset as usize).min(next.text.len());
            while clamped > 0 && !next.text.is_char_boundary(clamped) {
                clamped -= 1;
            }
            next.focus = clamped;
            next.anchor = clamped;
        }
        self.composer = next;
        self.last_emitted_composer_text = draft.text.clone();
        if draft.text.is_empty() {
            self.remote_typist = None;
        } else if let Some(ref surface) = draft.updated_by_surface {
            self.remote_typist = Some(friendly_surface_label(surface));
        }
    }

    /// Update live viewer/typing presence for the active conversation.
    pub fn apply_presence_update(
        &mut self,
        clients: Vec<SyncPresenceClientDto>,
        own_client_id: &str,
    ) {
        let typist = clients
            .iter()
            .find(|c| c.client_id != own_client_id && c.typing)
            .map(|c| friendly_surface_label(&c.surface));
        self.active_viewers = clients;
        self.remote_typist = typist;
    }

    /// Append a user message submitted from another surface in real time (deduplicated).
    pub fn push_remote_user_message(&mut self, markdown: String) {
        let trimmed = markdown.trim();
        if trimmed.is_empty() {
            return;
        }
        let duplicate = self
            .turns
            .iter()
            .rev()
            .take(2)
            .any(|t| t.role == TurnRole::User && t.markdown.trim() == trimmed);
        if duplicate {
            return;
        }
        if let Some(last) = self.turns.last_mut() {
            last.is_streaming = false;
        }
        let next_idx = self.turns.len() + 1;
        self.turns
            .push(ChatTurn::user(format!("sync-user-{next_idx}"), markdown));
        let mut assistant = ChatTurn::assistant(format!("sync-assistant-{next_idx}"));
        assistant.is_streaming = true;
        self.turns.push(assistant);
        self.is_streaming = true;
        self.recovery_notice = None;
        self.status_banner = None;
    }

    /// Insert or update a thread summary in the sidebar from live `/ws/sync` workspace events.
    pub fn upsert_thread_summary(&mut self, summary: SyncSessionSummaryDto) {
        if summary.archived {
            self.threads.retain(|t| t.id != summary.id);
            return;
        }
        let compact_ts = if summary.updated_at.len() >= 16 {
            summary.updated_at[5..16].replace('T', " ")
        } else {
            summary.updated_at
        };
        let next = ThreadSummary {
            id: summary.id.clone(),
            title: summary.title,
            project_dir: summary.project_dir,
            working_dir: summary.working_dir,
            agent_state: summary.agent_state,
            updated_at: compact_ts,
            model: summary.model,
            token_count: (summary.token_count > 0).then_some(summary.token_count),
        };
        if let Some(pos) = self.threads.iter().position(|t| t.id == next.id) {
            self.threads.remove(pos);
        }
        self.threads.insert(0, next);
    }

    /// Remove a deleted session from the sidebar (and clear selection if active).
    pub fn remove_thread_summary(&mut self, session_id: &str) {
        self.threads.retain(|t| t.id != session_id);
        if self.active_thread_id.as_deref() == Some(session_id) {
            self.select_context(None);
        }
    }

    pub fn restore_permission(&mut self, saved: Option<&str>) {
        self.permission_mode = self.permission_override.unwrap_or(match saved {
            Some("autonomous") => PermissionModeUi::Autonomous,
            _ => PermissionModeUi::Supervised,
        });
    }

    pub fn submit_composer(&mut self) {
        let prompt = self.composer.text.trim().to_string();
        if prompt.is_empty() || self.pending_submit {
            return;
        }
        let in_flight = self.is_streaming;
        let steer = in_flight && self.follow_up_mode == FollowUpMode::Steer;
        let queued = in_flight && !steer;
        if (queued || steer) && self.active_thread_id.is_none() {
            self.status_banner = Some(if steer {
                "Wait for the session before steering a live turn.".into()
            } else {
                "Wait for the session before queueing a follow-up.".into()
            });
            return;
        }
        if !in_flight {
            self.epoch += 1;
        }
        self.pending_submit = true;
        self.model_picker_open = false;
        self.thinking_picker_open = false;
        self.recovery_notice = None;
        self.status_banner = None;
        self.emit(UiCommand::SendMessage {
            epoch: self.epoch,
            session_id: self.active_thread_id.clone(),
            permission: self.permission_override.or_else(|| {
                self.active_thread_id
                    .is_none()
                    .then_some(self.permission_mode)
            }),
            queued,
            steer,
            prompt,
        });
    }

    pub fn reject_submit(&mut self, reason: String) {
        self.pending_submit = false;
        self.status_banner = Some(reason);
    }

    pub fn accept_submit(&mut self, prompt: String, queued: bool) {
        self.pending_submit = false;
        self.recovery_notice = None;
        if self.composer.text.trim() == prompt {
            self.composer = TextEdit::new("");
            self.last_emitted_composer_text.clear();
            self.remote_typist = None;
        }
        if !queued {
            self.subagent_dock_expanded = false;
            self.subagent_archive_expanded = false;
            self.active_subagent = None;
            let next_idx = self.turns.len() + 1;
            self.turns
                .push(ChatTurn::user(format!("local-user-{next_idx}"), prompt));
            let mut assistant = ChatTurn::assistant(format!("local-assistant-{next_idx}"));
            assistant.is_streaming = true;
            self.turns.push(assistant);
            self.is_streaming = true;
        }
    }

    /// Acknowledge a live steer accepted by `POST /api/chat/steer`.
    pub fn accept_steer(&mut self, prompt: String) {
        self.pending_submit = false;
        if self.composer.text.trim() == prompt {
            self.composer = TextEdit::new("");
            self.last_emitted_composer_text.clear();
            self.remote_typist = None;
        }
    }

    /// Record a live steering message confirmed by `steering_injected` SSE event.
    pub fn push_steered_user_message(&mut self, message: &str) {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            return;
        }
        let duplicate = self
            .turns
            .last()
            .is_some_and(|t| t.role == TurnRole::User && t.markdown.trim() == trimmed);
        if !duplicate {
            if let Some(last) = self.turns.last_mut() {
                last.is_streaming = false;
            }
            let idx = self.turns.len() + 1;
            self.turns
                .push(ChatTurn::user(format!("steer-user-{idx}"), trimmed));
            let mut next_assistant = ChatTurn::assistant(format!("steer-assistant-{idx}"));
            next_assistant.is_streaming = true;
            self.turns.push(next_assistant);
        }
    }

    /// Optimistically remove a queued follow-up and request server cancellation.
    pub fn cancel_queued_input(&mut self, input_id: &str) {
        let session_id = self
            .queued_inputs
            .iter()
            .find(|q| q.id == input_id)
            .map(|q| q.session_id.clone())
            .or_else(|| self.active_thread_id.clone())
            .unwrap_or_default();
        self.queued_inputs.retain(|q| q.id != input_id);
        if !session_id.is_empty() {
            self.emit(UiCommand::CancelQueuedInput {
                session_id,
                input_id: input_id.to_string(),
            });
        }
    }

    /// Hydrate an in-flight partial assistant turn when attaching to a live running session.
    pub fn hydrate_live_partial(
        &mut self,
        text: String,
        thinking: String,
        citations: Vec<CitationView>,
        tools: Vec<ToolCallView>,
    ) {
        let has_content = !text.trim().is_empty()
            || !thinking.trim().is_empty()
            || !citations.is_empty()
            || !tools.is_empty();
        self.is_streaming = true;
        if !has_content {
            if self
                .turns
                .last()
                .is_none_or(|t| t.role != TurnRole::Assistant)
            {
                let mut turn =
                    ChatTurn::assistant(format!("live-assistant-{}", self.turns.len() + 1));
                turn.is_streaming = true;
                self.turns.push(turn);
            } else if let Some(last) = self.turns.last_mut() {
                last.is_streaming = true;
            }
            return;
        }
        let mut turn = ChatTurn::assistant(format!("live-assistant-{}", self.turns.len() + 1));
        turn.markdown = text;
        if !thinking.trim().is_empty() {
            turn.thinking = Some(thinking);
        }
        turn.citations = citations;
        turn.tools = tools;
        turn.is_streaming = true;
        self.turns.push(turn);
    }

    /// Resume an interrupted resumable turn directly from the recovery banner.
    pub fn resume_recovery(&mut self) {
        let Some(notice) = self.recovery_notice.take() else {
            return;
        };
        if let Some(objective) = notice.resumable_objective {
            if !objective.trim().is_empty() {
                self.composer = TextEdit::new(&objective);
                self.submit_composer();
            }
        }
    }

    /// Append a streamed text delta to the active assistant turn.
    pub fn push_text_delta(&mut self, delta: &str) {
        if let Some(last) = self
            .turns
            .last_mut()
            .filter(|t| t.role == TurnRole::Assistant)
        {
            last.markdown.push_str(delta);
            last.is_streaming = true;
        } else {
            let mut turn =
                ChatTurn::assistant(format!("stream-assistant-{}", self.turns.len() + 1));
            turn.markdown.push_str(delta);
            turn.is_streaming = true;
            self.turns.push(turn);
        }
        self.is_streaming = true;
    }

    /// Append a streamed thinking delta to the active assistant turn.
    pub fn push_thinking_delta(&mut self, delta: &str) {
        if self
            .turns
            .last()
            .is_none_or(|t| t.role != TurnRole::Assistant)
        {
            let mut turn =
                ChatTurn::assistant(format!("stream-assistant-{}", self.turns.len() + 1));
            turn.is_streaming = true;
            self.turns.push(turn);
        }
        if let Some(last) = self
            .turns
            .last_mut()
            .filter(|t| t.role == TurnRole::Assistant)
        {
            last.thinking
                .get_or_insert_with(String::new)
                .push_str(delta);
            if let Some(WorkStep::Thought { content, .. }) = last.work_steps.last_mut() {
                content.push_str(delta);
            } else {
                let idx = last.work_steps.len();
                last.work_steps.push(WorkStep::Thought {
                    id: format!("{}-thought-{idx}", last.id),
                    content: delta.to_string(),
                });
            }
            last.is_streaming = true;
        }
    }

    /// Ensure thinking text is populated when a provider emits only `thinking_complete`.
    pub fn complete_thinking(&mut self, thinking: &str) {
        if thinking.trim().is_empty() {
            return;
        }
        if self
            .turns
            .last()
            .is_none_or(|t| t.role != TurnRole::Assistant)
        {
            let mut turn =
                ChatTurn::assistant(format!("stream-assistant-{}", self.turns.len() + 1));
            turn.is_streaming = true;
            self.turns.push(turn);
        }
        if let Some(last) = self
            .turns
            .last_mut()
            .filter(|t| t.role == TurnRole::Assistant)
        {
            let needs_fill = last
                .thinking
                .as_deref()
                .is_none_or(|existing| existing.trim().is_empty());
            if needs_fill {
                last.thinking = Some(thinking.to_string());
            }
            let has_matching_last = matches!(
                last.work_steps.last(),
                Some(WorkStep::Thought { content, .. }) if content.trim() == thinking.trim()
            );
            if !has_matching_last {
                if let Some(WorkStep::Thought { content, .. }) = last.work_steps.last_mut() {
                    if content.trim().is_empty() {
                        *content = thinking.to_string();
                    }
                } else {
                    let idx = last.work_steps.len();
                    last.work_steps.push(WorkStep::Thought {
                        id: format!("{}-thought-{idx}", last.id),
                        content: thinking.to_string(),
                    });
                }
            }
        }
    }

    /// Attach deduplicated web/source citations to the active assistant turn.
    pub fn push_citations(&mut self, citations: Vec<CitationView>) {
        if citations.is_empty() {
            return;
        }
        if let Some(last) = self
            .turns
            .last_mut()
            .filter(|t| t.role == TurnRole::Assistant)
        {
            for cit in citations {
                if !last
                    .citations
                    .iter()
                    .any(|existing| existing.url == cit.url)
                {
                    last.citations.push(cit);
                }
            }
        }
    }

    /// Append an inline status/compaction/milestone divider turn in the transcript.
    pub fn push_notice(&mut self, label: impl Into<String>, tone: NoticeTone) {
        let id = format!("notice-{}", self.turns.len() + 1);
        self.turns.push(ChatTurn::notice(id, label, tone));
    }

    /// Update the active (or specified) thread title in-place when `title_update` arrives.
    pub fn update_thread_title(&mut self, session_id: Option<&str>, title: &str) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        let target = session_id.or(self.active_thread_id.as_deref());
        if let Some(sid) = target {
            if let Some(thread) = self.threads.iter_mut().find(|t| t.id == sid) {
                thread.title = trimmed.to_string();
            }
        }
    }

    fn ensure_streaming_assistant_turn(&mut self) -> &mut ChatTurn {
        if self
            .turns
            .last()
            .is_none_or(|t| t.role != TurnRole::Assistant)
        {
            let mut turn =
                ChatTurn::assistant(format!("stream-assistant-{}", self.turns.len() + 1));
            turn.is_streaming = true;
            self.turns.push(turn);
        }
        self.turns.last_mut().expect("assistant turn exists")
    }

    /// Record a tool call start or simple status update on the active assistant turn.
    pub fn upsert_tool_call(
        &mut self,
        id: String,
        name: String,
        status: ToolCallStatus,
        summary: String,
    ) {
        let last = self.ensure_streaming_assistant_turn();
        if let Some(existing) = last.tools.iter_mut().find(|t| t.id == id) {
            if !name.is_empty() && name != "tool" {
                existing.name = name.clone();
                existing.family = ToolFamily::from_name(&name);
            }
            existing.status = status;
            if !summary.is_empty()
                && (existing.summary.is_empty()
                    || existing.summary == "preparing…"
                    || existing.summary == "running…"
                    || status != ToolCallStatus::Running)
            {
                existing.summary = summary;
            }
        } else {
            let tid = id.clone();
            last.tools
                .push(ToolCallView::new(id, name, status, summary));
            last.work_steps.push(WorkStep::Tool { tool_id: tid });
        }
    }

    /// Mutate or insert a tool call on the active assistant turn using a rich updater closure.
    pub fn update_tool_call_with(
        &mut self,
        id: &str,
        name_hint: &str,
        updater: impl FnOnce(&mut ToolCallView),
    ) {
        // First try locating by ID across recent assistant turns (important for background agents).
        for turn in self.turns.iter_mut().rev() {
            if turn.role == TurnRole::Assistant {
                if let Some(existing) = turn.tools.iter_mut().find(|t| t.id == id) {
                    updater(existing);
                    return;
                }
            }
        }
        let last = self.ensure_streaming_assistant_turn();
        let mut view = ToolCallView::new(
            id.to_string(),
            if name_hint.is_empty() {
                "tool"
            } else {
                name_hint
            },
            ToolCallStatus::Running,
            String::new(),
        );
        updater(&mut view);
        let tid = view.id.clone();
        last.tools.push(view);
        last.work_steps.push(WorkStep::Tool { tool_id: tid });
    }

    /// Append a bounded live output chunk (e.g. `tool_output_delta` from bash) to a tool call.
    pub fn append_tool_output_delta(&mut self, id: &str, delta: &str, max_bytes: usize) {
        if delta.is_empty() {
            return;
        }
        self.update_tool_call_with(id, "bash", |tool| {
            let slot = tool.output.get_or_insert_with(String::new);
            slot.push_str(delta);
            if slot.len() > max_bytes {
                let drop_prefix = slot.len() - max_bytes;
                let mut boundary = drop_prefix;
                while boundary < slot.len() && !slot.is_char_boundary(boundary) {
                    boundary += 1;
                }
                slot.drain(..boundary);
            }
        });
    }

    /// Mark the active stream finished cleanly.
    pub fn finish_stream(&mut self) {
        self.is_streaming = false;
        if let Some(last) = self.turns.last_mut() {
            last.is_streaming = false;
        }
        self.sync_markdown_images_for_turns();
    }

    /// Immediately stop the active stream in the UI and notify the host/server
    /// to cancel both the HTTP SSE task and server-side orchestrator loop.
    pub fn cancel_active_stream(&mut self) {
        let sid = self.active_thread_id.clone();
        self.epoch += 1;
        self.pending_submit = false;
        self.finish_stream();
        self.pending_interaction = None;
        self.ask_user_custom_inputs.clear();
        self.emit(UiCommand::CancelStream { session_id: sid });
    }

    /// Set or clear the active pending interaction (approval, AskUserQuestion, or PlanConfirm).
    pub fn set_pending_interaction(&mut self, interaction: Option<PendingInteractionUi>) {
        self.pending_interaction = interaction;
        self.ask_user_custom_inputs.clear();
    }

    /// Toggle an option inside the active `AskUserQuestion` prompt.
    pub fn toggle_question_option(&mut self, question_idx: usize, label: &str) {
        let Some(PendingInteractionUi::AskUserQuestion { questions, .. }) =
            self.pending_interaction.as_mut()
        else {
            return;
        };
        let Some(q) = questions.get_mut(question_idx) else {
            return;
        };
        if q.multi_select {
            if let Some(pos) = q.selected.iter().position(|existing| existing == label) {
                q.selected.remove(pos);
            } else {
                q.selected.push(label.to_string());
            }
        } else {
            q.selected.clear();
            q.selected.push(label.to_string());
            // Choosing a preset clears the custom "Other" text for single-select questions.
            self.ask_user_custom_inputs.remove(&question_idx);
        }
    }

    /// Whether every question in the active `AskUserQuestion` card has an answer.
    pub fn can_submit_ask_user(&self) -> bool {
        let Some(PendingInteractionUi::AskUserQuestion { questions, .. }) =
            self.pending_interaction.as_ref()
        else {
            return false;
        };
        if questions.is_empty() {
            return false;
        }
        questions.iter().enumerate().all(|(idx, q)| {
            !q.selected.is_empty()
                || self
                    .ask_user_custom_inputs
                    .get(&idx)
                    .is_some_and(|ed| !ed.text.trim().is_empty())
        })
    }

    /// Serialize `AskUserQuestion` selections and emit `SubmitToolResult` to resume streaming.
    pub fn submit_ask_user(&mut self) {
        if !self.can_submit_ask_user() {
            return;
        }
        let Some(PendingInteractionUi::AskUserQuestion {
            session_id,
            tool_call_id,
            questions,
        }) = self.pending_interaction.take()
        else {
            return;
        };

        let mut answers = serde_json::Map::new();
        for (idx, q) in questions.iter().enumerate() {
            let key = if q.header.trim().is_empty() {
                format!("Q{}", idx + 1)
            } else {
                q.header.clone()
            };
            let custom = self
                .ask_user_custom_inputs
                .get(&idx)
                .map(|ed| ed.text.trim().to_string())
                .filter(|s| !s.is_empty());

            if q.multi_select {
                let mut items: Vec<Value> = q.selected.iter().cloned().map(Value::String).collect();
                if let Some(other) = custom {
                    if !items.iter().any(|v| v.as_str() == Some(other.as_str())) {
                        items.push(Value::String(other));
                    }
                }
                answers.insert(key, Value::Array(items));
            } else if let Some(other) = custom {
                answers.insert(key, Value::String(other));
            } else if let Some(first) = q.selected.first() {
                answers.insert(key, Value::String(first.clone()));
            }
        }

        self.ask_user_custom_inputs.clear();
        self.recovery_notice = None;
        let resolved_sid = if session_id.trim().is_empty() {
            self.active_thread_id.clone().unwrap_or_default()
        } else {
            session_id
        };
        let result = serde_json::json!({ "answers": answers }).to_string();
        self.epoch += 1;
        self.is_streaming = true;
        self.status_banner = None;
        self.emit(UiCommand::SubmitToolResult {
            epoch: self.epoch,
            session_id: resolved_sid,
            tool_call_id,
            result,
        });
    }

    /// Submit a `PlanConfirm` decision (`execute` or `abandon`) and resume the stream.
    pub fn submit_plan_confirm(&mut self, execute: bool) {
        let Some(PendingInteractionUi::PlanConfirm {
            session_id,
            tool_call_id,
            ..
        }) = self.pending_interaction.take()
        else {
            return;
        };

        if execute {
            self.work_mode = WorkModeUi::Build;
        }
        self.recovery_notice = None;
        let resolved_sid = if session_id.trim().is_empty() {
            self.active_thread_id.clone().unwrap_or_default()
        } else {
            session_id
        };
        let choice = if execute { "execute" } else { "abandon" };
        let result = serde_json::json!({ "choice": choice }).to_string();
        self.epoch += 1;
        self.is_streaming = true;
        self.status_banner = None;
        self.emit(UiCommand::SubmitToolResult {
            epoch: self.epoch,
            session_id: resolved_sid,
            tool_call_id,
            result,
        });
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
            if let std::collections::btree_map::Entry::Vacant(slot) = grouped.entry(path.clone()) {
                order.push(path.clone());
                names.insert(path.clone(), folder_basename(&path));
                roots.insert(path.clone(), Some(path));
                slot.insert(Vec::new());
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
                max_output: 128_000,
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
                id: "claude-sonnet-5-5".to_string(),
                display_name: "Claude Sonnet 5.5".to_string(),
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
                supports_fast_mode: false,
            },
            ModelOption {
                id: "gpt-6.2-sol".to_string(),
                display_name: "GPT-6.2 Sol".to_string(),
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
                id: "gpt-6.2-astra".to_string(),
                display_name: "GPT-6.2 Astra".to_string(),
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
                default_reasoning_level: Some(ThinkingLevelUi::Medium),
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
                id: "opencode_go".to_string(),
                name: "OpenCode Go".to_string(),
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
                id: "opencode".to_string(),
                name: "OpenCode Console".to_string(),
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
            preview: "Graphite Brass dark clear glass (#0e0e11 @ 0.36) + Violet Pulse (#9d73ff)."
                .to_string(),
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
            branch: Some("main".to_string()),
            default_branch: Some("main".to_string()),
            has_remote: true,
            total_changes: 3,
            files: vec![
                GitChangedFileView {
                    path: "crates/mitsuro-ui/src/view/composer.rs".to_string(),
                    status: "modified".to_string(),
                    additions: 142,
                    deletions: 18,
                },
                GitChangedFileView {
                    path: "crates/mitsuro-ui/src/line_beam.rs".to_string(),
                    status: "added".to_string(),
                    additions: 512,
                    deletions: 0,
                },
                GitChangedFileView {
                    path: "crates/mitsuro-ui/src/view/inspector.rs".to_string(),
                    status: "modified".to_string(),
                    additions: 248,
                    deletions: 64,
                },
            ],
            ..GitStatusView::default()
        };
        state.selected_diff_file = Some("crates/mitsuro-ui/src/view/composer.rs".to_string());
        state.git_file_diffs.insert(
            "crates/mitsuro-ui/src/view/composer.rs".to_string(),
            GitFileDiffView {
                path: "crates/mitsuro-ui/src/view/composer.rs".to_string(),
                patch: "@@ -881,12 +881,10 @@\n     let mut shell = el()\n         .key(\"composer-liquid-glass\")\n         .w_full()\n         .max_w(860.0)\n-        .radius(COMPOSER_CORNER_RADIUS);\n+        .radius(16.0);\n \n     if s.liquid_glass_enabled {\n         shell = shell.child(liquid_glass_backdrop(\n             \"composer-glass-layer\",\n             LiquidGlassKind::Bar,\n             m.dark,\n-            COMPOSER_CORNER_RADIUS,\n+            16.0,\n         ));\n     } else {\n         shell = shell\n             .fill(m.surface_elevated)\n-            .border(1.0, m.glass_border_light);\n+            .border(1.0, m.border);\n     }\n"
                    .to_string(),
                binary: false,
                truncated: false,
            },
        );
        state.artifacts = vec![
            ArtifactSummaryView {
                id: "rep-1".to_string(),
                title: "Rune Desktop Layout & Optics Architecture".to_string(),
                summary: "Full-height 3-pane workbench, matte Graphite Brass surfaces, and WGSL bottom-edge running line."
                    .to_string(),
                tags: vec!["desktop".to_string(), "rune".to_string()],
                created_at: "Today".to_string(),
            },
            ArtifactSummaryView {
                id: "rep-2".to_string(),
                title: "Live Session Stream & Recovery Contract".to_string(),
                summary: "Cursor replay via /api/sessions/:id/stream and pending interaction hydration."
                    .to_string(),
                tags: vec!["protocol".to_string(), "sse".to_string()],
                created_at: "Yesterday".to_string(),
            },
        ];
        state.artifact_cache.insert(
            "report-rep-1".to_string(),
            "## Full-Height 3-Pane Architecture\n\nMitsuro Rune mounts a true full-height desktop shell:\n\n- **Left Rail (`268px`)**: Workspace folders, live threads, and global Settings.\n- **Center Stage**: Conversation stream, inline clickable artifacts, and matte Graphite Brass composer.\n- **Right Workbench (`420px ↔ 660px`)**: Unified Diff Viewer, Loadable Artifacts, `libghostty-vt` PTY Terminal, and Live WebView Preview.\n\n```mermaid\nflowchart LR\n  RuneUI --> GhosttyVT[libghostty-vt PTY]\n  RuneUI --> Atlas[Chromium Stream]\n  RuneUI --> WebKit[WebKitGTK Window]\n```"
                .to_string(),
        );
        state.artifact_cache.insert(
            "report-rep-2".to_string(),
            "## Live Session Stream & Recovery\n\nSessions reconnect cleanly with cursor replay:\n\n1. Hydrate via `GET /api/sessions/:id/state`.\n2. Attach via `GET /api/sessions/:id/stream?after_generation=...&after_sequence=...`.\n3. Surface interrupted turns in a Brass recovery banner with one-click `Resume`."
                .to_string(),
        );
        let mut demo_term = TerminalEmulator::new(56, 22);
        demo_term.feed(
            b"\x1b]2;zsh - Mitsuro\x07\
              \x1b[38;2;184;154;97m~/Work/Mitsuro\x1b[0m \x1b[38;2;157;115;255mrework\x1b[0m \x1b[1m$\x1b[0m cargo test -p mitsuro-ui -p mitsuro-desktop\r\n\
              \x1b[2m   Compiling mitsuro-ui v0.10.1\x1b[0m\r\n\
              \x1b[2m   Compiling mitsuro-desktop v0.10.1\x1b[0m\r\n\
              \x1b[38;2;106;186;134m    Finished\x1b[0m `test` profile in 3.42s\r\n\
              running 25 tests\r\n\
              test ghostty::tests::libghostty_vt_truecolor_and_alt_screen ... \x1b[38;2;106;186;134mok\x1b[0m\r\n\
              test artifacts::tests::extracts_html_mermaid_and_written_file ... \x1b[38;2;106;186;134mok\x1b[0m\r\n\
              \r\n\
              test result: \x1b[1;38;2;106;186;134mok\x1b[0m. 25 passed; 0 failed; 0 ignored\r\n\
              \r\n\
              \x1b[38;2;184;154;97m~/Work/Mitsuro\x1b[0m \x1b[38;2;157;115;255mrework\x1b[0m \x1b[1m$\x1b[0m ",
        );
        let demo_rows = demo_term.visible_rows(true);
        let (cx, cy) = demo_term.cursor_position();
        state.terminal_tabs = vec![TerminalTabView {
            id: "pty-demo-1".to_string(),
            server_id: Some("term-demo-1".to_string()),
            label: "zsh · Mitsuro".to_string(),
            working_dir: Some("/workspace/Mitsuro".to_string()),
            connected: true,
            backend_label: "libghostty-vt".to_string(),
            exited_code: None,
            error: None,
            viewport: TerminalViewportSnapshot {
                cols: 56,
                rows: 22,
                cursor_x: cx,
                cursor_y: cy,
                cursor_visible: true,
                in_alternate: false,
                app_cursor_keys: false,
                bracketed_paste: false,
                scrollback_len: 0,
                scroll_offset: 0,
                title: demo_term.title,
                engine_label: "libghostty-vt".to_string(),
                render_rev: 1,
                rendered_rows: demo_rows,
            },
        }];
        state.active_terminal_tab = Some("pty-demo-1".to_string());
        state.terminal_entries = vec![TerminalEntryView {
            id: "term-1".to_string(),
            command: "cargo test -p mitsuro-ui -p mitsuro-desktop".to_string(),
            output: "running 25 tests\ntest result: ok. 25 passed; 0 failed; 0 ignored".to_string(),
            is_error: false,
            running: false,
        }];
        state.preview_ports = vec![
            PreviewPortView {
                port: 4193,
                name: "mitsuro serve".to_string(),
                url: "http://127.0.0.1:4193".to_string(),
                description: Some("Local Mitsuro API & embedded web surface".to_string()),
                active: true,
            },
            PreviewPortView {
                port: 5173,
                name: "vite dev".to_string(),
                url: "http://127.0.0.1:5173".to_string(),
                description: Some("Website live preview".to_string()),
                active: true,
            },
        ];
        state.browser_tabs = vec![BrowserTabView {
            id: "atlas-demo-1".to_string(),
            url: Some("http://127.0.0.1:5173".to_string()),
            title: Some("Mitsuro Local Preview".to_string()),
            status: "ready".to_string(),
        }];
        state.active_browser_tab = Some("atlas-demo-1".to_string());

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
        state
            .expanded_folders
            .insert("/workspace/Mitsuro".to_string());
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
            ChatTurn::user(
                "t1",
                "Move model selection, thinking level, work mode, and permission toggles into the Liquid Glass message bar, scale everything up comfortably, and add a full Settings screen.",
            ),
            ChatTurn {
                id: "t2".to_string(),
                role: TurnRole::Assistant,
                markdown: "## Upgraded Mitsuro Rune Workspace\n\nAll composer controls now live inside the floating message bar, paired with a full **libghostty-vt** PTY terminal, real WebView window, and interactive artifacts:\n\n- **Model & Provider Popover** right above the message bar (`GET /api/models`, `PUT /api/models/current`)\n- **Thinking Effort, Fast Mode, Build/Plan, and Supervised/YOLO** controls in the message bar footer\n- **Settings** (`Ctrl+,`) for Appearance & Scale, Server Connection, AI Provider API Keys, Skills, Memory, and MCP Servers\n\n<artifact title=\"Mitsuro Telemetry HUD\" type=\"html\">\n<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\" />\n  <title>Mitsuro Telemetry HUD</title>\n  <style>\n    body {\n      margin: 0;\n      padding: 24px;\n      background: #0e0e11;\n      color: #edeae6;\n      font: 14px system-ui, sans-serif;\n    }\n    .grid {\n      display: grid;\n      grid-template-columns: 1fr 1fr;\n      gap: 12px;\n    }\n    .card {\n      background: #18171d;\n      border: 1px solid rgba(255,255,255,.1);\n      border-radius: 12px;\n      padding: 16px;\n    }\n    .val {\n      font-size: 26px;\n      font-weight: 700;\n      color: #9d73ff;\n      margin-top: 6px;\n    }\n  </style>\n</head>\n<body>\n  <h2>Mitsuro Telemetry HUD</h2>\n  <div class=\"grid\">\n    <div class=\"card\">Frame Budget<div class=\"val\">120 Hz</div></div>\n    <div class=\"card\">Terminal Engine<div class=\"val\">libghostty-vt</div></div>\n  </div>\n</body>\n</html>\n</artifact>".to_string(),
                thinking: Some("Aligned desktop layout proportions and control placement with Mitsuro's iOS/Expo ChatBar and SettingsPanel.".to_string()),
                tools: vec![
                    ToolCallView {
                        id: "call-1".to_string(),
                        name: "edit".to_string(),
                        family: ToolFamily::Edit,
                        status: ToolCallStatus::Completed,
                        summary: "…/view/composer.rs".to_string(),
                        meta: Some("+3 -1".to_string()),
                        command: None,
                        file_path: Some("crates/mitsuro-ui/src/view/composer.rs".to_string()),
                        diff: Some(
                            "@@ -792,6 +792,8 @@\n     let mut controls_bar = row()\n         .key(\"composer-controls-bar\")\n-        .gap(8.0)\n+        .gap(6.0)\n+        .h(30.0)\n+        .center_y();\n"
                                .to_string(),
                        ),
                        output: None,
                        args_preview: None,
                        additions: Some(3),
                        deletions: Some(1),
                        child_session_id: None,
                    },
                    ToolCallView {
                        id: "call-2".to_string(),
                        name: "bash".to_string(),
                        family: ToolFamily::Bash,
                        status: if streaming {
                            ToolCallStatus::Running
                        } else {
                            ToolCallStatus::Completed
                        },
                        summary: "cargo test -p mitsuro-ui -p mitsuro-desktop".to_string(),
                        meta: if streaming {
                            None
                        } else {
                            Some("exit 0".to_string())
                        },
                        command: Some("cargo test -p mitsuro-ui -p mitsuro-desktop".to_string()),
                        file_path: None,
                        diff: None,
                        output: Some(if streaming {
                            "   Compiling mitsuro-ui v0.10.1\n     Running unittests src/lib.rs...".to_string()
                        } else {
                            "running 14 tests\ntest result: ok. 14 passed; 0 failed; 0 ignored".to_string()
                        }),
                        args_preview: None,
                        additions: None,
                        deletions: None,
                        child_session_id: None,
                    },
                ],
                work_steps: vec![
                    WorkStep::Thought {
                        id: "t2-thought-0".to_string(),
                        content: "**Refining composer layout & verifying tests**\nAligned desktop layout proportions and control placement with Mitsuro's iOS/Expo ChatBar and SettingsPanel.".to_string(),
                    },
                    WorkStep::Tool {
                        tool_id: "call-1".to_string(),
                    },
                    WorkStep::Tool {
                        tool_id: "call-2".to_string(),
                    },
                ],
                citations: Vec::new(),
                notice_tone: NoticeTone::Neutral,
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

    /// Showcase state with an active `AskUserQuestion` Liquid Glass prompt card.
    pub fn demo_ask_user() -> Self {
        let mut state = Self::demo(false);
        state.pending_interaction = Some(PendingInteractionUi::AskUserQuestion {
            session_id: "thread-liquid-glass".to_string(),
            tool_call_id: "ask-1".to_string(),
            questions: vec![
                QuestionItemUi {
                    header: "Overlay".to_string(),
                    question: "How should composer popovers dismiss when clicking outside?"
                        .to_string(),
                    options: vec![
                        QuestionOptionUi {
                            label: "Root scrim overlay (Recommended)".to_string(),
                            description: Some(
                                "Mount popovers in rune_kit::root with click-outside scrim and scroll fade."
                                    .to_string(),
                            ),
                        },
                        QuestionOptionUi {
                            label: "Keep docked inside composer".to_string(),
                            description: Some(
                                "Only close via Escape or explicit Close button.".to_string(),
                            ),
                        },
                    ],
                    multi_select: false,
                    selected: vec!["Root scrim overlay (Recommended)".to_string()],
                },
                QuestionItemUi {
                    header: "Features".to_string(),
                    question: "Which live session features should attach automatically?".to_string(),
                    options: vec![
                        QuestionOptionUi {
                            label: "Live SSE stream attach".to_string(),
                            description: Some(
                                "Replay cursor via /api/sessions/:id/stream.".to_string(),
                            ),
                        },
                        QuestionOptionUi {
                            label: "Interrupted turn recovery banner".to_string(),
                            description: Some(
                                "Surface resumable objective when a prior run stopped mid-turn."
                                    .to_string(),
                            ),
                        },
                    ],
                    multi_select: true,
                    selected: vec!["Live SSE stream attach".to_string()],
                },
            ],
        });
        state
    }

    /// Showcase state with an active `PlanConfirm` Liquid Glass card.
    pub fn demo_plan_confirm() -> Self {
        let mut state = Self::demo(false);
        state.work_mode = WorkModeUi::Plan;
        state.pending_interaction = Some(PendingInteractionUi::PlanConfirm {
            session_id: "thread-liquid-glass".to_string(),
            tool_call_id: "plan-1".to_string(),
            title: "Rune Desktop Conversation Parity".to_string(),
            task_count: 4,
            tasks: vec![
                PlanTaskPreviewUi {
                    description: "Project persisted thinking, tool calls, diffs, and citations"
                        .to_string(),
                    completed: true,
                },
                PlanTaskPreviewUi {
                    description: "Add interactive AskUserQuestion and PlanConfirm cards"
                        .to_string(),
                    completed: false,
                },
                PlanTaskPreviewUi {
                    description: "Attach to active session streams and surface recovery banners"
                        .to_string(),
                    completed: false,
                },
                PlanTaskPreviewUi {
                    description: "Upgrade overlay popovers, scroll-to-bottom pill, and light glass"
                        .to_string(),
                    completed: false,
                },
            ],
        });
        state
    }

    /// Showcase state with an interrupted-turn recovery notice and queued follow-up.
    pub fn demo_recovery() -> Self {
        let mut state = Self::demo(false);
        state.recovery_notice = Some(RecoveryNoticeView {
            headline: "Previous turn was interrupted".to_string(),
            detail: "Connection dropped mid-stream before the assistant finished. Resume the objective or dismiss.".to_string(),
            resumable_objective: Some("Finish wiring live session attach and recovery hydration".to_string()),
        });
        state.queued_inputs = vec![QueuedInputDto {
            id: "q-1".to_string(),
            session_id: "thread-liquid-glass".to_string(),
            client_turn_id: None,
            content: serde_json::json!("Also run clippy after tests pass"),
            status: mitsuro_protocol::QueuedInputStatusDto::Queued,
            created_at: "2026-11-27T23:00:00Z".to_string(),
            updated_at: "2026-11-27T23:00:00Z".to_string(),
        }];
        state
    }

    /// Showcase state with multi-milestone Amp work phases, active + archived subagents,
    /// and inline jump-to-bottom alignment above the composer.
    pub fn demo_subagents() -> Self {
        let mut state = Self::demo(false);
        let mut prior_spawn = ToolCallView::new(
            "call-old-sub",
            "spawn_agent",
            ToolCallStatus::Completed,
            "Build index.html arcade cabinet",
        );
        prior_spawn.child_session_id = Some("child-old-1".to_string());
        prior_spawn.meta = Some("completed · 9 tools".to_string());

        let mut prior_turn = ChatTurn::assistant("t-prior");
        prior_turn.markdown = "Built the initial cabinet and renderer.".to_string();
        prior_turn.tools = vec![prior_spawn];
        prior_turn.work_steps = vec![
            WorkStep::Thought {
                id: "th-prior".to_string(),
                content: "**Scaffolding initial game shell**".to_string(),
            },
            WorkStep::Tool {
                tool_id: "call-old-sub".to_string(),
            },
        ];

        let mut curr_spawn = ToolCallView::new(
            "call-new-sub",
            "spawn_agent",
            ToolCallStatus::Running,
            "Add Aurora Mill parallax renderer in art.js",
        );
        curr_spawn.child_session_id = Some("child-live-1".to_string());
        curr_spawn.meta = Some("running".to_string());

        let mut curr_read =
            ToolCallView::new("call-read-1", "read", ToolCallStatus::Completed, "art.js");
        curr_read.file_path = Some("/workspace/lantern-leap/art.js".to_string());
        curr_read.meta = Some("L1-140".to_string());

        let mut curr_turn = ChatTurn::assistant("t-curr");
        curr_turn.markdown =
            "Delegating the Aurora Mill artwork pass while checking level collision bounds."
                .to_string();
        curr_turn.tools = vec![curr_read, curr_spawn];
        curr_turn.work_steps = vec![
            WorkStep::Thought {
                id: "th-c1".to_string(),
                content: "**Inspecting level geometry**\nChecking platform collision bands before delegating art.".to_string(),
            },
            WorkStep::Tool {
                tool_id: "call-read-1".to_string(),
            },
            WorkStep::Thought {
                id: "th-c2".to_string(),
                content: "**Delegating Aurora Mill level art**".to_string(),
            },
            WorkStep::Tool {
                tool_id: "call-new-sub".to_string(),
            },
        ];

        state.turns = vec![
            ChatTurn::user("u-prior", "Build Lantern Leap browser platformer"),
            prior_turn,
            ChatTurn::user("u-curr", "Add Aurora Mill level with parallax dusk art"),
            curr_turn,
        ];
        state.child_agents = vec![
            ChildAgentView {
                child_session_id: "child-live-1".to_string(),
                parent_session_id: "thread-liquid-glass".to_string(),
                title: "Add Aurora Mill parallax renderer in art.js".to_string(),
                task: "Add Aurora Mill parallax renderer in art.js".to_string(),
                mode: "write".to_string(),
                model: "inherit".to_string(),
                background: true,
                worktree: false,
                status: ChildAgentStatus::Running,
                current_tool: Some("edit".to_string()),
                tool_calls: 5,
                tokens_used: 14_200,
                stop_reason: None,
                summary: None,
                started_at_ms: Some(1_764_453_956_000),
                updated_at: "2026-11-29T22:05:56Z".to_string(),
            },
            ChildAgentView {
                child_session_id: "child-old-1".to_string(),
                parent_session_id: "thread-liquid-glass".to_string(),
                title: "Build index.html arcade cabinet".to_string(),
                task: "Build index.html arcade cabinet".to_string(),
                mode: "write".to_string(),
                model: "inherit".to_string(),
                background: true,
                worktree: false,
                status: ChildAgentStatus::Completed,
                current_tool: None,
                tool_calls: 9,
                tokens_used: 21_188,
                stop_reason: Some("completed".to_string()),
                summary: Some("Updated index.html with responsive cabinet.".to_string()),
                started_at_ms: Some(1_764_403_604_000),
                updated_at: "2026-11-29T08:06:44Z".to_string(),
            },
        ];
        state.transcript_at_bottom = false;
        state.inspector.set_open(false);
        state
    }
}

pub fn draft_key_for_context(session_id: Option<&str>, working_dir: Option<&str>) -> String {
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        return sid.to_string();
    }
    match working_dir
        .map(normalize_folder_path)
        .filter(|d| !d.is_empty())
    {
        Some(dir) => format!("new:{dir}"),
        None => "new:global".to_string(),
    }
}

pub fn friendly_surface_label(surface: &str) -> String {
    match surface.trim().to_ascii_lowercase().as_str() {
        "ios" => "iPhone".to_string(),
        "android" => "Android".to_string(),
        "mobile" => "Mobile".to_string(),
        "web" => "Web".to_string(),
        "tui" => "TUI".to_string(),
        "desktop" | "rune" => "Desktop".to_string(),
        other if !other.is_empty() => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Another device".to_string(),
            }
        }
        _ => "Another device".to_string(),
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
