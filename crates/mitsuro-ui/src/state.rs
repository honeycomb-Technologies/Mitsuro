//! Platform-agnostic UI state and command contract for Mitsuro Rune frontends.
//!
//! Keeps `mitsuro-ui` completely decoupled from Tokio/reqwest so desktop, future
//! Rune mobile targets, and deterministic headless tests share the exact same state
//! machine and view tree.

use std::sync::Arc;

use mitsuro_protocol::{
    ProjectDto, QueuedInputDto, ThreadSearchHitDto, ThreadTaskDto, ThreadTaskStatusDto,
};
use rune::TextEdit;
use rune_kit::PaneState;

/// Callback invoked synchronously when the user triggers an action in the UI.
pub type CommandSink = Arc<dyn Fn(UiCommand) + Send + Sync>;

/// High-level commands emitted by the UI to the host (HTTP/SSE server worker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    RefreshWorkspace,
    SelectProject {
        project_id: Option<String>,
    },
    SelectThread {
        session_id: String,
    },
    NewThread {
        project_id: Option<String>,
    },
    SendMessage {
        prompt: String,
    },
    CancelStream {
        session_id: String,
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
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub project_dir: Option<String>,
    pub working_dir: Option<String>,
    pub agent_state: String,
    pub updated_at: String,
    pub model: Option<String>,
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

/// Complete reactive state tree rendered by [`crate::view::view`].
pub struct MitsuroUiState {
    pub connection: ConnectionStatus,
    pub projects: Vec<ProjectDto>,
    pub selected_project_id: Option<String>,
    pub threads: Vec<ThreadSummary>,
    pub active_thread_id: Option<String>,
    pub turns: Vec<ChatTurn>,
    pub tasks: Vec<ThreadTaskDto>,
    pub queued_inputs: Vec<QueuedInputDto>,
    pub schedules: Vec<ScheduleSummary>,
    pub search_hits: Vec<ThreadSearchHitDto>,
    pub pending_approval: Option<PendingApprovalView>,

    pub composer: TextEdit,
    pub search_input: TextEdit,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    pub compact_drawer_open: bool,

    pub dark_override: Option<bool>,
    pub permission_mode: PermissionModeUi,
    pub is_streaming: bool,
    pub active_model: Option<String>,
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
            projects: Vec::new(),
            selected_project_id: None,
            threads: Vec::new(),
            active_thread_id: None,
            turns: Vec::new(),
            tasks: Vec::new(),
            queued_inputs: Vec::new(),
            schedules: Vec::new(),
            search_hits: Vec::new(),
            pending_approval: None,
            composer: TextEdit::new(""),
            search_input: TextEdit::new(""),
            sidebar: PaneState::new(268.0).range(210.0, 380.0),
            inspector: PaneState::new(284.0).range(220.0, 420.0).collapsed(),
            compact_drawer_open: false,
            dark_override: None,
            permission_mode: PermissionModeUi::Supervised,
            is_streaming: false,
            active_model: None,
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

    /// Submit the current composer text, optimistically appending the user turn
    /// when idle (or enqueueing a follow-up when streaming).
    pub fn submit_composer(&mut self) {
        let prompt = self.composer.text.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        self.composer = TextEdit::new("");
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
    pub fn upsert_tool_call(&mut self, id: String, name: String, status: ToolCallStatus, summary: String) {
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
    /// `--scene light`, and headless visual regression tests.
    pub fn demo(streaming: bool) -> Self {
        let mut state = Self::new();
        state.connection = ConnectionStatus::Connected {
            server_url: "http://127.0.0.1:4193".to_string(),
        };
        state.active_model = Some("claude-sonnet-4-6".to_string());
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
                model: Some("claude-sonnet-4-6".to_string()),
            },
            ThreadSummary {
                id: "thread-hermes-mem".to_string(),
                title: "Bounded USER.md & MEMORY.md".to_string(),
                project_dir: Some("/workspace/Mitsuro".to_string()),
                working_dir: Some("/workspace/Mitsuro".to_string()),
                agent_state: "idle".to_string(),
                updated_at: "14m ago".to_string(),
                model: Some("claude-sonnet-4-6".to_string()),
            },
        ];
        state.active_thread_id = Some("thread-liquid-glass".to_string());
        state.turns = vec![
            ChatTurn {
                id: "t1".to_string(),
                role: TurnRole::User,
                markdown: "Build the Rune desktop app with Graphite Brass tokens and WGSL Liquid Glass over our Mitsuro server.".to_string(),
                thinking: None,
                tools: Vec::new(),
                is_streaming: false,
            },
            ChatTurn {
                id: "t2".to_string(),
                role: TurnRole::Assistant,
                markdown: "## Rune Desktop + Liquid Glass Ready\n\nWired `crates/mitsuro-ui` and `apps/desktop/rune` against `mitsuro-server`:\n\n- **Graphite Brass tokens** (`#0e0e11` foundation, `#75617e` mineral violet, `#9d73ff` Pulse beam, `#b89a61` brass)\n- **WGSL Liquid Glass** via `rune-fx` superellipse refraction, chromatic dispersion, frosted dual-filter pyramid, and smooth metaball merge\n- **Streaming Markdown** with syntax highlighting, diffs, and native Mermaid diagrams\n\n```rust\nlet lens = mitsuro_lens_params(dark, LiquidGlassKind::Bar, 0.42, None);\n```".to_string(),
                thinking: Some("Verified Rune compositor backdrop pass and exact token parity with packages/ui/src/tokens.ts.".to_string()),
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
                title: "Port Graphite Brass & Violet Motion tokens".to_string(),
                status: ThreadTaskStatusDto::Completed,
                notes: None,
                created_at: "2026-11-25T15:00:00Z".to_string(),
                updated_at: "2026-11-25T15:05:00Z".to_string(),
            },
            ThreadTaskDto {
                id: "task-2".to_string(),
                session_id: "thread-liquid-glass".to_string(),
                position: 1,
                title: "Wire WGSL Liquid Glass & Pulse beam".to_string(),
                status: if streaming {
                    ThreadTaskStatusDto::InProgress
                } else {
                    ThreadTaskStatusDto::Completed
                },
                notes: Some("120Hz idle-free compositor".to_string()),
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
