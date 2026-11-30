//! Platform-agnostic Rune UI library for Mitsuro.

pub mod artifacts;
pub mod brand;
pub mod line_beam;
pub mod liquid_glass;
pub mod state;
pub mod terminal;
pub mod tokens;
pub mod view;
pub mod work_phase;

pub use artifacts::{
    build_artifact_html_document, collect_transcript_artifacts, extract_turn_artifacts,
    ArtifactKind, ArtifactOrigin, ArtifactRecord, ArtifactViewMode,
};
pub use liquid_glass::{mitsuro_lens_params, LiquidGlassKind, MitsuroCompositor};
pub use state::{
    draft_key_for_context, friendly_surface_label, ActiveSurface, ArtifactDetailView,
    ArtifactSummaryView, BrowseDirEntry, BrowserTabView, ChatTurn, CitationView, CommandSink,
    ConnectionStatus, DevicePairingView, FolderGroup, FollowUpMode, GitBranchView,
    GitChangedFileView, GitDiffScopeUi, GitFileDiffView, GitStatusView, GitWorktreeView,
    InspectorTab, LightboxImageView, McpServerView,
    MemorySummaryView, MitsuroUiState, ModelOption, NoticeTone, PendingApprovalView,
    PendingInteractionUi, PermissionModeUi, PlanTaskPreviewUi, PreviewPortView, ProcessSummaryView,
    ProviderStatusView, QuestionItemUi, QuestionOptionUi, RecoveryNoticeView, ScheduleSummary,
    ServerAccessView, ServerRuntimeView, SettingsSection, SkillSummaryView, SubagentInspectView,
    TerminalEntryView, TerminalTabView, ThinkingLevelUi, ThreadSummary, ToolCallStatus,
    ToolCallView, ToolFamily, ToolVisibilityMode, TurnRole, UiCommand, WorkModeUi,
};
pub use terminal::{
    ghostty_palette_rgb, key_event_to_pty_bytes, paste_to_pty_bytes, render_ghostty_row_spans,
    GhosttyCell, RenderedCursor, RenderedTerminalRow, TerminalEmulator, TerminalViewportSnapshot,
};
pub use tokens::{
    kit, kit_for_factor, kit_scaled, quantize_scale_bucket, FontPreset, LayoutMetrics,
    MitsuroTokens, UiScale,
};
pub use view::view;
pub use work_phase::{
    build_subagent_dock_model, build_work_phases, extract_markdown_image_refs,
    extract_thinking_heading, format_amp_tool_step, format_compact_tokens, is_hidden_internal_tool,
    resolve_workspace_image_path, strip_leading_thinking_heading, summarize_work_phase,
    AmpToolStepLine, ChildAgentStatus, ChildAgentView, DockSubagentItem, MarkdownImageRef,
    SubagentDockModel, WorkPhase, WorkPhaseStep, WorkPhaseSummary, WorkStep,
};
