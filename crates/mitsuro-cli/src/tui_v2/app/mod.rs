//! Preview application loop and typed application boundary.

pub mod effect;
pub mod reducer;
pub mod route;
pub mod state;
#[cfg(test)]
mod stream_burst;

use anyhow::{bail, Result};
use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use mitsuro_core::agent::{LoopEvent, LoopInput};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

use self::{
    effect::{
        DecisionTarget, DecisionTargetKind, FocusDirection, PersistedUiPreference, ScrollAmount,
        ScrollDirection, ScrollTarget, UiEffect,
    },
    route::{AppRoute, SessionId},
};
use super::{
    components::conversation::ConversationRenderData,
    input::{
        action::{ActionId, ActionRegistry},
        active_context, file_search,
        mouse::{resolve_mouse_with_drag, MouseResolution},
        slash::{self, SlashCommand, SlashInput},
    },
    layout::{
        anchor::AnchorMode,
        engine::{LayoutEngine, LayoutRequest, TranscriptRequest},
        measure::MeasurementCache,
        snapshot::LayoutSnapshot,
    },
    model::{
        artifact::PartId,
        capability::CapabilityProfile,
        conversation::{PendingInteraction, TimelinePart},
        focus::FocusTarget,
        overlay::OverlayKind,
    },
    presentation::{theme::SemanticTheme, transcript::ConversationDisplayList},
    projection::ConversationProjection,
    render::frame::render_preview,
    server_bridge::{
        agentic_event_json_to_loop_event, extract_user_message_text, friendly_surface_label,
        ServerChatParams, TuiServerBridge, TuiServerEvent,
    },
    services::{
        ControlSnapshot, ExtensionRow, HomeSnapshot, LoadedSession, OAuthStart, PlanSnapshot,
        PreparedInput, ProcessRow, ProjectEntry, RecentSession, RuntimeServices,
        SetupServiceUpdate, SetupSnapshot, StartupWarmup,
    },
    terminal::TerminalSession,
};
use reducer::{reduce, UiAction};
use state::{AttachmentPreview, DecisionAction, QuestionAnswer, SetupStep, UiState};

/// How expensive a mouse/input update is for the main loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Redraw {
    None,
    /// Reuse last layout/measurements; only re-paint (selection drag).
    Light,
    Full,
}

const LOOP_BATCH_MAX_EVENTS: usize = 64;
const LOOP_BATCH_MAX_DURATION: Duration = Duration::from_millis(2);

impl Redraw {
    #[cfg(test)]
    fn handled(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TranscriptCacheKey {
    projection_instance: u64,
    projection_version: u64,
    artifacts_version: u64,
    viewport_height: u16,
    transcript_width: u16,
    theme: crate::tui_v2::presentation::theme::ThemeKind,
    capability: CapabilityProfile,
    inspect_part: Option<PartId>,
}

struct TranscriptCache {
    key: TranscriptCacheKey,
    display: ConversationDisplayList,
    measured: Vec<std::sync::Arc<crate::tui_v2::layout::measure::MeasuredPart>>,
    expandable_mask: Vec<bool>,
    spacing_before: Vec<u16>,
}

pub struct PreviewApp {
    state: UiState,
    layout_engine: LayoutEngine,
    measurements: MeasurementCache,
    last_layout: Option<LayoutSnapshot>,
    /// Cached transcript display list & measurements across unchanged frames
    /// (composer typing, scrolling, spinners, overlays, plugin dock ticks).
    transcript_cache: Option<TranscriptCache>,
    conversation: ConversationProjection,
    next_message_id: u64,
    runtime: Option<RuntimeServices>,
    startup_warmup: Option<oneshot::Receiver<StartupWarmup>>,
    loop_events: Option<mpsc::UnboundedReceiver<LoopEvent>>,
    loop_input: Option<mpsc::UnboundedSender<LoopInput>>,
    compaction: Option<oneshot::Receiver<Result<(), String>>>,
    extension_toggle: Option<oneshot::Receiver<Result<(), String>>>,
    registry_browse:
        Option<oneshot::Receiver<Result<Vec<mitsuro_core::skills::RemoteSkillEntry>, String>>>,
    registry_install:
        Option<oneshot::Receiver<Result<mitsuro_core::skills::InstalledSkillReport, String>>>,
    auth_events: Option<mpsc::UnboundedReceiver<crate::tui_support::utils::OAuthStatusUpdate>>,
    setup_events: Option<mpsc::UnboundedReceiver<SetupServiceUpdate>>,
    child_wake_events: Option<mpsc::UnboundedReceiver<mitsuro_core::agent::ChildCompletionEvent>>,
    child_progress_events: Option<mpsc::UnboundedReceiver<mitsuro_core::agent::ChildAgentSnapshot>>,
    update_events: Option<mpsc::UnboundedReceiver<mitsuro_core::updater::UpdateStatus>>,
    home: Option<HomeSnapshot>,
    setup: Option<SetupSnapshot>,
    sessions: Vec<RecentSession>,
    project_entries: Vec<ProjectEntry>,
    processes: Vec<ProcessRow>,
    plan: Option<PlanSnapshot>,
    subagents: Vec<mitsuro_core::agent::ChildAgentSnapshot>,
    subagent_inspector_messages: Vec<mitsuro_core::ai::types::ModelMessage>,
    skill_slash_items: Vec<slash::SkillSlashItem>,
    skill_origins: Vec<mitsuro_core::skills::SkillOriginSummary>,
    registry_skills: Vec<mitsuro_core::skills::RemoteSkillEntry>,
    extensions: Vec<ExtensionRow>,
    controls: ControlSnapshot,
    pending_clipboard_images: std::collections::HashMap<String, (usize, usize, Vec<u8>)>,
    /// Live ratatui-image protocol for the attachment preview overlay.
    attachment_image: Option<ratatui_image::protocol::StatefulProtocol>,
    /// Key (path or clipboard id) currently loaded into `attachment_image`.
    attachment_image_key: Option<String>,
    graphics: crate::tui_support::graphics::GraphicsContext,
    plugin_dock: crate::tui_v2::plugin_dock::PluginDockManager,
    /// Throttle for background git status polling (context-bar diff chrome).
    last_git_poll: std::time::Instant,
    /// In-flight off-thread git status poll (never blocks `render()`).
    git_poll_rx: Option<oneshot::Receiver<Option<mitsuro_core::git::GitStatusSummary>>>,
    /// Timestamp of last idle Ctrl+C press for double-Ctrl+C quit.
    last_ctrl_c_at: Option<Instant>,
    /// Server-backed HTTP + `/ws/sync` bridge (active by default unless `--local`).
    server_bridge: Option<TuiServerBridge>,
    server_events: Option<mpsc::UnboundedReceiver<TuiServerEvent>>,
    /// Active server-backed session ID (if currently in a server session).
    active_server_session_id: Option<String>,
    /// Last composer text pushed to or received from `/ws/sync` (echo suppression).
    last_synced_composer_text: String,
    /// Directory where the TUI was launched (used for pre-creation draft key & continuity).
    launch_working_dir: String,
}

impl PreviewApp {
    fn preview() -> Self {
        Self {
            state: UiState::preview(CapabilityProfile::detect()),
            layout_engine: LayoutEngine::default(),
            measurements: MeasurementCache::default(),
            last_layout: None,
            transcript_cache: None,
            conversation: ConversationProjection::new("preview-session"),
            next_message_id: 1,
            runtime: None,
            startup_warmup: None,
            loop_events: None,
            loop_input: None,
            compaction: None,
            extension_toggle: None,
            registry_browse: None,
            registry_install: None,
            auth_events: None,
            setup_events: None,
            child_wake_events: None,
            child_progress_events: None,
            update_events: None,
            home: None,
            setup: None,
            sessions: Vec::new(),
            project_entries: Vec::new(),
            processes: Vec::new(),
            plan: None,
            subagents: Vec::new(),
            subagent_inspector_messages: Vec::new(),
            skill_slash_items: Vec::new(),
            skill_origins: Vec::new(),
            registry_skills: Vec::new(),
            extensions: Vec::new(),
            controls: ControlSnapshot::default(),
            pending_clipboard_images: std::collections::HashMap::new(),
            attachment_image: None,
            attachment_image_key: None,
            // Lazy: avoid stdio query in unit tests / headless; detect on first use.
            graphics: crate::tui_support::graphics::GraphicsContext { picker: None },
            plugin_dock: crate::tui_v2::plugin_dock::PluginDockManager::lazy(),
            // Force a first poll shortly after startup.
            last_git_poll: std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(60))
                .unwrap_or_else(std::time::Instant::now),
            git_poll_rx: None,
            last_ctrl_c_at: None,
            server_bridge: None,
            server_events: None,
            active_server_session_id: None,
            last_synced_composer_text: String::new(),
            launch_working_dir: std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| ".".to_owned()),
        }
    }

    async fn initialize() -> Result<Self> {
        let (runtime, auth_events, setup_events, child_wake_events, child_progress_events) =
            RuntimeServices::initialize().await?;
        let ready = runtime.is_ready();
        let home = runtime.home_snapshot();
        let setup = runtime.setup_snapshot().await;
        let processes = runtime.process_snapshot();
        let plan = runtime.plan_snapshot();
        // Heavy filesystem/catalog discovery (file search index, skills/extensions,
        // dock plugin manifests, ROM/core counts) runs off-thread right after frame 1
        // so TUI startup is instant and memory stays lean.
        let startup_warmup = runtime.begin_startup_warmup();
        let plugin_dock = crate::tui_v2::plugin_dock::PluginDockManager::lazy();
        let controls = runtime.controls_snapshot();
        let appearance = runtime.appearance_snapshot();
        let (update_tx, update_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            match mitsuro_core::updater::check_for_updates().await {
                Ok(None) => {
                    let _ = update_tx.send(mitsuro_core::updater::UpdateStatus::UpToDate);
                }
                Ok(Some(info)) => {
                    let _ = update_tx.send(mitsuro_core::updater::UpdateStatus::Available(info));
                }
                Err(error) => {
                    tracing::debug!("Update check failed: {error}");
                    let _ = update_tx.send(mitsuro_core::updater::UpdateStatus::Error(
                        error.to_string(),
                    ));
                }
            }
        });
        let mut app = Self {
            runtime: Some(runtime),
            startup_warmup: Some(startup_warmup),
            auth_events: Some(auth_events),
            setup_events: Some(setup_events),
            child_wake_events: Some(child_wake_events),
            child_progress_events: Some(child_progress_events),
            update_events: Some(update_rx),
            home: Some(home),
            setup: Some(setup),
            processes,
            plan,
            controls,
            plugin_dock,
            ..Self::preview()
        };
        app.state.route = if ready {
            AppRoute::Home
        } else {
            AppRoute::Setup
        };
        if let Some(theme) = appearance.theme {
            app.state.appearance.theme = theme;
        }
        if let Some(motion) = appearance.motion {
            app.state.appearance.motion.preference = motion;
        }
        if ready {
            app.state.appearance.motion.set_active_regions(1);
        }
        Ok(app)
    }

    fn handle_event(&mut self, event: Event) -> Redraw {
        if matches!(self.state.route, AppRoute::Home)
            && self.state.appearance.motion.active_regions() > 0
            && matches!(event, Event::Key(_) | Event::Paste(_))
            && !self.state.splash.settled
        {
            // Skip wordmark stroke-in.
            self.state.splash.settled = true;
            self.state.appearance.motion.set_active_regions(0);
        }
        // Session title edit captures keys until Enter/Esc.
        if self.state.title_edit.active {
            if let Event::Key(key) = &event {
                if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat {
                    return self.handle_title_edit_key(key.code, key.modifiers);
                }
            }
            // Drop mouse/paste noise while renaming.
            return Redraw::None;
        }
        if let Some(handled) = self.handle_question_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if self.setup_flow_active() {
            if let Some(handled) = self.handle_setup_event(&event) {
                return if handled { Redraw::Full } else { Redraw::None };
            }
        }
        if let Some(handled) = self.handle_artifact_inspector_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if let Some(handled) = self.handle_subagent_inspector_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if let Some(handled) = self.handle_device_pairing_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if self.picker_overlay_active() {
            if let Some(handled) = self.handle_picker_event(&event) {
                return if handled { Redraw::Full } else { Redraw::None };
            }
        }
        if let Some(handled) = self.handle_file_search_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if let Some(handled) = self.handle_slash_autocomplete_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if let Some(handled) = self.handle_plugin_dock_event(&event) {
            return if handled { Redraw::Full } else { Redraw::None };
        }
        if matches!(
            &event,
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    && key.code == KeyCode::Tab
                    && key.modifiers.is_empty()
                    && self.state.focus.is_composer()
                    && self.state.composer.text().is_empty()
                    && !matches!(self.state.route, AppRoute::Setup)
        ) {
            self.dispatch(UiAction::Invoke(ActionId::CycleReasoning));
            return Redraw::Full;
        }
        if matches!(
            &event,
            Event::Paste(value)
                if self.state.focus.is_composer()
                    && !matches!(self.state.route, AppRoute::Setup)
                    && crate::tui_support::utils::clipboard::looks_like_non_text_paste(value)
        ) {
            // Binary/garbage paste payload: only fall back to image when there is
            // no usable text (release-copy of stream text must not be shadowed).
            if crate::tui_support::utils::clipboard::read_clipboard_text().is_none() {
                if let Some(image) = crate::tui_support::utils::clipboard::read_clipboard_image() {
                    let id = uuid::Uuid::new_v4().to_string();
                    self.pending_clipboard_images
                        .insert(id.clone(), (image.width, image.height, image.rgba_bytes));
                    self.dispatch(UiAction::ComposerInserted(format!("[clipboard:{id}]")));
                    return Redraw::Full;
                }
            }
            // Drop non-text paste noise rather than inserting replacement chars.
            return Redraw::None;
        }
        // Ctrl+U installs a ready release. Composer kill-to-start stays when
        // no applyable update is showing.
        if matches!(
            &event,
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    && key.modifiers == KeyModifiers::CONTROL
                    && matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U'))
                    && self.state.update.as_ref().is_some_and(|notice| notice.can_apply)
        ) {
            self.dispatch(UiAction::Invoke(ActionId::ApplyUpdate));
            return Redraw::Full;
        }
        // Ctrl+C ergonomics:
        // 1. Non-empty composer -> clear input (preserves ComposerClear)
        // 2. Empty composer + agent actively running -> interrupt active run
        // 3. Empty composer + idle -> double Ctrl+C within 1.5s quits cleanly
        if matches!(
            &event,
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    && key.modifiers == KeyModifiers::CONTROL
                    && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                    && self.state.composer.text().is_empty()
                    && !matches!(self.state.route, AppRoute::Setup)
        ) {
            if matches!(self.state.agent_run, state::AgentRunState::Running) {
                self.last_ctrl_c_at = None;
                if let (Some(bridge), Some(sid)) = (
                    self.server_bridge.as_ref(),
                    self.active_server_session_id.clone(),
                ) {
                    bridge.cancel_session(&sid);
                    let _ = reduce(
                        &mut self.state,
                        UiAction::AgentRunChanged(state::AgentRunState::Idle),
                    );
                    self.sync_motion_regions();
                } else {
                    self.send_loop_input(LoopInput::Cancel);
                }
                return Redraw::Full;
            }
            const DOUBLE_PRESS_WINDOW: Duration = Duration::from_millis(1500);
            if self
                .last_ctrl_c_at
                .is_some_and(|prev| prev.elapsed() <= DOUBLE_PRESS_WINDOW)
            {
                self.dispatch(UiAction::Invoke(ActionId::Quit));
            } else {
                self.last_ctrl_c_at = Some(Instant::now());
            }
            return Redraw::Full;
        }
        // Ctrl+V: system clipboard (text or image), legacy input-bar parity.
        if matches!(
            &event,
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    && key.modifiers == KeyModifiers::CONTROL
                    && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
                    && self.state.focus.is_composer()
                    && !matches!(self.state.route, AppRoute::Setup)
        ) {
            return self.paste_from_system_clipboard();
        }
        let action = match event {
            Event::Mouse(mouse) => return self.handle_mouse(mouse),
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                ActionRegistry::action_for_key(active_context(&self.state), key)
                    .and_then(|action| self.registered_ui_action(action))
                    .or_else(|| composer_key_action(&self.state, key.code, key.modifiers))
            }
            Event::Paste(value)
                if self.state.focus.is_composer()
                    && !matches!(self.state.route, AppRoute::Setup) =>
            {
                Some(UiAction::ComposerInserted(value))
            }
            Event::Resize(width, height) => Some(UiAction::TerminalResized { width, height }),
            Event::FocusGained => Some(UiAction::TerminalFocusChanged(true)),
            Event::FocusLost => Some(UiAction::TerminalFocusChanged(false)),
            _ => None,
        };

        let Some(action) = action else {
            return Redraw::None;
        };

        self.dispatch(action);
        Redraw::Full
    }

    fn paste_from_system_clipboard(&mut self) -> Redraw {
        // Prefer text when present. Image-first caused stale clipboard images to
        // win over freshly release-copied transcript/composer text (macOS often
        // keeps both representations until text fully replaces the pasteboard).
        if let Some(text) = crate::tui_support::utils::clipboard::read_clipboard_text() {
            let prepared = prepare_pasted_composer_text(&text);
            self.dispatch(UiAction::ComposerInserted(prepared));
            return Redraw::Full;
        }
        if let Some(image) = crate::tui_support::utils::clipboard::read_clipboard_image() {
            let id = uuid::Uuid::new_v4().to_string();
            self.pending_clipboard_images
                .insert(id.clone(), (image.width, image.height, image.rgba_bytes));
            self.dispatch(UiAction::ComposerInserted(format!("[clipboard:{id}]")));
            return Redraw::Full;
        }
        Redraw::None
    }

    fn handle_plugin_dock_event(&mut self, event: &Event) -> Option<bool> {
        if self.state.overlay.is_some()
            || !self.state.sidebar_visible
            || !matches!(self.state.focus, FocusTarget::PluginDock)
        {
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.code == KeyCode::Esc {
            return None;
        }
        // Keep global Ctrl shortcuts (Ctrl+Q quit, Ctrl+T toggle sidebar, Ctrl+K palette) working.
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return None;
        }
        self.plugin_dock.set_focused(true);
        let handled = self.plugin_dock.handle_key(*key);
        Some(handled)
    }

    fn sync_plugin_dock_focus(&mut self) {
        let focused = self.state.sidebar_visible
            && self.state.overlay.is_none()
            && matches!(self.state.route, AppRoute::Conversation { .. })
            && (self.state.dock.plugin_focused
                || matches!(self.state.focus, FocusTarget::PluginDock));
        self.plugin_dock.set_focused(focused);
    }

    fn setup_flow_active(&self) -> bool {
        matches!(self.state.route, AppRoute::Setup)
            || self.state.overlay.as_ref().is_some_and(|overlay| {
                matches!(
                    overlay.kind,
                    crate::tui_v2::model::overlay::OverlayKind::Connections
                )
            })
    }

    fn handle_slash_autocomplete_event(&mut self, event: &Event) -> Option<bool> {
        if !self.state.composer.autocomplete_open
            || !self.state.focus.is_composer()
            || self.state.overlay.is_some()
        {
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let shift_char = matches!(key.code, KeyCode::Char(_))
            && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT);
        if !key.modifiers.is_empty() && !shift_char {
            return None;
        }
        let suggestions =
            slash::suggestions_with_skills(self.state.composer.text(), &self.skill_slash_items);
        match key.code {
            KeyCode::Esc => {
                self.state.composer.autocomplete_open = false;
                self.state.composer.autocomplete_selected = 0;
                Some(true)
            }
            KeyCode::Up | KeyCode::Down => {
                self.state.composer.autocomplete_selected = cycle_index(
                    self.state.composer.autocomplete_selected,
                    suggestions.len(),
                    key.code == KeyCode::Down,
                );
                Some(true)
            }
            KeyCode::Tab => {
                if let Some(suggestion) = suggestions.get(self.state.composer.autocomplete_selected)
                {
                    if suggestion.is_skill {
                        let completed = format!("{} ", suggestion.command);
                        self.state.composer.complete_slash(&completed);
                    } else {
                        self.state.composer.complete_slash(&suggestion.command);
                    }
                }
                Some(true)
            }
            KeyCode::Enter => {
                if let Some(suggestion) = suggestions.get(self.state.composer.autocomplete_selected)
                {
                    let command = suggestion.command.clone();
                    self.state.composer.take_text();
                    self.submit_composer(command);
                    return Some(true);
                }
                self.state.composer.autocomplete_open = false;
                None
            }
            _ => None,
        }
    }

    fn handle_file_search_event(&mut self, event: &Event) -> Option<bool> {
        if !self.state.composer.file_search_open
            || !self.state.focus.is_composer()
            || self.state.overlay.is_some()
        {
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let shift_char = matches!(key.code, KeyCode::Char(_))
            && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT);
        if !key.modifiers.is_empty() && !shift_char {
            return None;
        }
        let suggestions = file_search::suggestions(
            &self.project_entries,
            self.state.composer.text(),
            self.state.composer.cursor_byte(),
        );
        match key.code {
            KeyCode::Esc => {
                self.state.composer.file_search_open = false;
                self.state.composer.file_search_selected = 0;
                Some(true)
            }
            KeyCode::Up | KeyCode::Down => {
                self.state.composer.file_search_selected = cycle_index(
                    self.state.composer.file_search_selected,
                    suggestions.len(),
                    key.code == KeyCode::Down,
                );
                Some(true)
            }
            KeyCode::Tab | KeyCode::Enter => {
                if let Some(file) = suggestions.get(self.state.composer.file_search_selected) {
                    self.state.composer.complete_project_entry(file);
                }
                Some(true)
            }
            _ => None,
        }
    }

    fn handle_artifact_inspector_event(&mut self, event: &Event) -> Option<bool> {
        let part_id = self
            .state
            .overlay
            .as_ref()
            .and_then(|overlay| match &overlay.kind {
                OverlayKind::FileArtifactInspector { part_id } => Some(part_id.clone()),
                _ => None,
            })?;
        let viewport = self
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::Overlay)
            })
            .map_or(1, |area| u32::from(area.height.saturating_sub(2).max(1)));
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::PageUp => {
                    self.scroll_artifact(&part_id, ScrollDirection::Backward, viewport);
                    Some(true)
                }
                KeyCode::PageDown => {
                    self.scroll_artifact(&part_id, ScrollDirection::Forward, viewport);
                    Some(true)
                }
                KeyCode::Home => {
                    self.scroll_artifact(&part_id, ScrollDirection::Start, u32::MAX);
                    Some(true)
                }
                KeyCode::End => {
                    self.scroll_artifact(&part_id, ScrollDirection::End, u32::MAX);
                    Some(true)
                }
                _ => None,
            },
            Event::Mouse(mouse) => match mouse.kind {
                crossterm::event::MouseEventKind::ScrollUp => {
                    self.scroll_artifact(&part_id, ScrollDirection::Backward, 3);
                    Some(true)
                }
                crossterm::event::MouseEventKind::ScrollDown => {
                    self.scroll_artifact(&part_id, ScrollDirection::Forward, 3);
                    Some(true)
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn handle_subagent_inspector_event(&mut self, event: &Event) -> Option<bool> {
        let child_id = self
            .state
            .overlay
            .as_ref()
            .and_then(|overlay| match &overlay.kind {
                OverlayKind::SubagentInspector { child_session_id } => {
                    Some(child_session_id.clone())
                }
                _ => None,
            })?;
        let page = self
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::Overlay)
            })
            .map_or(8, |area| area.height.saturating_sub(4).max(1));
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Up | KeyCode::Char('k') if key.modifiers.is_empty() => {
                    self.state.dock.subagent_scroll =
                        self.state.dock.subagent_scroll.saturating_sub(1);
                    Some(true)
                }
                KeyCode::Down | KeyCode::Char('j') if key.modifiers.is_empty() => {
                    self.state.dock.subagent_scroll =
                        self.state.dock.subagent_scroll.saturating_add(1);
                    Some(true)
                }
                KeyCode::PageUp => {
                    self.state.dock.subagent_scroll =
                        self.state.dock.subagent_scroll.saturating_sub(page);
                    Some(true)
                }
                KeyCode::PageDown => {
                    self.state.dock.subagent_scroll =
                        self.state.dock.subagent_scroll.saturating_add(page);
                    Some(true)
                }
                KeyCode::Home => {
                    self.state.dock.subagent_scroll = 0;
                    Some(true)
                }
                KeyCode::End => {
                    self.state.dock.subagent_scroll = u16::MAX / 2;
                    Some(true)
                }
                KeyCode::Char('c') if key.modifiers.is_empty() => {
                    if let Some(snap) = self
                        .subagents
                        .iter()
                        .find(|s| s.child_session_id == child_id)
                    {
                        let text = snap
                            .summary
                            .clone()
                            .unwrap_or_else(|| snap.recent_activity.join("\n"));
                        let _ = crate::tui_support::utils::clipboard::write_clipboard_text(&text);
                    }
                    Some(true)
                }
                KeyCode::Char('x') if key.modifiers.is_empty() => {
                    if let Some(runtime) = self.runtime.as_ref() {
                        let _ = runtime.cancel_subagent(&child_id);
                    }
                    Some(true)
                }
                _ => None,
            },
            Event::Mouse(mouse) => match mouse.kind {
                crossterm::event::MouseEventKind::ScrollUp => {
                    self.state.dock.subagent_scroll =
                        self.state.dock.subagent_scroll.saturating_sub(3);
                    Some(true)
                }
                crossterm::event::MouseEventKind::ScrollDown => {
                    self.state.dock.subagent_scroll =
                        self.state.dock.subagent_scroll.saturating_add(3);
                    Some(true)
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn handle_device_pairing_event(&mut self, event: &Event) -> Option<bool> {
        if !self
            .state
            .overlay
            .as_ref()
            .is_some_and(|o| matches!(o.kind, OverlayKind::DevicePairing))
        {
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind != KeyEventKind::Press {
            return Some(false);
        }
        if key.code == KeyCode::Esc {
            if let Some(bridge) = &self.server_bridge {
                bridge.stop_device_pairing_poll();
            }
            return None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
            if let Some(bridge) = &self.server_bridge {
                bridge.stop_device_pairing_poll();
            }
            return None;
        }
        if !key.modifiers.is_empty() && !matches!(key.code, KeyCode::Char(_)) {
            return Some(false);
        }

        match key.code {
            KeyCode::Char('a' | 'A') | KeyCode::Enter => {
                if let Some(pending_id) = self
                    .state
                    .device_pairing
                    .pending
                    .first()
                    .map(|p| p.id.clone())
                {
                    if let Some(bridge) = &self.server_bridge {
                        self.state.device_pairing.error = None;
                        self.state.device_pairing.notice = Some("Approving pairing…".to_owned());
                        if self.state.device_pairing.invitation_id.as_deref()
                            == Some(pending_id.as_str())
                        {
                            self.state.device_pairing.invitation_id = None;
                            self.state.device_pairing.pair_uri = None;
                            self.state.device_pairing.qr_lines.clear();
                            self.state.device_pairing.expires_at = None;
                        }
                        bridge.approve_device_pairing(pending_id);
                    }
                    return Some(true);
                }
                Some(false)
            }
            KeyCode::Char('d' | 'D') => {
                let target_id = self
                    .state
                    .device_pairing
                    .pending
                    .first()
                    .map(|p| p.id.clone())
                    .or_else(|| self.state.device_pairing.invitation_id.clone());
                if let Some(invitation_id) = target_id {
                    if let Some(bridge) = &self.server_bridge {
                        self.state.device_pairing.error = None;
                        self.state.device_pairing.notice =
                            Some("Pairing request canceled.".to_owned());
                        self.state.device_pairing.invitation_id = None;
                        self.state.device_pairing.pair_uri = None;
                        self.state.device_pairing.qr_lines.clear();
                        self.state.device_pairing.expires_at = None;
                        bridge.cancel_device_pairing(invitation_id);
                    }
                    return Some(true);
                }
                Some(false)
            }
            KeyCode::Char('r' | 'R') => {
                if let Some(bridge) = &self.server_bridge {
                    self.state.device_pairing.loading = true;
                    self.state.device_pairing.error = None;
                    self.state.device_pairing.notice = None;
                    bridge.refresh_device_pairing();
                    bridge.create_device_pairing_invitation();
                }
                Some(true)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let active_len = self
                    .state
                    .device_pairing
                    .devices
                    .iter()
                    .filter(|d| d.revoked_at.is_none())
                    .count();
                if active_len > 0 {
                    let cur = self
                        .state
                        .device_pairing
                        .selected_device
                        .min(active_len - 1);
                    self.state.device_pairing.selected_device = cur.saturating_sub(1);
                }
                Some(true)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let active_len = self
                    .state
                    .device_pairing
                    .devices
                    .iter()
                    .filter(|d| d.revoked_at.is_none())
                    .count();
                if active_len > 0 {
                    let cur = self
                        .state
                        .device_pairing
                        .selected_device
                        .min(active_len - 1);
                    self.state.device_pairing.selected_device = (cur + 1).min(active_len - 1);
                }
                Some(true)
            }
            KeyCode::Char('x' | 'X') => {
                let active_ids: Vec<String> = self
                    .state
                    .device_pairing
                    .devices
                    .iter()
                    .filter(|d| d.revoked_at.is_none())
                    .map(|d| d.id.clone())
                    .collect();
                if !active_ids.is_empty() {
                    let idx = self
                        .state
                        .device_pairing
                        .selected_device
                        .min(active_ids.len() - 1);
                    let device_id = active_ids[idx].clone();
                    if let Some(bridge) = &self.server_bridge {
                        self.state.device_pairing.error = None;
                        self.state.device_pairing.notice = Some("Revoking device…".to_owned());
                        bridge.revoke_paired_device(device_id);
                    }
                    return Some(true);
                }
                Some(false)
            }
            _ => Some(false),
        }
    }

    fn handle_question_event(&mut self, event: &Event) -> Option<bool> {
        // Capture answer keys whenever a question is pending — not only when
        // DecisionDock still has focus. Clicking the transcript/composer used to
        // strand Enter on the wrong surface so "submit" appeared to do nothing.
        if self.state.overlay.is_some() || self.picker_overlay_active() {
            return None;
        }
        let questions = self
            .conversation
            .presentation()
            .pending_interactions
            .first()
            .and_then(|pending| match pending {
                PendingInteraction::Questions(value) => Some(value.clone()),
                _ => None,
            })?;
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let shift_char = matches!(key.code, KeyCode::Char(_))
            && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT);
        if !key.modifiers.is_empty() && !shift_char {
            return None;
        }
        let Some(question) = questions
            .questions
            .get(self.state.decision_dock.current_question)
        else {
            return Some(false);
        };
        let option_count = question.options.len();
        // Ensure chrome reflects where input is going.
        self.state.focus = crate::tui_v2::model::focus::FocusTarget::DecisionDock;
        match key.code {
            KeyCode::Up | KeyCode::Left => {
                self.state.decision_dock.selected_option = cycle_index(
                    self.state.decision_dock.selected_option,
                    option_count,
                    false,
                );
                Some(true)
            }
            KeyCode::Down | KeyCode::Right => {
                self.state.decision_dock.selected_option =
                    cycle_index(self.state.decision_dock.selected_option, option_count, true);
                Some(true)
            }
            KeyCode::Char(character @ '1'..='9') => {
                let index = character.to_digit(10).unwrap_or(1) as usize - 1;
                if index >= option_count {
                    return Some(true);
                }
                self.state.decision_dock.selected_option = index;
                if question.multi_select {
                    // Digit toggles multi options (legacy parity for Space still holds).
                    if self.state.decision_dock.toggled_options.contains(&index) {
                        self.state
                            .decision_dock
                            .toggled_options
                            .retain(|item| *item != index);
                    } else {
                        self.state.decision_dock.toggled_options.push(index);
                    }
                } else {
                    // Single-select: digit commits immediately (legacy parity).
                    self.confirm_question_answer(&questions);
                }
                Some(true)
            }
            KeyCode::Char(' ') if question.multi_select => {
                let selected = self.state.decision_dock.selected_option;
                if self.state.decision_dock.toggled_options.contains(&selected) {
                    self.state
                        .decision_dock
                        .toggled_options
                        .retain(|index| *index != selected);
                } else {
                    self.state.decision_dock.toggled_options.push(selected);
                }
                Some(true)
            }
            KeyCode::Enter => {
                self.confirm_question_answer(&questions);
                Some(true)
            }
            // Swallow bare typing so it does not leak into the composer mid-prompt.
            KeyCode::Char(_) => Some(true),
            _ => None,
        }
    }

    fn confirm_question_answer(
        &mut self,
        pending: &crate::tui_v2::model::conversation::PendingQuestions,
    ) {
        let Some(question) = pending
            .questions
            .get(self.state.decision_dock.current_question)
        else {
            return;
        };
        let answer = if question.multi_select {
            // Enter with nothing toggled: take the focused row so multi-select
            // does not submit an empty answers array and look "broken".
            let indices = if self.state.decision_dock.toggled_options.is_empty() {
                vec![self.state.decision_dock.selected_option]
            } else {
                self.state.decision_dock.toggled_options.clone()
            };
            let labels: Vec<String> = indices
                .iter()
                .filter_map(|index| question.options.get(*index))
                .map(|option| option.label.clone())
                .collect();
            if labels.is_empty() {
                return;
            }
            QuestionAnswer::Multiple(labels)
        } else {
            let Some(option) = question
                .options
                .get(self.state.decision_dock.selected_option)
            else {
                return;
            };
            QuestionAnswer::Single(option.label.clone())
        };
        self.state.decision_dock.answers.push(answer);
        self.state.decision_dock.current_question += 1;
        self.state.decision_dock.selected_option = 0;
        self.state.decision_dock.toggled_options.clear();
        if self.state.decision_dock.current_question < pending.questions.len() {
            return;
        }

        let response = serialize_question_answers(pending, &self.state.decision_dock.answers);
        self.continue_pending_interaction(&pending.tool_call_id, &response);
    }

    fn continue_pending_interaction(&mut self, tool_call_id: &str, response: &str) {
        if let (Some(bridge), Some(sid)) = (
            self.server_bridge.as_ref(),
            self.active_server_session_id.clone(),
        ) {
            let (thinking_level, fast_mode, permission_mode) = self
                .runtime
                .as_ref()
                .map(|rt| {
                    (
                        rt.current_thinking_level_str(),
                        rt.current_fast_mode(),
                        rt.current_permission_mode(),
                    )
                })
                .unwrap_or((
                    "off",
                    false,
                    mitsuro_core::tools::registry::PermissionMode::default(),
                ));
            bridge.send_tool_result(
                &sid,
                tool_call_id.to_owned(),
                response.to_owned(),
                thinking_level,
                fast_mode,
                permission_mode,
            );
            self.conversation.apply_event(LoopEvent::ToolResult {
                id: tool_call_id.to_owned(),
                output: response.to_owned(),
                is_error: false,
            });
            let _ = reduce(
                &mut self.state,
                UiAction::AgentRunChanged(state::AgentRunState::Running),
            );
            self.state.decision_dock = Default::default();
            self.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
            self.sync_motion_regions();
            return;
        }
        if let Some(runtime) = &mut self.runtime {
            match runtime.continue_interaction(tool_call_id, response) {
                Ok(started) => {
                    self.conversation.apply_event(LoopEvent::ToolResult {
                        id: tool_call_id.to_owned(),
                        output: response.to_owned(),
                        is_error: false,
                    });
                    self.loop_events = Some(started.events);
                    self.loop_input = Some(started.input);
                    let _ = reduce(
                        &mut self.state,
                        UiAction::AgentRunChanged(state::AgentRunState::Running),
                    );
                    self.state.decision_dock = Default::default();
                    self.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
                }
                Err(error) => {
                    // Rewind the dock so a failed submit does not leave a blank
                    // bordered shell with current_question past the end.
                    if !self.state.decision_dock.answers.is_empty() {
                        self.state.decision_dock.answers.pop();
                        self.state.decision_dock.current_question =
                            self.state.decision_dock.answers.len();
                        self.state.decision_dock.selected_option = 0;
                        self.state.decision_dock.toggled_options.clear();
                    }
                    self.state.focus = crate::tui_v2::model::focus::FocusTarget::DecisionDock;
                    self.conversation.apply_event(LoopEvent::Error {
                        error: error.to_string(),
                    });
                }
            }
        } else {
            self.conversation.apply_event(LoopEvent::ToolResult {
                id: tool_call_id.to_owned(),
                output: response.to_owned(),
                is_error: false,
            });
            self.state.decision_dock = Default::default();
            self.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
        }
    }

    fn picker_overlay_active(&self) -> bool {
        self.state.overlay.as_ref().is_some_and(|overlay| {
            matches!(
                overlay.kind,
                OverlayKind::SessionPicker
                    | OverlayKind::CommandPalette
                    | OverlayKind::ModelPicker
                    | OverlayKind::Help
                    | OverlayKind::Processes
                    | OverlayKind::ExtensionsCenter
                    | OverlayKind::ThemeAppearance
            )
        })
    }

    fn handle_picker_event(&mut self, event: &Event) -> Option<bool> {
        let kind = self.state.overlay.as_ref()?.kind.clone();
        if matches!(kind, OverlayKind::Help) {
            return None;
        }
        let filterable = matches!(
            kind,
            OverlayKind::SessionPicker
                | OverlayKind::CommandPalette
                | OverlayKind::ModelPicker
                | OverlayKind::ExtensionsCenter
        );
        if let Event::Paste(value) = event {
            if filterable {
                self.state.picker.query.push_str(value);
                self.state.picker.selected = 0;
                return Some(true);
            }
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let shift_char = matches!(key.code, KeyCode::Char(_))
            && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT);
        if !key.modifiers.is_empty() && !shift_char {
            return None;
        }
        match key.code {
            KeyCode::Tab if matches!(kind, OverlayKind::ExtensionsCenter) => {
                self.state.picker.extensions_tab = self.state.picker.extensions_tab.next();
                self.state.picker.selected = 0;
                self.state.picker.error = None;
                self.state.picker.status_notice = None;
                if self.state.picker.extensions_tab == state::ExtensionsTab::Registry
                    && self.registry_skills.is_empty()
                    && self.registry_browse.is_none()
                {
                    if let Some(runtime) = &self.runtime {
                        self.registry_browse = Some(runtime.begin_registry_browse(false));
                        self.state.picker.registry_loading = true;
                    }
                }
                Some(true)
            }
            KeyCode::Up | KeyCode::Down => {
                let count = self.picker_item_count(&kind);
                self.state.picker.selected =
                    cycle_index(self.state.picker.selected, count, key.code == KeyCode::Down);
                Some(true)
            }
            KeyCode::Backspace if filterable => {
                self.state.picker.query.pop();
                self.state.picker.selected = 0;
                self.state.picker.error = None;
                Some(true)
            }
            KeyCode::Char(character) if filterable => {
                self.state.picker.query.push(character);
                self.state.picker.selected = 0;
                self.state.picker.error = None;
                Some(true)
            }
            KeyCode::Enter => {
                match kind {
                    OverlayKind::SessionPicker => self.open_selected_session(),
                    OverlayKind::CommandPalette => self.run_selected_command(),
                    OverlayKind::ModelPicker => self.select_picker_model(),
                    OverlayKind::ThemeAppearance => self.apply_selected_appearance(),
                    OverlayKind::Processes => self.stop_selected_process(),
                    OverlayKind::ExtensionsCenter => self.toggle_selected_extension(),
                    _ => {}
                }
                Some(true)
            }
            _ => None,
        }
    }

    fn picker_item_count(&self, kind: &OverlayKind) -> usize {
        match kind {
            OverlayKind::SessionPicker => crate::tui_v2::components::session_picker::filtered(
                &self.sessions,
                &self.state.picker.query,
            )
            .count(),
            OverlayKind::CommandPalette => {
                crate::tui_v2::components::command_palette::filtered(&self.state.picker.query).len()
            }
            OverlayKind::ModelPicker => self.setup.as_ref().map_or(0, |setup| {
                crate::tui_v2::components::model_picker::filtered(setup, &self.state.picker.query)
                    .len()
            }),
            OverlayKind::Processes => self.processes.len(),
            OverlayKind::ExtensionsCenter => match self.state.picker.extensions_tab {
                state::ExtensionsTab::Installed => {
                    crate::tui_v2::components::service_inspector::filtered_extensions(
                        &self.extensions,
                        &self.state.picker.query,
                    )
                    .len()
                }
                state::ExtensionsTab::Roots => self.skill_origins.len(),
                state::ExtensionsTab::Registry => {
                    crate::tui_v2::components::service_inspector::filtered_registry(
                        &self.registry_skills,
                        &self.state.picker.query,
                    )
                    .len()
                }
            },
            OverlayKind::ThemeAppearance => {
                crate::tui_v2::components::service_inspector::THEMES.len()
                    + crate::tui_v2::components::service_inspector::MOTION.len()
            }
            _ => 0,
        }
    }

    fn stop_selected_process(&mut self) {
        let selected = self.processes.get(self.state.picker.selected).cloned();
        let Some(process) = selected else {
            return;
        };
        if !process.active {
            self.state.picker.error = Some(format!(
                "{} is already {}.",
                process.command, process.status
            ));
            return;
        }
        let result = self
            .runtime
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| runtime.stop_process(&process.id));
        match result {
            Ok(()) => {
                if let Some(runtime) = &self.runtime {
                    self.processes = runtime.process_snapshot();
                }
                self.state.picker.error = None;
            }
            Err(error) => self.state.picker.error = Some(error.to_string()),
        }
    }

    fn toggle_selected_extension(&mut self) {
        match self.state.picker.extensions_tab {
            state::ExtensionsTab::Roots => {
                let Some(origin) = self.skill_origins.get(self.state.picker.selected).cloned()
                else {
                    return;
                };
                let target_enabled = !origin.root_enabled;
                let result = self
                    .runtime
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                    .and_then(|runtime| {
                        runtime.toggle_skill_origin(&origin.origin, target_enabled)
                    });
                match result {
                    Ok(()) => {
                        if let Some(runtime) = &self.runtime {
                            self.extensions =
                                futures::executor::block_on(runtime.extension_snapshot());
                            self.skill_slash_items = runtime.skill_slash_items();
                            self.skill_origins = runtime.skill_origins_snapshot();
                        }
                        self.state.picker.error = None;
                        self.state.picker.status_notice = Some(format!(
                            "Root '{}' {}.",
                            origin.origin,
                            if target_enabled { "unmuted" } else { "muted" }
                        ));
                    }
                    Err(error) => self.state.picker.error = Some(error.to_string()),
                }
                return;
            }
            state::ExtensionsTab::Registry => {
                if self.registry_install.is_some() {
                    self.state.picker.error =
                        Some("Wait for the current skill install to finish.".to_owned());
                    return;
                }
                let selected_entry =
                    crate::tui_v2::components::service_inspector::filtered_registry(
                        &self.registry_skills,
                        &self.state.picker.query,
                    )
                    .get(self.state.picker.selected)
                    .copied()
                    .cloned();
                let Some(entry) = selected_entry else {
                    return;
                };
                let Some(runtime) = &self.runtime else {
                    self.state.picker.error = Some("Runtime services are unavailable.".to_owned());
                    return;
                };
                let spec = format!("{}/{}", entry.repo, entry.path);
                self.registry_install = Some(runtime.begin_registry_install(spec));
                self.state.picker.error = None;
                self.state.picker.status_notice = Some(format!("Installing '{}'…", entry.name));
                return;
            }
            state::ExtensionsTab::Installed => {}
        }

        let extension = crate::tui_v2::components::service_inspector::filtered_extensions(
            &self.extensions,
            &self.state.picker.query,
        )
        .get(self.state.picker.selected)
        .copied()
        .cloned();
        let Some(extension) = extension else {
            return;
        };
        if self.extension_toggle.is_some() {
            self.state.picker.error = Some("Wait for the current extension action.".to_owned());
            return;
        }
        if extension.category == "MCP" {
            let result = self
                .runtime
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                .and_then(|runtime| runtime.begin_mcp_toggle(&extension));
            match result {
                Ok(receiver) => {
                    if let Some(row) = self
                        .extensions
                        .iter_mut()
                        .find(|r| r.category == "MCP" && r.id == extension.id)
                    {
                        row.status = if extension.enabled {
                            "disconnecting"
                        } else {
                            "connecting"
                        }
                        .to_owned();
                    }
                    self.extension_toggle = Some(receiver);
                    self.state.picker.error = None;
                }
                Err(error) => self.state.picker.error = Some(error.to_string()),
            }
            return;
        }
        let result = self
            .runtime
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| runtime.toggle_extension(&extension));
        match result {
            Ok(()) => {
                if let Some(runtime) = &self.runtime {
                    self.extensions = futures::executor::block_on(runtime.extension_snapshot());
                    self.skill_slash_items = runtime.skill_slash_items();
                    self.skill_origins = runtime.skill_origins_snapshot();
                }
                self.state.picker.error = None;
                let count = crate::tui_v2::components::service_inspector::filtered_extensions(
                    &self.extensions,
                    &self.state.picker.query,
                )
                .len();
                self.state.picker.selected =
                    self.state.picker.selected.min(count.saturating_sub(1));
            }
            Err(error) => self.state.picker.error = Some(error.to_string()),
        }
    }

    async fn finish_extension_toggle(&mut self, result: Result<(), String>) {
        if let Some(runtime) = &mut self.runtime {
            self.extensions = runtime.refresh_extension_runtime().await;
            self.skill_slash_items = runtime.skill_slash_items();
            self.skill_origins = runtime.skill_origins_snapshot();
        }
        let count = crate::tui_v2::components::service_inspector::filtered_extensions(
            &self.extensions,
            &self.state.picker.query,
        )
        .len();
        self.state.picker.selected = self.state.picker.selected.min(count.saturating_sub(1));
        self.state.picker.error = result.err();
    }

    fn finish_registry_browse(
        &mut self,
        result: Result<Vec<mitsuro_core::skills::RemoteSkillEntry>, String>,
    ) {
        self.state.picker.registry_loading = false;
        match result {
            Ok(entries) => {
                self.registry_skills = entries;
                self.state.picker.error = None;
                let count = crate::tui_v2::components::service_inspector::filtered_registry(
                    &self.registry_skills,
                    &self.state.picker.query,
                )
                .len();
                self.state.picker.selected =
                    self.state.picker.selected.min(count.saturating_sub(1));
            }
            Err(error) => {
                self.state.picker.error = Some(format!("Registry browse failed: {error}"));
            }
        }
    }

    async fn finish_registry_install(
        &mut self,
        result: Result<mitsuro_core::skills::InstalledSkillReport, String>,
    ) {
        match result {
            Ok(report) => {
                if let Some(runtime) = &self.runtime {
                    self.extensions = runtime.extension_snapshot().await;
                    self.skill_slash_items = runtime.skill_slash_items();
                    self.skill_origins = runtime.skill_origins_snapshot();
                }
                for entry in &mut self.registry_skills {
                    if entry.name.eq_ignore_ascii_case(&report.name) {
                        entry.installed = true;
                    }
                }
                self.state.picker.error = None;
                self.state.picker.status_notice = Some(format!(
                    "Installed '{}' ({} files) — invoke with /{}",
                    report.name, report.files_written, report.name
                ));
            }
            Err(error) => {
                self.state.picker.status_notice = None;
                self.state.picker.error = Some(format!("Install failed: {error}"));
            }
        }
    }

    fn run_selected_command(&mut self) {
        let action = crate::tui_v2::components::command_palette::filtered(&self.state.picker.query)
            .get(self.state.picker.selected)
            .map(|definition| definition.id);
        let Some(action) = action else {
            return;
        };
        if let Some(overlay_id) = self.state.overlay.as_ref().map(|overlay| overlay.id) {
            let _ = reduce(&mut self.state, UiAction::OverlayClosed(overlay_id));
        }
        self.dispatch(UiAction::Invoke(action));
    }

    fn select_picker_model(&mut self) {
        let choice = self.setup.as_ref().and_then(|setup| {
            crate::tui_v2::components::model_picker::filtered(setup, &self.state.picker.query)
                .get(self.state.picker.selected)
                .map(|choice| {
                    (
                        choice.provider.id,
                        choice.model.key.clone(),
                        choice.model.label.clone(),
                    )
                })
        });
        let Some((provider, key, label)) = choice else {
            return;
        };
        let result = self
            .runtime
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| {
                runtime.activate_provider(provider);
                runtime.select_model(&key)
            });
        match result {
            Ok(()) => {
                if let Some(setup) = &mut self.setup {
                    setup.selected_model = Some(label);
                }
                if let Some(runtime) = &self.runtime {
                    self.home = Some(runtime.home_snapshot());
                    self.controls = runtime.controls_snapshot();
                }
                if let Some(overlay_id) = self.state.overlay.as_ref().map(|overlay| overlay.id) {
                    let _ = reduce(&mut self.state, UiAction::OverlayClosed(overlay_id));
                }
            }
            Err(error) => self.state.picker.error = Some(error.to_string()),
        }
    }

    fn apply_selected_appearance(&mut self) {
        let theme_count = crate::tui_v2::components::service_inspector::THEMES.len();
        if let Some(theme) = crate::tui_v2::components::service_inspector::THEMES
            .get(self.state.picker.selected)
            .copied()
        {
            self.dispatch(UiAction::ThemeChanged(theme));
            return;
        }
        if let Some(preference) = crate::tui_v2::components::service_inspector::MOTION
            .get(self.state.picker.selected.saturating_sub(theme_count))
            .copied()
        {
            self.dispatch(UiAction::MotionPreferenceChanged(preference));
        }
    }

    fn open_session_by_id(&mut self, session_id: &str) {
        if let Some(bridge) = &self.server_bridge {
            bridge.load_session(session_id);
            return;
        }
        let result = self
            .runtime
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| runtime.open_session(session_id));
        match result {
            Ok(loaded) => self.apply_loaded_session(loaded),
            Err(error) => {
                tracing::warn!(%error, session_id, "Failed to resume requested TUI session");
            }
        }
    }

    fn open_selected_session(&mut self) {
        let selected = crate::tui_v2::components::session_picker::filtered(
            &self.sessions,
            &self.state.picker.query,
        )
        .nth(self.state.picker.selected)
        .map(|session| session.session_id.clone());
        let Some(session_id) = selected else {
            return;
        };
        if let Some(bridge) = &self.server_bridge {
            self.state.overlay = None;
            bridge.load_session(&session_id);
            return;
        }
        let result = self
            .runtime
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| runtime.open_session(&session_id));
        match result {
            Ok(loaded) => self.apply_loaded_session(loaded),
            Err(error) => self.state.picker.error = Some(error.to_string()),
        }
    }

    fn apply_loaded_session(&mut self, loaded: LoadedSession) {
        if let Some(runtime) = &self.runtime {
            self.controls = runtime.controls_snapshot();
            // open_session already set current_session_id (+ working_dir) —
            // reload goal/plan, subagents, and project index for the dock / chrome.
            self.plan = runtime.plan_snapshot();
            self.subagents = runtime.subagent_snapshots_for_current_session();
            self.project_entries = runtime.project_entry_snapshot();
        } else {
            self.plan = None;
            self.subagents.clear();
        }
        self.subagent_inspector_messages.clear();
        self.conversation =
            ConversationProjection::from_model_messages(&loaded.session_id, &loaded.messages);
        if let Some(recovery) = &loaded.recovery {
            self.conversation.merge_recovery(recovery);
        }
        self.conversation.set_title(Some(loaded.title));
        // Context-used bar is driven by metadata.usage; rebuild from sessions.token_count
        // since history load does not re-emit Usage loop events.
        self.conversation
            .set_usage_from_token_count(loaded.token_count);
        let has_pending = !self
            .conversation
            .presentation()
            .pending_interactions
            .is_empty();
        let _ = reduce(
            &mut self.state,
            UiAction::RouteChanged(AppRoute::Conversation {
                session_id: SessionId::from_canonical(&loaded.session_id),
            }),
        );
        self.state.decision_dock = Default::default();
        self.state.dock.plan_scroll = 0;
        // Force git + context chrome refresh for the reopened session's cwd.
        self.last_git_poll = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(60))
            .unwrap_or_else(std::time::Instant::now);
        self.refresh_workspace_chrome();
        self.state.focus = if has_pending {
            crate::tui_v2::model::focus::FocusTarget::DecisionDock
        } else {
            crate::tui_v2::model::focus::FocusTarget::Composer
        };
    }

    fn handle_setup_event(&mut self, event: &Event) -> Option<bool> {
        if let Event::Paste(value) = event {
            if matches!(
                self.state.setup.step,
                SetupStep::Credential | SetupStep::OAuthPasteCode
            ) {
                self.state.composer.insert(value);
                return Some(true);
            }
            return Some(false);
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let setup = self.setup.as_ref()?;
        let in_text_entry = matches!(
            self.state.setup.step,
            SetupStep::Credential | SetupStep::OAuthPasteCode
        );
        if in_text_entry {
            if key.modifiers == KeyModifiers::CONTROL
                || key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            {
                let (width, rows) = self.composer_layout_metrics();
                return match key.code {
                    KeyCode::Char('u') | KeyCode::Char('U') => {
                        self.state.composer.clear_to_line_start();
                        Some(true)
                    }
                    KeyCode::Char('w') | KeyCode::Char('W') => {
                        self.state.composer.delete_previous_word();
                        Some(true)
                    }
                    KeyCode::Char('a') | KeyCode::Char('A') => {
                        self.state.composer.move_to_line_start_width(width, rows);
                        Some(true)
                    }
                    KeyCode::Char('e') | KeyCode::Char('E') => {
                        self.state.composer.move_to_line_end_width(width, rows);
                        Some(true)
                    }
                    KeyCode::Char('v') | KeyCode::Char('V') => {
                        if let Some(text) =
                            crate::tui_support::utils::clipboard::read_clipboard_text()
                        {
                            self.state.composer.insert(text.trim());
                            Some(true)
                        } else {
                            Some(false)
                        }
                    }
                    _ => None,
                };
            }
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
            {
                return None;
            }
            let (width, rows) = self.composer_layout_metrics();
            return match key.code {
                KeyCode::Esc => {
                    let single_method = setup
                        .providers
                        .get(self.state.setup.provider_index)
                        .is_some_and(|provider| provider.auth_methods.len() <= 1);
                    self.state.setup.step = if single_method {
                        SetupStep::Provider
                    } else {
                        SetupStep::AuthMethod
                    };
                    self.state.setup.error = None;
                    self.state.setup.oauth_message = None;
                    self.state.setup.oauth_url = None;
                    self.state.setup.device_code = None;
                    self.state.composer.take_text();
                    Some(true)
                }
                KeyCode::Backspace => {
                    self.state.composer.backspace();
                    Some(true)
                }
                KeyCode::Left => {
                    self.state.composer.move_left_width(width, rows);
                    Some(true)
                }
                KeyCode::Right => {
                    self.state.composer.move_right_width(width, rows);
                    Some(true)
                }
                KeyCode::Home => {
                    self.state.composer.move_to_line_start_width(width, rows);
                    Some(true)
                }
                KeyCode::End => {
                    self.state.composer.move_to_line_end_width(width, rows);
                    Some(true)
                }
                KeyCode::Char(character) => {
                    self.state.composer.insert(&character.to_string());
                    Some(true)
                }
                KeyCode::Enter => {
                    self.advance_setup_flow();
                    Some(true)
                }
                _ => None,
            };
        }

        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return None;
        }
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                let forward = key.code == KeyCode::Down;
                match self.state.setup.step {
                    SetupStep::Provider => {
                        self.state.setup.provider_index = cycle_index(
                            self.state.setup.provider_index,
                            setup.providers.len(),
                            forward,
                        );
                    }
                    SetupStep::AuthMethod => {
                        let count = setup
                            .providers
                            .get(self.state.setup.provider_index)
                            .map_or(0, |provider| provider.auth_methods.len());
                        self.state.setup.auth_method_index =
                            cycle_index(self.state.setup.auth_method_index, count, forward);
                    }
                    SetupStep::Model => {
                        let count = setup
                            .providers
                            .get(self.state.setup.provider_index)
                            .map_or(0, |provider| provider.models.len());
                        self.state.setup.model_index =
                            cycle_index(self.state.setup.model_index, count, forward);
                    }
                    SetupStep::Credential
                    | SetupStep::OAuthWaiting
                    | SetupStep::OAuthPasteCode
                    | SetupStep::CatalogLoading => {}
                }
                Some(true)
            }
            KeyCode::Esc if self.state.setup.step != SetupStep::Provider => {
                let single_method = setup
                    .providers
                    .get(self.state.setup.provider_index)
                    .is_some_and(|provider| provider.auth_methods.len() <= 1);
                self.state.setup.step = match self.state.setup.step {
                    SetupStep::AuthMethod | SetupStep::Model => SetupStep::Provider,
                    SetupStep::Credential
                    | SetupStep::OAuthWaiting
                    | SetupStep::OAuthPasteCode
                    | SetupStep::CatalogLoading => {
                        if single_method {
                            SetupStep::Provider
                        } else {
                            SetupStep::AuthMethod
                        }
                    }
                    SetupStep::Provider => SetupStep::Provider,
                };
                self.state.setup.error = None;
                self.state.setup.oauth_message = None;
                self.state.setup.oauth_url = None;
                self.state.setup.device_code = None;
                self.state.composer.take_text();
                Some(true)
            }
            KeyCode::Char('e' | 'E')
                if matches!(
                    self.state.setup.step,
                    SetupStep::Provider | SetupStep::Model
                ) =>
            {
                self.begin_edit_selected_provider();
                Some(true)
            }
            KeyCode::Char('d' | 'D') if self.state.setup.step == SetupStep::Provider => {
                self.disconnect_selected_provider();
                Some(true)
            }
            KeyCode::Char('r' | 'R')
                if matches!(
                    self.state.setup.step,
                    SetupStep::Provider | SetupStep::Model
                ) =>
            {
                self.refresh_selected_provider_catalog();
                Some(true)
            }
            KeyCode::Enter => {
                self.advance_setup_flow();
                Some(true)
            }
            KeyCode::Char(_) | KeyCode::Backspace => Some(true),
            _ => None,
        }
    }

    fn begin_edit_selected_provider(&mut self) {
        let Some(provider) = self
            .setup
            .as_ref()
            .and_then(|setup| setup.providers.get(self.state.setup.provider_index))
            .cloned()
        else {
            return;
        };
        self.state.setup.error = None;
        self.state.setup.oauth_message = None;
        self.state.composer.take_text();
        if provider.id.is_local() {
            self.state.setup.selected_auth_method =
                Some(mitsuro_core::auth::AuthMethod::LocalEndpoint);
            if let Some(prefill) = self
                .runtime
                .as_ref()
                .and_then(|runtime| runtime.default_or_saved_local_input(provider.id))
                .or_else(|| provider.id.default_base_url().map(ToOwned::to_owned))
            {
                self.state.composer.insert(&prefill);
            }
            self.state.setup.step = SetupStep::Credential;
        } else {
            self.state.setup.auth_method_index = 0;
            self.state.setup.step = SetupStep::AuthMethod;
        }
    }

    fn disconnect_selected_provider(&mut self) {
        let Some(provider) = self
            .setup
            .as_ref()
            .and_then(|setup| setup.providers.get(self.state.setup.provider_index))
            .cloned()
        else {
            return;
        };
        if !provider.connected {
            return;
        }
        let Some(runtime) = self.runtime.as_mut() else {
            if let Some(setup) = self.setup.as_mut() {
                if let Some(entry) = setup.providers.get_mut(self.state.setup.provider_index) {
                    entry.connected = false;
                    if entry.id.is_local() {
                        entry.models.clear();
                    }
                }
            }
            self.state.setup.error = None;
            return;
        };
        match runtime.disconnect_provider(provider.id) {
            Ok(()) => {
                self.setup = Some(futures::executor::block_on(runtime.setup_snapshot()));
                self.home = Some(runtime.home_snapshot());
                self.controls = runtime.controls_snapshot();
                self.state.setup.error = None;
            }
            Err(error) => {
                self.state.setup.error = Some(error.to_string());
            }
        }
    }

    fn refresh_selected_provider_catalog(&mut self) {
        let Some(provider) = self
            .setup
            .as_ref()
            .and_then(|setup| setup.providers.get(self.state.setup.provider_index))
            .cloned()
        else {
            return;
        };
        if !provider.connected {
            return;
        }
        let loading = self
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.begin_catalog_refresh(provider.id));
        if loading {
            self.state.setup.error = None;
            self.state.setup.oauth_message = Some(format!("Refreshing {} models…", provider.label));
            self.state.setup.step = SetupStep::CatalogLoading;
        }
    }

    fn advance_setup_flow(&mut self) {
        let Some(setup) = self.setup.as_mut() else {
            return;
        };
        let Some(provider) = setup
            .providers
            .get(self.state.setup.provider_index)
            .cloned()
        else {
            return;
        };
        self.state.setup.error = None;
        match self.state.setup.step {
            SetupStep::Provider => {
                if provider.connected {
                    if let Some(runtime) = &mut self.runtime {
                        runtime.activate_provider(provider.id);
                    }
                    if provider.models.is_empty() {
                        let loading = self
                            .runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.begin_catalog_refresh(provider.id));
                        if loading {
                            self.state.setup.oauth_message =
                                Some(format!("Refreshing {} models…", provider.label));
                            self.state.setup.step = SetupStep::CatalogLoading;
                            self.state.setup.model_index = 0;
                            return;
                        }
                    }
                }
                self.state.setup.step = if provider.connected {
                    SetupStep::Model
                } else {
                    SetupStep::AuthMethod
                };
                self.state.setup.auth_method_index = 0;
                self.state.setup.model_index = 0;
            }
            SetupStep::AuthMethod => {
                let Some(method) = provider
                    .auth_methods
                    .get(self.state.setup.auth_method_index)
                    .copied()
                else {
                    self.state.setup.error =
                        Some("No authentication methods are available.".to_owned());
                    return;
                };
                self.state.setup.selected_auth_method = Some(method);
                if method == mitsuro_core::auth::AuthMethod::ApiKey {
                    self.state.setup.step = SetupStep::Credential;
                    return;
                }
                if method == mitsuro_core::auth::AuthMethod::LocalEndpoint {
                    self.state.composer.take_text();
                    if let Some(default_url) = self
                        .runtime
                        .as_ref()
                        .and_then(|runtime| runtime.default_or_saved_local_input(provider.id))
                        .or_else(|| provider.id.default_base_url().map(ToOwned::to_owned))
                    {
                        self.state.composer.insert(&default_url);
                    }
                    self.state.setup.step = SetupStep::Credential;
                    return;
                }
                let result = self
                    .runtime
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                    .and_then(|runtime| runtime.start_oauth_flow(provider.id, method));
                match result {
                    Ok(OAuthStart::Waiting) => {
                        self.state.setup.step = SetupStep::OAuthWaiting;
                        self.state.setup.oauth_message =
                            Some("Waiting for secure authorization…".to_owned());
                    }
                    Ok(OAuthStart::PasteCode { authorization_url }) => {
                        self.state.setup.step = SetupStep::OAuthPasteCode;
                        self.state.setup.oauth_message = Some(
                            "Authorize in the browser, then paste the returned code.".to_owned(),
                        );
                        self.state.setup.oauth_url = Some(authorization_url);
                    }
                    Err(error) => self.state.setup.error = Some(error.to_string()),
                }
            }
            SetupStep::Credential => {
                let credential = self.state.composer.take_text();
                let result = self
                    .runtime
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                    .and_then(|runtime| runtime.connect_provider(provider.id, credential));
                match result {
                    Ok(()) => {
                        if let Some(provider) =
                            setup.providers.get_mut(self.state.setup.provider_index)
                        {
                            provider.connected = true;
                        }
                        let loading = self
                            .runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.begin_catalog_refresh(provider.id));
                        self.state.setup.step = if loading {
                            self.state.setup.oauth_message =
                                Some("Loading models for this account…".to_owned());
                            SetupStep::CatalogLoading
                        } else {
                            SetupStep::Model
                        };
                    }
                    Err(error) => self.state.setup.error = Some(error.to_string()),
                }
            }
            SetupStep::OAuthPasteCode => {
                let code = self.state.composer.take_text();
                let result = self
                    .runtime
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                    .and_then(|runtime| runtime.submit_anthropic_oauth_code(provider.id, code));
                match result {
                    Ok(()) => {
                        self.state.setup.step = SetupStep::OAuthWaiting;
                        self.state.setup.oauth_message =
                            Some("Exchanging the authorization code…".to_owned());
                    }
                    Err(error) => self.state.setup.error = Some(error.to_string()),
                }
            }
            SetupStep::OAuthWaiting => {}
            SetupStep::CatalogLoading => {}
            SetupStep::Model => {
                let Some(model) = provider.models.get(self.state.setup.model_index) else {
                    self.state.setup.error =
                        Some("No models are available for this provider.".to_owned());
                    return;
                };
                let result = self
                    .runtime
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                    .and_then(|runtime| runtime.select_model(&model.key));
                match result {
                    Ok(()) => {
                        setup.selected_model = Some(model.label.clone());
                        if let Some(runtime) = &self.runtime {
                            self.home = Some(runtime.home_snapshot());
                            self.controls = runtime.controls_snapshot();
                        }
                        self.refresh_workspace_chrome();
                        self.state.setup = Default::default();
                        if let Some(overlay) = self.state.overlay.as_ref() {
                            let overlay_id = overlay.id;
                            let _ = reduce(&mut self.state, UiAction::OverlayClosed(overlay_id));
                        }
                        if matches!(self.state.route, AppRoute::Setup) {
                            let _ = reduce(&mut self.state, UiAction::RouteChanged(AppRoute::Home));
                            self.state.appearance.motion.set_active_regions(1);
                        }
                    }
                    Err(error) => self.state.setup.error = Some(error.to_string()),
                }
            }
        }
    }

    fn registered_ui_action(&self, action: ActionId) -> Option<UiAction> {
        if matches!(self.state.route, AppRoute::Setup)
            && matches!(action, ActionId::Submit | ActionId::InsertNewline)
        {
            return None;
        }
        let decision = match action {
            ActionId::ApproveDecision => Some(DecisionAction::Approve),
            ActionId::DenyDecision => Some(DecisionAction::Deny),
            ActionId::InspectDecision => Some(DecisionAction::Inspect),
            ActionId::ActivateDecision => Some(self.state.decision_dock.focused_action),
            _ => None,
        };
        match decision {
            Some(action) => self
                .conversation
                .presentation()
                .pending_interactions
                .first()
                .map(decision_target)
                .map(|target| UiAction::DecisionRequested { target, action }),
            None => Some(UiAction::Invoke(action)),
        }
    }

    fn handle_mouse(&mut self, event: crossterm::event::MouseEvent) -> Redraw {
        let Some(layout) = self.last_layout.as_ref() else {
            return Redraw::None;
        };
        let drag = self.state.mouse.scrollbar_drag.clone();
        let selecting_composer = self.state.mouse.selecting_composer;
        let resolution = resolve_mouse_with_drag(layout, event, drag.as_ref(), selecting_composer);
        match resolution {
            Some(MouseResolution::Action(action)) => {
                self.state.mouse.clear_selection();
                self.state.mouse.scrollbar_drag = None;
                let action = match action {
                    UiAction::Invoke(action) => self.registered_ui_action(action),
                    action => Some(action),
                };
                let Some(action) = action else {
                    return Redraw::None;
                };
                self.dispatch(action);
                Redraw::Full
            }
            Some(MouseResolution::Scroll { region, rows }) => {
                let direction = if rows < 0 {
                    ScrollDirection::Backward
                } else {
                    ScrollDirection::Forward
                };
                let amount = rows.unsigned_abs();
                match region {
                    crate::tui_v2::layout::snapshot::ScrollRegionId::Transcript => {
                        self.scroll_transcript(direction, amount);
                    }
                    crate::tui_v2::layout::snapshot::ScrollRegionId::Artifact(part_id) => {
                        self.scroll_artifact(&part_id, direction, amount);
                    }
                    crate::tui_v2::layout::snapshot::ScrollRegionId::Overlay(_) => {
                        self.scroll_overlay_picker(direction);
                    }
                    crate::tui_v2::layout::snapshot::ScrollRegionId::PlanDock => {
                        self.state.focus = FocusTarget::PlanDock;
                        self.state.dock.plugin_focused = false;
                        let (content, visible) = self.plan_dock_scroll_metrics();
                        let delta = if matches!(direction, ScrollDirection::Backward) {
                            -(amount as i32)
                        } else {
                            amount as i32
                        };
                        self.state.dock.scroll_plan(delta, content, visible);
                    }
                    crate::tui_v2::layout::snapshot::ScrollRegionId::PluginDock => {
                        self.state.focus = FocusTarget::PluginDock;
                        self.state.dock.plugin_focused = true;
                        self.sync_plugin_dock_focus();
                        let delta = if matches!(direction, ScrollDirection::Backward) {
                            -(amount as i32)
                        } else {
                            amount as i32
                        };
                        self.plugin_dock.handle_scroll(delta);
                    }
                    crate::tui_v2::layout::snapshot::ScrollRegionId::Composer => {
                        self.state.focus = FocusTarget::Composer;
                        let (width, visible) = self.composer_layout_metrics();
                        let delta = if matches!(direction, ScrollDirection::Backward) {
                            -(amount as isize)
                        } else {
                            amount as isize
                        };
                        self.state.composer.scroll_viewport(delta, width, visible);
                    }
                    crate::tui_v2::layout::snapshot::ScrollRegionId::ComposerAssist => {
                        self.state.focus = FocusTarget::Composer;
                        let steps = amount.max(1) as usize;
                        let forward = matches!(direction, ScrollDirection::Forward);
                        self.nudge_assist_selection(forward, steps);
                    }
                }
                Redraw::Full
            }
            Some(MouseResolution::OpenLink(url)) => {
                self.state.mouse.clear_selection();
                let _ = webbrowser::open(&url);
                Redraw::None
            }
            Some(MouseResolution::SelectionStart(point)) => {
                // Click-drag selection: do not steal layout-heavy focus changes.
                self.state.mouse.begin_selection(point);
                self.state.mouse.edge_scroll.clear();
                Redraw::Light
            }
            Some(MouseResolution::SelectionDrag { point, column, row }) => {
                if !self.state.mouse.selecting {
                    return Redraw::None;
                }
                self.state.mouse.position = Some((column, row));
                let changed = self
                    .state
                    .mouse
                    .selection
                    .as_ref()
                    .is_none_or(|selection| selection.end != point);
                self.state.mouse.drag_selection(point);
                // Edge zone while drag-selecting the stream (legacy TUI parity).
                let scrolled = self.nudge_transcript_edge_scroll_for_selection(column, row);
                if scrolled || changed {
                    if scrolled {
                        Redraw::Full
                    } else {
                        Redraw::Light
                    }
                } else {
                    Redraw::None
                }
            }
            Some(MouseResolution::SelectionEnd) => {
                self.state.mouse.edge_scroll.clear();
                if self.state.mouse.scrollbar_drag.take().is_some() {
                    return Redraw::None;
                }
                if self.state.mouse.selecting_composer {
                    self.state.mouse.selecting_composer = false;
                    if let Some((lo, hi)) = self.state.mouse.composer_selection_ordered() {
                        if lo != hi {
                            let end = inclusive_end_boundary(self.state.composer.text(), hi);
                            let text = self.state.composer.text();
                            let start = text.floor_char_boundary(lo.min(text.len()));
                            if start < end {
                                let selected = text[start..end].to_owned();
                                let _ = crate::tui_support::utils::clipboard::write_clipboard_text(
                                    &selected,
                                );
                                // Keep buffer selection so typing replaces the range.
                                self.state.composer.set_selection(start, end);
                            }
                        } else {
                            self.state.composer.clear_selection();
                        }
                    }
                    self.state.mouse.composer_selection = None;
                    return Redraw::Light;
                }
                if !self.state.mouse.selecting {
                    return Redraw::None;
                }
                self.state.mouse.selecting = false;
                // Release-to-copy: write visible selected stream text, then clear.
                if let Some(text) = self.selected_transcript_text() {
                    let _ = crate::tui_support::utils::clipboard::write_clipboard_text(&text);
                }
                // Drop highlight after copy so the next click is clean.
                self.state.mouse.clear_selection();
                Redraw::Light
            }
            Some(MouseResolution::ComposerClick { column, row }) => {
                self.state.mouse.selection = None;
                self.state.mouse.selecting = false;
                self.state.mouse.scrollbar_drag = None;
                self.state.dock.plugin_focused = false;
                self.state.focus = FocusTarget::Composer;
                self.sync_plugin_dock_focus();
                // Prefer opening a bracket attachment preview when clicking a chip.
                if self.try_open_composer_attachment_at(column, row) {
                    return Redraw::Full;
                }
                let byte = self.composer_byte_from_click(column, row);
                self.state.composer.clear_selection();
                self.state.composer.set_cursor_byte(byte);
                self.state.mouse.begin_composer_selection(byte);
                Redraw::Full
            }
            Some(MouseResolution::ComposerSelectionDrag { column, row }) => {
                if !self.state.mouse.selecting_composer {
                    return Redraw::None;
                }
                self.state.mouse.position = Some((column, row));
                let scrolled = self.nudge_composer_edge_scroll_for_selection(column, row);
                // After an edge pan, re-hit with the (possibly) scrolled viewport.
                let byte = self.composer_byte_from_click(column, row);
                let changed = self
                    .state
                    .mouse
                    .composer_selection
                    .is_none_or(|(_, end)| end != byte);
                // Selection drag must not force follow-cursor pan (that fights edge scroll).
                self.state.composer.buffer.set_cursor(byte);
                self.state.mouse.drag_composer_selection(byte);
                if let Some((start, end)) = self.state.mouse.composer_selection {
                    self.state.composer.set_selection(start, end);
                }
                if scrolled || changed {
                    if scrolled {
                        Redraw::Full
                    } else {
                        Redraw::Light
                    }
                } else {
                    Redraw::None
                }
            }
            Some(MouseResolution::ScrollbarJump { region, y }) => {
                self.state.mouse.clear_selection();
                self.state.mouse.scrollbar_drag = Some(region.clone());
                self.jump_scrollbar(&region, y);
                Redraw::Full
            }
            Some(MouseResolution::ScrollbarDrag { region, y }) => {
                self.jump_scrollbar(&region, y);
                Redraw::Full
            }
            Some(MouseResolution::ScrollbarEnd) => {
                self.state.mouse.scrollbar_drag = None;
                Redraw::None
            }
            Some(MouseResolution::Hover { position, link }) => {
                let changed = self.state.mouse.position != Some(position)
                    || self.state.mouse.hover_link != link;
                self.state.mouse.position = Some(position);
                self.state.mouse.hover_link = link;
                // Hover never forces a layout pass.
                let _ = changed;
                Redraw::None
            }
            Some(MouseResolution::EditSessionTitle) => {
                self.start_title_edit();
                Redraw::Full
            }
            Some(MouseResolution::ComposerAssistClick { column: _, row }) => {
                self.state.focus = FocusTarget::Composer;
                self.click_assist_row(row);
                Redraw::Full
            }
            Some(MouseResolution::SessionDockClick { column: _, row }) => {
                self.state.mouse.clear_selection();
                self.state.mouse.scrollbar_drag = None;
                self.state.dock.plugin_focused = false;
                if let Some(child_id) = self.hit_test_session_dock_subagent(row) {
                    self.open_subagent_inspector(child_id);
                } else {
                    self.dispatch(UiAction::FocusChanged(FocusTarget::PlanDock));
                }
                self.sync_plugin_dock_focus();
                Redraw::Full
            }
            Some(MouseResolution::PluginDockClick { column, row }) => {
                self.state.mouse.clear_selection();
                self.state.mouse.scrollbar_drag = None;
                self.state.focus = FocusTarget::PluginDock;
                self.state.dock.plugin_focused = true;
                self.sync_plugin_dock_focus();
                if matches!(
                    self.plugin_dock.handle_click(column, row),
                    crate::tui_v2::plugin_dock::DockClickOutcome::ReturnToComposer
                ) {
                    self.state.dock.plugin_focused = false;
                    self.state.focus = FocusTarget::Composer;
                    self.sync_plugin_dock_focus();
                }
                Redraw::Full
            }
            None => Redraw::None,
        }
    }

    fn nudge_assist_selection(&mut self, forward: bool, steps: usize) {
        if self.state.composer.autocomplete_open {
            let total =
                slash::suggestions_with_skills(self.state.composer.text(), &self.skill_slash_items)
                    .len();
            if total == 0 {
                return;
            }
            let mut idx = self.state.composer.autocomplete_selected;
            for _ in 0..steps {
                idx = cycle_index(idx, total, forward);
            }
            self.state.composer.autocomplete_selected = idx;
            return;
        }
        if self.state.composer.file_search_open {
            let total = file_search::suggestions(
                &self.project_entries,
                self.state.composer.text(),
                self.state.composer.cursor_byte(),
            )
            .len();
            if total == 0 {
                return;
            }
            let mut idx = self.state.composer.file_search_selected;
            for _ in 0..steps {
                idx = cycle_index(idx, total, forward);
            }
            self.state.composer.file_search_selected = idx;
        }
    }

    fn click_assist_row(&mut self, screen_y: u16) {
        let Some(area) = self.last_layout.as_ref().and_then(|layout| {
            layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerAutocomplete)
        }) else {
            return;
        };
        if self.state.composer.autocomplete_open {
            let suggestions =
                slash::suggestions_with_skills(self.state.composer.text(), &self.skill_slash_items);
            let selected = self.state.composer.autocomplete_selected;
            if let Some(index) = crate::tui_v2::components::slash_autocomplete::index_at_y(
                area,
                screen_y,
                suggestions.len(),
                selected,
            ) {
                self.state.composer.autocomplete_selected = index;
                if let Some(suggestion) = suggestions.get(index) {
                    let command = suggestion.command.clone();
                    self.state.composer.take_text();
                    self.submit_composer(command);
                }
            }
            return;
        }
        if self.state.composer.file_search_open {
            let matches = file_search::suggestions(
                &self.project_entries,
                self.state.composer.text(),
                self.state.composer.cursor_byte(),
            );
            let selected = self.state.composer.file_search_selected;
            if let Some(index) = crate::tui_v2::components::file_search::index_at_y(
                area,
                screen_y,
                matches.len(),
                selected,
            ) {
                self.state.composer.file_search_selected = index;
                if let Some(entry) = matches.get(index) {
                    self.state.composer.complete_project_entry(entry);
                }
            }
        }
    }

    fn start_title_edit(&mut self) {
        if !matches!(self.state.route, AppRoute::Conversation { .. }) {
            return;
        }
        let current = self.conversation.presentation().metadata.title.clone();
        self.state.title_edit.start(current.as_deref());
    }

    fn handle_title_edit_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Redraw {
        match code {
            KeyCode::Enter => {
                self.save_title_edit();
                Redraw::Full
            }
            KeyCode::Esc => {
                self.state.title_edit.cancel();
                Redraw::Full
            }
            KeyCode::Backspace => {
                self.state.title_edit.backspace();
                Redraw::Full
            }
            KeyCode::Char(ch)
                if !modifiers.contains(KeyModifiers::CONTROL)
                    && !modifiers.contains(KeyModifiers::ALT)
                    && !modifiers.contains(KeyModifiers::SUPER) =>
            {
                self.state.title_edit.insert_char(ch);
                Redraw::Full
            }
            _ => Redraw::None,
        }
    }

    fn save_title_edit(&mut self) {
        let Some(title) = self.state.title_edit.finish() else {
            return;
        };
        self.conversation.set_title(Some(title.clone()));
        if let AppRoute::Conversation { session_id } = &self.state.route {
            if let Some(bridge) = &self.server_bridge {
                bridge.update_session_title(session_id.as_str(), title);
            } else if let Some(runtime) = self.runtime.as_ref() {
                let _ = runtime.update_session_title(session_id.as_str(), &title);
            }
        }
    }

    /// Refresh git diff + agent context chrome for the top context bar.
    fn refresh_workspace_chrome(&mut self) {
        // Agent context fill from last usage event + selected model window.
        let used = self
            .conversation
            .presentation()
            .metadata
            .usage
            .as_ref()
            .map(|usage| {
                usage
                    .total_tokens
                    .max(usage.prompt_tokens)
                    .max(usage.input_tokens)
            })
            .unwrap_or(0);
        let max = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.context_window())
            .unwrap_or(0);
        self.state.workspace.context_used = used;
        self.state.workspace.context_max = max;

        // Drain any completed off-thread git status poll without blocking render().
        if let Some(rx) = self.git_poll_rx.as_mut() {
            match rx.try_recv() {
                Ok(Some(status)) => {
                    self.state.workspace.git_additions =
                        u32::try_from(status.worktree_additions).unwrap_or(u32::MAX);
                    self.state.workspace.git_deletions =
                        u32::try_from(status.worktree_deletions).unwrap_or(u32::MAX);
                    if let Some(home) = self.home.as_mut() {
                        if home.branch.as_deref() != status.branch.as_deref() {
                            home.branch = status.branch;
                        }
                    }
                    self.git_poll_rx = None;
                }
                Ok(None) | Err(oneshot::error::TryRecvError::Closed) => {
                    self.state.workspace.git_additions = 0;
                    self.state.workspace.git_deletions = 0;
                    self.git_poll_rx = None;
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }

        // Kick off a background git status poll at most once every 2s when idle.
        const GIT_POLL: std::time::Duration = std::time::Duration::from_secs(2);
        if self.git_poll_rx.is_some() || self.last_git_poll.elapsed() < GIT_POLL {
            return;
        }
        self.last_git_poll = std::time::Instant::now();
        let cwd = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.working_dir().to_path_buf())
            .or_else(|| std::env::current_dir().ok());
        let Some(cwd) = cwd else {
            return;
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let (tx, rx) = oneshot::channel();
            self.git_poll_rx = Some(rx);
            handle.spawn_blocking(move || {
                let status = mitsuro_core::git::status(&cwd).ok().flatten();
                let _ = tx.send(status);
            });
        }
    }

    /// Content width and visible rows inside the composer surface (post-border).
    fn composer_layout_metrics(&self) -> (usize, usize) {
        if let Some(field) = self.last_layout.as_ref().and_then(|layout| {
            layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
        }) {
            let width = usize::from(field.width.saturating_sub(2).max(1));
            let visible = usize::from(field.height.saturating_sub(2).max(1));
            return (width, visible);
        }
        crate::tui_v2::app::state::ComposerUiState::layout_metrics(
            self.state.viewport.0,
            self.state.viewport.1,
        )
    }

    /// Content rows and visible rows for the top session dock (for wheel scroll clamp).
    fn plan_dock_scroll_metrics(&self) -> (u16, u16) {
        let Some(area) = self.last_layout.as_ref().and_then(|layout| {
            layout
                .region(crate::tui_v2::layout::snapshot::LayoutRegionId::PlanDock)
                .or_else(|| {
                    layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::Inspector)
                })
        }) else {
            return (0, 1);
        };
        // paint_dock_panel Full border consumes 2 rows / 2 cols.
        let inner_w = area.width.saturating_sub(2).max(1);
        let visible = area.height.saturating_sub(2).max(1);
        let theme = crate::tui_v2::presentation::theme::SemanticTheme::resolve(
            self.state.appearance.theme,
            self.state.capability.color_depth,
        );
        let data = crate::tui_v2::components::service_inspector::SessionDockData {
            home: self.home.as_ref(),
            controls: &self.controls,
            metadata: Some(&self.conversation.presentation().metadata),
            plan: self.plan.as_ref(),
            subagents: &self.subagents,
        };
        // If content overflows, a scrollbar column is reserved — match render.
        let provisional = crate::tui_v2::components::service_inspector::session_dock_content_rows(
            &data,
            &self.state,
            self.state.capability.glyph_mode,
            theme,
            inner_w,
        );
        let width = if provisional > visible {
            inner_w.saturating_sub(1).max(1)
        } else {
            inner_w
        };
        let content = crate::tui_v2::components::service_inspector::session_dock_content_rows(
            &data,
            &self.state,
            self.state.capability.glyph_mode,
            theme,
            width,
        );
        (content, visible)
    }

    fn hit_test_session_dock_subagent(&self, screen_y: u16) -> Option<String> {
        let area = self.last_layout.as_ref().and_then(|layout| {
            layout
                .region(crate::tui_v2::layout::snapshot::LayoutRegionId::PlanDock)
                .or_else(|| {
                    layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::Inspector)
                })
        })?;
        let theme = crate::tui_v2::presentation::theme::SemanticTheme::resolve(
            self.state.appearance.theme,
            self.state.capability.color_depth,
        );
        let data = crate::tui_v2::components::service_inspector::SessionDockData {
            home: self.home.as_ref(),
            controls: &self.controls,
            metadata: Some(&self.conversation.presentation().metadata),
            plan: self.plan.as_ref(),
            subagents: &self.subagents,
        };
        crate::tui_v2::components::service_inspector::session_dock_hit_subagent(
            area,
            screen_y,
            self.state.dock.plan_scroll,
            &data,
            &self.state,
            self.state.capability,
            theme,
        )
    }

    fn open_subagent_inspector(&mut self, child_session_id: String) {
        self.state.dock.subagent_scroll = 0;
        self.subagent_inspector_messages = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.load_subagent_messages(&child_session_id))
            .unwrap_or_default();
        self.dispatch(UiAction::OverlayOpened(OverlayKind::SubagentInspector {
            child_session_id,
        }));
    }

    fn composer_byte_from_click(&self, column: u16, row: u16) -> usize {
        let Some(field) = self.last_layout.as_ref().and_then(|layout| {
            layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
        }) else {
            return self.state.composer.cursor_byte();
        };
        // Content sits inside the surface border.
        let content_x = field.x.saturating_add(1);
        let content_y = field.y.saturating_add(1);
        if column < content_x || row < content_y {
            return self.state.composer.cursor_byte();
        }
        let rel_col = usize::from(column.saturating_sub(content_x));
        let rel_row = usize::from(row.saturating_sub(content_y));
        let (width, visible) = self.composer_layout_metrics();
        self.state
            .composer
            .byte_from_visual(rel_col, rel_row, width, visible)
    }

    fn try_open_composer_attachment_at(&mut self, column: u16, row: u16) -> bool {
        let byte = self.composer_byte_from_click(column, row);
        let text = self.state.composer.text().to_owned();
        let Some((start, end, inner)) = bracket_ref_at_byte(&text, byte) else {
            return false;
        };
        let _ = (start, end);
        let preview = if let Some(id) = inner.strip_prefix("clipboard:") {
            if let Some((width, height, rgba)) = self.pending_clipboard_images.get(id) {
                let (width, height, rgba) = (*width, *height, rgba.clone());
                match crate::tui_support::utils::clipboard::save_clipboard_image_preview(
                    width, height, &rgba, id,
                ) {
                    Ok(path) => AttachmentPreview {
                        title: "Clipboard image".to_owned(),
                        kind_label: "Clipboard image".to_owned(),
                        detail: format!("{width}×{height} px · {} bytes", rgba.len()),
                        body: format!(
                            "Pasted image ready for the next send.\nSaved preview: {}",
                            path.display()
                        ),
                        image_path: Some(path),
                    },
                    Err(error) => AttachmentPreview {
                        title: format!("clipboard:{id}"),
                        kind_label: "Clipboard image".to_owned(),
                        detail: format!("{width}×{height} px"),
                        body: format!(
                            "Image is attached for the next send.\nPreview failed: {error}"
                        ),
                        image_path: None,
                    },
                }
            } else {
                AttachmentPreview {
                    title: format!("clipboard:{id}"),
                    kind_label: "Clipboard image".to_owned(),
                    detail: "missing".to_owned(),
                    body: "This clipboard attachment is no longer in memory.".to_owned(),
                    image_path: None,
                }
            }
        } else {
            let path = if inner.starts_with("~/") {
                dirs_next_home().map(|home| home.join(inner.trim_start_matches("~/")))
            } else {
                None
            }
            .unwrap_or_else(|| std::path::PathBuf::from(&inner));
            attachment_preview_for_path(&path, &inner)
        };
        self.load_attachment_image(&preview);
        self.state.attachment_preview = Some(preview);
        self.dispatch(UiAction::OverlayOpened(
            crate::tui_v2::model::overlay::OverlayKind::AttachmentPreview,
        ));
        true
    }

    fn ensure_graphics(&mut self) {
        if self.graphics.picker.is_none() {
            self.graphics = crate::tui_support::graphics::GraphicsContext::detect();
        }
    }

    fn load_attachment_image(&mut self, preview: &AttachmentPreview) {
        let Some(path) = preview.image_path.as_ref() else {
            self.attachment_image = None;
            self.attachment_image_key = None;
            return;
        };
        let key = path.display().to_string();
        if self.attachment_image_key.as_deref() == Some(key.as_str())
            && self.attachment_image.is_some()
        {
            return;
        }
        self.ensure_graphics();
        let Some(picker) = self.graphics.picker.as_ref() else {
            self.attachment_image = None;
            self.attachment_image_key = None;
            return;
        };
        match image::open(path) {
            Ok(img) => {
                self.attachment_image = Some(picker.new_resize_protocol(img));
                self.attachment_image_key = Some(key);
            }
            Err(_) => {
                self.attachment_image = None;
                self.attachment_image_key = None;
            }
        }
    }

    fn jump_scrollbar(&mut self, region: &crate::tui_v2::layout::snapshot::ScrollRegionId, y: u16) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        match region {
            crate::tui_v2::layout::snapshot::ScrollRegionId::Transcript => {
                let Some(area) = layout
                    .region(crate::tui_v2::layout::snapshot::LayoutRegionId::TranscriptScrollbar)
                else {
                    return;
                };
                let total = layout.transcript.total_height;
                let visible = u32::from(layout.transcript.viewport.height);
                let offset = crate::tui_v2::components::scrollbars::offset_from_track_y(
                    area, y, total, visible,
                );
                let maximum = total.saturating_sub(visible);
                self.state.transcript.scroll_rows = offset.min(maximum);
                self.state.transcript.follow_live = offset >= maximum;
                if self.state.transcript.follow_live {
                    self.state.transcript.unseen_parts = 0;
                }
            }
            crate::tui_v2::layout::snapshot::ScrollRegionId::Composer => {
                self.state.focus = FocusTarget::Composer;
                let Some(area) = layout
                    .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerScrollbar)
                else {
                    return;
                };
                let (width, visible) = self.composer_layout_metrics();
                let total = self.state.composer.visual_row_count(width) as u32;
                let visible_u32 = visible as u32;
                let offset = crate::tui_v2::components::scrollbars::offset_from_track_y(
                    area,
                    y,
                    total,
                    visible_u32,
                );
                self.state
                    .composer
                    .set_viewport_offset(offset as usize, width, visible);
            }
            crate::tui_v2::layout::snapshot::ScrollRegionId::ComposerAssist => {
                self.state.focus = FocusTarget::Composer;
                let Some(area) = layout
                    .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerAutocomplete)
                else {
                    return;
                };
                // Jump selection proportionally along the panel body.
                let body = ratatui::layout::Rect {
                    x: area.x,
                    y: area.y.saturating_add(1),
                    width: area.width,
                    height: area.height.saturating_sub(4).max(1),
                };
                let total = if self.state.composer.autocomplete_open {
                    slash::suggestions_with_skills(
                        self.state.composer.text(),
                        &self.skill_slash_items,
                    )
                    .len()
                } else if self.state.composer.file_search_open {
                    file_search::suggestions(
                        &self.project_entries,
                        self.state.composer.text(),
                        self.state.composer.cursor_byte(),
                    )
                    .len()
                } else {
                    0
                };
                if total == 0 {
                    return;
                }
                let offset = crate::tui_v2::components::scrollbars::offset_from_track_y(
                    body,
                    y,
                    total as u32,
                    u32::from(body.height.max(1)),
                ) as usize;
                let index = offset.min(total.saturating_sub(1));
                if self.state.composer.autocomplete_open {
                    self.state.composer.autocomplete_selected = index;
                } else if self.state.composer.file_search_open {
                    self.state.composer.file_search_selected = index;
                }
            }
            crate::tui_v2::layout::snapshot::ScrollRegionId::Artifact(part_id) => {
                let part_id = part_id.clone();
                let Some(area) = layout
                    .region(crate::tui_v2::layout::snapshot::LayoutRegionId::FullScreenArtifact)
                else {
                    return;
                };
                let total = self
                    .state
                    .artifacts
                    .get(&part_id)
                    .map(|artifact| artifact.inner_scroll.saturating_add(u32::from(area.height)))
                    .unwrap_or(u32::from(area.height));
                let offset = crate::tui_v2::components::scrollbars::offset_from_track_y(
                    area,
                    y,
                    total.max(u32::from(area.height)),
                    u32::from(area.height),
                );
                if let Some(artifact) = self.state.artifacts.get_mut(&part_id) {
                    artifact.inner_scroll = offset;
                    artifact.follow_live = false;
                    self.state.bump_artifacts_version();
                }
            }
            _ => {}
        }
    }

    fn scroll_overlay_picker(&mut self, direction: ScrollDirection) {
        let Some(kind) = self
            .state
            .overlay
            .as_ref()
            .map(|overlay| overlay.kind.clone())
        else {
            return;
        };
        let delta: isize = match direction {
            ScrollDirection::Backward | ScrollDirection::Start => -1,
            ScrollDirection::Forward | ScrollDirection::End => 1,
        };
        if matches!(kind, OverlayKind::Connections) {
            if let Some(setup) = self.setup.as_ref() {
                match self.state.setup.step {
                    SetupStep::Provider if !setup.providers.is_empty() => {
                        let max = setup.providers.len().saturating_sub(1);
                        self.state.setup.provider_index = self
                            .state
                            .setup
                            .provider_index
                            .saturating_add_signed(delta)
                            .min(max);
                    }
                    SetupStep::Model => {
                        if let Some(provider) = setup.providers.get(self.state.setup.provider_index)
                        {
                            let max = provider.models.len().saturating_sub(1);
                            self.state.setup.model_index = self
                                .state
                                .setup
                                .model_index
                                .saturating_add_signed(delta)
                                .min(max);
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        let count = self.picker_item_count(&kind);
        if count == 0 {
            self.state.picker.selected = 0;
            return;
        }
        self.state.picker.selected = self
            .state
            .picker
            .selected
            .saturating_add_signed(delta)
            .min(count.saturating_sub(1));
    }

    fn selected_transcript_text(&self) -> Option<String> {
        let selection = self.state.mouse.selection.as_ref()?;
        if selection.is_empty_range() {
            return None;
        }
        let start = &selection.start;
        let end = &selection.end;

        // Prefer measured rows — their source offsets match selection hit-testing
        // (including agent markdown, which is *not* raw measurement_text).
        if let Some(measured) = self.transcript_cache.as_ref().map(|c| &c.measured) {
            if start.part_id == end.part_id {
                let part = measured
                    .iter()
                    .find(|part| part.key.part_id == start.part_id)?;
                return Some(slice_measured_inclusive(
                    part,
                    start.source_offset,
                    end.source_offset,
                ))
                .filter(|text| !text.is_empty());
            }

            let start_idx = measured
                .iter()
                .position(|part| part.key.part_id == start.part_id)?;
            let end_idx = measured
                .iter()
                .position(|part| part.key.part_id == end.part_id)?;
            let (lo_idx, hi_idx, lo_off, hi_off) = if start_idx <= end_idx {
                (start_idx, end_idx, start.source_offset, end.source_offset)
            } else {
                (end_idx, start_idx, end.source_offset, start.source_offset)
            };
            let mut out = String::new();
            for (index, part) in measured.iter().enumerate() {
                if index < lo_idx || index > hi_idx {
                    continue;
                }
                if !out.is_empty() {
                    out.push('\n');
                }
                if index == lo_idx && index == hi_idx {
                    out.push_str(&slice_measured_inclusive(part, lo_off, hi_off));
                } else if index == lo_idx {
                    out.push_str(&slice_measured_from(part, lo_off));
                } else if index == hi_idx {
                    out.push_str(&slice_measured_until_inclusive(part, hi_off));
                } else {
                    out.push_str(&measured_plain_text(part));
                }
            }
            return (!out.is_empty()).then_some(out);
        }

        // Fallback when measurements aren't cached yet (rare — pre-first paint).
        let display = self
            .transcript_cache
            .as_ref()
            .map(|c| c.display.clone())
            .unwrap_or_else(|| {
                ConversationDisplayList::build(
                    self.conversation.presentation(),
                    &self.state.artifacts,
                    self.state.viewport.1.max(16),
                )
            });
        if start.part_id == end.part_id {
            let part = display.parts.iter().find(|part| part.id == start.part_id)?;
            return Some(slice_inclusive(
                &part.measurement_text,
                start.source_offset,
                end.source_offset,
            ))
            .filter(|text| !text.is_empty());
        }
        let start_idx = display
            .parts
            .iter()
            .position(|part| part.id == start.part_id)?;
        let end_idx = display
            .parts
            .iter()
            .position(|part| part.id == end.part_id)?;
        let (lo_idx, hi_idx, lo_off, hi_off) = if start_idx <= end_idx {
            (start_idx, end_idx, start.source_offset, end.source_offset)
        } else {
            (end_idx, start_idx, end.source_offset, start.source_offset)
        };
        let mut out = String::new();
        for (index, part) in display.parts.iter().enumerate() {
            if index < lo_idx || index > hi_idx {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            if index == lo_idx && index == hi_idx {
                out.push_str(&slice_inclusive(&part.measurement_text, lo_off, hi_off));
            } else if index == lo_idx {
                let start = part.measurement_text.floor_char_boundary(lo_off);
                out.push_str(&part.measurement_text[start..]);
            } else if index == hi_idx {
                let end = inclusive_end_boundary(&part.measurement_text, hi_off);
                out.push_str(&part.measurement_text[..end]);
            } else {
                out.push_str(&part.measurement_text);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    fn dispatch(&mut self, action: UiAction) {
        self.preserve_trigger_row(&action);
        let effects = reduce(&mut self.state, action);
        self.apply_effects(effects);
        self.sync_plugin_dock_focus();
    }

    fn preserve_trigger_row(&mut self, action: &UiAction) {
        let part_id = match action {
            UiAction::ArtifactActivated(part_id) => Some(part_id),
            UiAction::Invoke(ActionId::ActivateFocused | ActionId::ToggleFullscreen) => {
                self.state.transcript.selected_part.as_ref()
            }
            _ => None,
        };
        let Some((transcript, part)) = self.last_layout.as_ref().and_then(|layout| {
            layout
                .transcript
                .parts
                .iter()
                .find(|part| Some(&part.part_id) == part_id)
                .map(|part| (&layout.transcript, part))
        }) else {
            return;
        };
        self.state.transcript.pending_anchor =
            Some(crate::tui_v2::layout::anchor::TranscriptAnchor::new(
                part.part_id.clone(),
                part.source_rows.start,
                part.visible_rect.y.saturating_sub(transcript.viewport.y),
            ));
        self.state.transcript.follow_live = false;
    }

    fn apply_effects(&mut self, effects: Vec<UiEffect>) {
        for effect in effects {
            match effect {
                UiEffect::SubmitComposer => {
                    let text = self.state.composer.take_text();
                    if text.trim().is_empty() {
                        continue;
                    }
                    self.submit_composer(text);
                }
                UiEffect::InsertComposerNewline => self.state.composer.insert("\n"),
                UiEffect::Scroll {
                    target: ScrollTarget::Transcript,
                    direction,
                    amount,
                } => {
                    let rows = match amount {
                        ScrollAmount::Page => self.last_layout.as_ref().map_or(1, |layout| {
                            u32::from(layout.transcript.viewport.height.max(1))
                        }),
                        ScrollAmount::Edge => u32::MAX,
                    };
                    self.scroll_transcript(direction, rows);
                }
                UiEffect::Scroll {
                    target: ScrollTarget::FocusedArtifact,
                    direction,
                    amount,
                } => {
                    let Some(part_id) = self.state.transcript.selected_part.clone() else {
                        continue;
                    };
                    let rows = match amount {
                        ScrollAmount::Page => self.last_layout.as_ref().map_or(1, |layout| {
                            u32::from(
                                layout
                                    .region(crate::tui_v2::layout::snapshot::LayoutRegionId::FullScreenArtifact)
                                    .map_or(1, |area| area.height.saturating_sub(2).max(1)),
                            )
                        }),
                        ScrollAmount::Edge => u32::MAX,
                    };
                    self.scroll_artifact(&part_id, direction, rows);
                }
                UiEffect::ResolveDecision { target, action } => {
                    self.resolve_decision(target, action);
                }
                UiEffect::PrepareOverlay { id, kind } => {
                    if matches!(kind, OverlayKind::Connections) {
                        self.state.setup.step = SetupStep::Provider;
                        self.state.setup.error = None;
                        self.state.setup.oauth_message = None;
                        self.state.setup.oauth_url = None;
                        self.state.setup.device_code = None;
                        self.state.setup.selected_auth_method = None;
                        self.state.composer.take_text();
                    }
                    if matches!(kind, OverlayKind::SessionPicker) {
                        if let Some(bridge) = &self.server_bridge {
                            bridge.refresh_sessions();
                        } else if let Some(runtime) = &self.runtime {
                            self.sessions = runtime.session_snapshot();
                        }
                    }
                    if matches!(kind, OverlayKind::Processes) {
                        if let Some(runtime) = &self.runtime {
                            self.processes = runtime.process_snapshot();
                        }
                    }
                    if matches!(kind, OverlayKind::PlanGoal) {
                        if let Some(runtime) = &self.runtime {
                            self.plan = runtime.plan_snapshot();
                        }
                    }
                    if matches!(kind, OverlayKind::ExtensionsCenter) {
                        self.state.picker.status_notice = None;
                        if let Some(runtime) = &self.runtime {
                            self.extensions =
                                futures::executor::block_on(runtime.extension_snapshot());
                            self.skill_slash_items = runtime.skill_slash_items();
                            self.skill_origins = runtime.skill_origins_snapshot();
                        }
                    }
                    if matches!(kind, OverlayKind::DevicePairing) {
                        self.state.device_pairing.error = None;
                        self.state.device_pairing.notice = None;
                        if let Some(bridge) = &self.server_bridge {
                            self.state.device_pairing.loading = true;
                            bridge.refresh_device_pairing();
                            bridge.create_device_pairing_invitation();
                        } else {
                            self.state.device_pairing.loading = false;
                            self.state.device_pairing.error = Some(
                                "Connect to a running mitsuro serve instance (launch without --local) to pair a phone."
                                    .to_owned(),
                            );
                        }
                    }
                    let _ = reduce(
                        &mut self.state,
                        UiAction::OverlayPhaseChanged {
                            id,
                            phase: crate::tui_v2::model::overlay::OverlayPhase::Ready,
                        },
                    );
                }
                UiEffect::PersistPreference(preference) => {
                    let result = self
                        .runtime
                        .as_ref()
                        .map_or(Ok(()), |runtime| match preference {
                            PersistedUiPreference::Motion(motion) => runtime.persist_motion(motion),
                            PersistedUiPreference::Theme(theme) => runtime.persist_theme(theme),
                        });
                    if let Err(error) = result {
                        self.conversation.apply_event(LoopEvent::Error {
                            error: format!("Could not save appearance preference: {error}"),
                        });
                    }
                }
                UiEffect::MoveInteractiveFocus(direction) => {
                    self.move_interactive_focus(direction);
                }
                UiEffect::CopyFocused => self.copy_focused(),
                UiEffect::InterruptAgentRun => {
                    if let (Some(bridge), Some(sid)) = (
                        self.server_bridge.as_ref(),
                        self.active_server_session_id.clone(),
                    ) {
                        bridge.cancel_session(&sid);
                        let _ = reduce(
                            &mut self.state,
                            UiAction::AgentRunChanged(state::AgentRunState::Idle),
                        );
                        self.sync_motion_regions();
                    } else {
                        self.send_loop_input(LoopInput::Cancel);
                    }
                }
                UiEffect::ToggleCanonicalWorkMode => {
                    if let Some(runtime) = &mut self.runtime {
                        let mode = runtime.toggle_work_mode();
                        self.conversation.apply_event(LoopEvent::ModeChange {
                            mode: mode.to_string(),
                            reason: Some("user".to_owned()),
                        });
                    }
                }
                UiEffect::CycleCanonicalReasoning => {
                    if let Some(runtime) = &mut self.runtime {
                        self.controls = runtime.cycle_reasoning();
                    }
                }
                UiEffect::ToggleCanonicalFastMode => {
                    if let Some(runtime) = &mut self.runtime {
                        self.controls = runtime.toggle_fast_mode();
                    }
                }
                UiEffect::ToggleCanonicalPermissionMode => {
                    if let Some(runtime) = &mut self.runtime {
                        self.controls = runtime.toggle_permission_mode();
                    }
                }
            }
        }
    }

    fn submit_composer(&mut self, text: String) {
        match slash::parse(&text) {
            SlashInput::NotCommand => {}
            SlashInput::Known { command, arguments } => {
                self.execute_slash_command(command, arguments);
                return;
            }
            SlashInput::Unknown { name, arguments } => {
                if let Some((skill_name, skill_args)) =
                    slash::extract_skill_invocation(name, arguments)
                {
                    if let Some(runtime) = self.runtime.as_ref() {
                        match runtime.resolve_skill_invocation(skill_name, skill_args) {
                            Ok((prompt, display)) => {
                                self.submit_prompt(prompt, Some(display));
                                return;
                            }
                            Err(error) => {
                                let msg = error.to_string();
                                if name.to_ascii_lowercase().starts_with("/skill:")
                                    || !msg.contains("not found")
                                {
                                    self.conversation
                                        .apply_event(LoopEvent::Error { error: msg });
                                    return;
                                }
                            }
                        }
                    }
                }
                self.conversation.apply_event(LoopEvent::Error {
                    error: format!(
                        "Unknown command: {name}. Open /cmd for commands or /skills for skills."
                    ),
                });
                return;
            }
        }
        self.submit_prompt(text, None);
    }

    fn execute_slash_command(&mut self, command: SlashCommand, arguments: &str) {
        let action = match command {
            SlashCommand::Sessions => Some(ActionId::OpenSessionPicker),
            SlashCommand::Model => Some(ActionId::OpenModelPicker),
            SlashCommand::Fast => Some(ActionId::ToggleFastMode),
            SlashCommand::Connections => Some(ActionId::OpenConnections),
            SlashCommand::Appearance => Some(ActionId::OpenThemeAppearance),
            SlashCommand::Help => Some(ActionId::OpenHelp),
            SlashCommand::Processes => Some(ActionId::OpenProcesses),
            SlashCommand::Extensions => Some(ActionId::OpenExtensions),
            SlashCommand::Dock => {
                self.handle_dock_command(arguments);
                None
            }
            SlashCommand::PlanGoal => Some(ActionId::OpenPlanGoal),
            SlashCommand::Permissions => Some(ActionId::TogglePermissionMode),
            SlashCommand::Pair => Some(ActionId::OpenDevicePairing),
            SlashCommand::NewConversation => {
                // /home, /new, and /clear share this path.
                self.begin_fresh_home_conversation();
                None
            }
            SlashCommand::InitializeProject => {
                let scope = if arguments.is_empty() {
                    "the current repository"
                } else {
                    arguments
                };
                self.submit_prompt(
                    format!(
                        "Analyze {scope} and create or improve KRAB.md with concise architecture, \
                         conventions, key files, and verified build and test commands."
                    ),
                    Some("/init".to_owned()),
                );
                None
            }
            SlashCommand::Compact => {
                self.start_manual_compaction(arguments);
                None
            }
            SlashCommand::Tree => {
                self.handle_tree_command(arguments);
                None
            }
            SlashCommand::Update => Some(ActionId::ApplyUpdate),
        };
        if let Some(action) = action {
            self.dispatch(UiAction::Invoke(action));
            let trimmed = arguments.trim();
            if matches!(command, SlashCommand::Model) && !trimmed.is_empty() {
                self.state.picker.query = trimmed.to_owned();
                self.state.picker.selected = 0;
            } else if matches!(command, SlashCommand::Extensions) {
                if let Some(spec) = trimmed
                    .strip_prefix("install ")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.state.picker.extensions_tab = state::ExtensionsTab::Registry;
                    if let Some(runtime) = &self.runtime {
                        self.registry_install =
                            Some(runtime.begin_registry_install(spec.to_owned()));
                        self.state.picker.status_notice = Some(format!("Installing '{spec}'…"));
                    } else {
                        self.state.picker.error =
                            Some("Runtime services are unavailable.".to_owned());
                    }
                } else if trimmed.eq_ignore_ascii_case("browse")
                    || trimmed.eq_ignore_ascii_case("registry")
                {
                    self.state.picker.extensions_tab = state::ExtensionsTab::Registry;
                    if self.registry_skills.is_empty() && self.registry_browse.is_none() {
                        if let Some(runtime) = &self.runtime {
                            self.registry_browse = Some(runtime.begin_registry_browse(false));
                            self.state.picker.registry_loading = true;
                        }
                    }
                } else if trimmed.eq_ignore_ascii_case("roots") {
                    self.state.picker.extensions_tab = state::ExtensionsTab::Roots;
                } else if !trimmed.is_empty() {
                    self.state.picker.extensions_tab = state::ExtensionsTab::Installed;
                    self.state.picker.query = trimmed.to_owned();
                    self.state.picker.selected = 0;
                }
            }
        }
    }

    fn handle_dock_command(&mut self, arguments: &str) {
        let trimmed = arguments.trim();
        let lower = trimmed.to_ascii_lowercase();

        if lower == "list" || lower == "help" {
            let mut lines = vec!["Bottom Dock Plugins (Mitsuro):".to_owned()];
            for item in self.plugin_dock.list_plugins() {
                let active_tag = if self.plugin_dock.active_id() == Some(item.id.as_str()) {
                    " [active]"
                } else {
                    ""
                };
                let kind_tag = if item.builtin { "builtin" } else { "external" };
                lines.push(format!(
                    "  • {} ({}, {kind_tag}, {}){active_tag} — {}",
                    item.name, item.id, item.badge, item.description
                ));
            }
            lines.push(String::new());
            lines.push(
                "Commands: /dock | /dock gameboy | /dock pokemon | /dock load <rom> | /dock snake | /dock gpu | /dock close"
                    .to_owned(),
            );
            lines.push(
                "Controls: Click pills [‹][›][⏸][GPU][≡][×] or click a row · [/] switch · M menu · G Kitty/half-block · Esc return"
                    .to_owned(),
            );
            lines.push("Game Boy ROMs: ~/.config/mitsuro/gameboy-color/roms/.".to_owned());
            lines.push("Community plugins: ~/.mitsuro/dock-plugins/<name>/dock.toml.".to_owned());
            if matches!(self.state.route, AppRoute::Home) {
                let _ = reduce(
                    &mut self.state,
                    UiAction::RouteChanged(AppRoute::Conversation {
                        session_id: SessionId::from_canonical("dock-session"),
                    }),
                );
            }
            self.conversation.apply_event(LoopEvent::ToolExecuting {
                id: "dock-plugins".to_owned(),
                name: "dock".to_owned(),
            });
            self.conversation.apply_event(LoopEvent::ToolResult {
                id: "dock-plugins".to_owned(),
                output: lines.join("\n"),
                is_error: false,
            });
            return;
        }

        if matches!(lower.as_str(), "close" | "stop" | "off") {
            self.plugin_dock.close();
            self.state.dock.plugin_focused = false;
            if matches!(self.state.focus, FocusTarget::PluginDock) {
                self.state.focus = FocusTarget::Composer;
            }
            self.sync_plugin_dock_focus();
            return;
        }

        if matches!(lower.as_str(), "gpu" | "kitty" | "halfblock" | "graphics") {
            self.plugin_dock.toggle_graphics_mode();
            return;
        }

        if let Some(rom_path) = trimmed
            .strip_prefix("load ")
            .or_else(|| trimmed.strip_prefix("LOAD "))
            .or_else(|| trimmed.strip_prefix("rom "))
            .or_else(|| trimmed.strip_prefix("ROM "))
        {
            match self.plugin_dock.open_rom(rom_path) {
                Ok(_) => {
                    if matches!(self.state.route, AppRoute::Home) {
                        let _ = reduce(
                            &mut self.state,
                            UiAction::RouteChanged(AppRoute::Conversation {
                                session_id: SessionId::from_canonical("dock-session"),
                            }),
                        );
                    }
                    self.state.sidebar_visible = true;
                    self.state.dock.plugin_focused = true;
                    self.state.focus = FocusTarget::PluginDock;
                    self.sync_plugin_dock_focus();
                }
                Err(error) => {
                    self.conversation.apply_event(LoopEvent::Error {
                        error: error.to_string(),
                    });
                }
            }
            return;
        }

        if let Some(runtime) = self.runtime.as_ref() {
            self.plugin_dock
                .refresh_catalog(Some(runtime.working_dir()));
        }

        // Bare `/dock` focuses the active plugin if one is running, or opens the
        // interactive launcher inside the bottom dock so the user can click / pick.
        if trimmed.is_empty() {
            if matches!(self.state.route, AppRoute::Home) {
                let _ = reduce(
                    &mut self.state,
                    UiAction::RouteChanged(AppRoute::Conversation {
                        session_id: SessionId::from_canonical("dock-session"),
                    }),
                );
            }
            self.state.sidebar_visible = true;
            self.state.dock.plugin_focused = true;
            self.state.focus = FocusTarget::PluginDock;
            self.sync_plugin_dock_focus();
            return;
        }

        match self.plugin_dock.open(trimmed) {
            Ok(_) => {
                if matches!(self.state.route, AppRoute::Home) {
                    let _ = reduce(
                        &mut self.state,
                        UiAction::RouteChanged(AppRoute::Conversation {
                            session_id: SessionId::from_canonical("dock-session"),
                        }),
                    );
                }
                self.state.sidebar_visible = true;
                self.state.dock.plugin_focused = true;
                self.state.focus = FocusTarget::PluginDock;
                self.sync_plugin_dock_focus();
            }
            Err(error) => {
                self.conversation.apply_event(LoopEvent::Error {
                    error: error.to_string(),
                });
            }
        }
    }

    /// Leave the current session draft and land on Home ready for a new chat.
    /// Used by `/home`, `/new`, and `/clear`.
    fn begin_fresh_home_conversation(&mut self) {
        if matches!(self.state.agent_run, state::AgentRunState::Running) {
            self.conversation.apply_event(LoopEvent::Error {
                error: "Interrupt the active response before starting a new conversation."
                    .to_owned(),
            });
            return;
        }
        if let Some(runtime) = &mut self.runtime {
            runtime.begin_new_conversation();
        }
        self.active_server_session_id = None;
        self.conversation = ConversationProjection::new("new-conversation");
        self.plan = None;
        self.state.workspace = Default::default();
        self.state.dock.plan_scroll = 0;
        self.next_message_id = 1;
        self.loop_events = None;
        self.loop_input = None;
        self.state.decision_dock = Default::default();
        self.state.composer.take_text();
        self.last_synced_composer_text.clear();
        self.state.remote_typist = None;
        self.state.mouse.clear_selection();
        let _ = reduce(
            &mut self.state,
            UiAction::AgentRunChanged(state::AgentRunState::Idle),
        );
        self.dispatch(UiAction::RouteChanged(AppRoute::Home));
        if let Some(bridge) = &self.server_bridge {
            let draft_key = self.active_draft_key();
            bridge.subscribe_draft(&draft_key);
        }
    }

    fn handle_tree_command(&mut self, arguments: &str) {
        let trimmed = arguments.trim();
        if trimmed.is_empty() {
            let tree = match self
                .runtime
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                .and_then(RuntimeServices::load_current_session_tree)
            {
                Ok(tree) => tree,
                Err(error) => {
                    self.conversation.apply_event(LoopEvent::Error {
                        error: error.to_string(),
                    });
                    return;
                }
            };

            let mut lines = Vec::with_capacity(tree.nodes.len() + 3);
            lines.push(format!(
                "Conversation tree ({} nodes, {} branch leaf(s), active leaf: {}):",
                tree.nodes.len(),
                tree.leaf_ids.len(),
                tree.active_leaf_id
                    .map(|id| format!("#{id}"))
                    .unwrap_or_else(|| "none".to_owned()),
            ));
            for node in &tree.nodes {
                let marker = if node.is_active_leaf {
                    "*"
                } else if node.on_active_branch {
                    "|"
                } else {
                    " "
                };
                let indent = "  ".repeat(node.depth.min(8));
                let kind_tag = match node.entry_kind {
                    mitsuro_core::storage::MessageEntryKind::Message => "",
                    mitsuro_core::storage::MessageEntryKind::Compaction => " [compaction]",
                    mitsuro_core::storage::MessageEntryKind::BranchSummary => " [branch_summary]",
                };
                lines.push(format!(
                    "{marker} {indent}#{} [{}]{kind_tag}: {}",
                    node.id, node.role, node.preview
                ));
            }
            lines.push(
                "Switch branches with `/tree <message_id>` or `/tree <message_id> --summarize`."
                    .to_owned(),
            );

            self.conversation.apply_event(LoopEvent::ToolExecuting {
                id: "session-tree".to_owned(),
                name: "tree".to_owned(),
            });
            self.conversation.apply_event(LoopEvent::ToolResult {
                id: "session-tree".to_owned(),
                output: lines.join("\n"),
                is_error: false,
            });
            return;
        }

        if matches!(self.state.agent_run, state::AgentRunState::Running) {
            self.conversation.apply_event(LoopEvent::Error {
                error: "Interrupt the active response before switching conversation branches."
                    .to_owned(),
            });
            return;
        }

        let mut parts = trimmed.split_whitespace();
        let raw_id = parts.next().unwrap_or_default().trim_start_matches('#');
        let Ok(target_id) = raw_id.parse::<i64>() else {
            self.conversation.apply_event(LoopEvent::Error {
                error: "Usage: /tree [message_id] [--summarize]".to_owned(),
            });
            return;
        };
        let summarize_abandoned =
            parts.any(|arg| matches!(arg, "--summarize" | "-s" | "summarize"));

        let switched = self
            .runtime
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| {
                runtime.switch_current_session_branch(target_id, summarize_abandoned)
            });

        match switched {
            Ok((_result, loaded)) => self.apply_loaded_session(loaded),
            Err(error) => self.conversation.apply_event(LoopEvent::Error {
                error: format!("Failed to switch branch to #{target_id}: {error}"),
            }),
        }
    }

    fn start_manual_compaction(&mut self, preservation_hints: &str) {
        if matches!(self.state.agent_run, state::AgentRunState::Running) {
            self.conversation.apply_event(LoopEvent::Error {
                error: "Wait for the active response to finish before compacting.".to_owned(),
            });
            return;
        }
        if self.compaction.is_some() {
            self.conversation.apply_event(LoopEvent::Error {
                error: "Conversation compaction is already running.".to_owned(),
            });
            return;
        }
        let hints = (!preservation_hints.is_empty()).then(|| preservation_hints.to_owned());
        let result = self
            .runtime
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
            .and_then(|runtime| runtime.begin_compaction(hints));
        match result {
            Ok(receiver) => {
                self.compaction = Some(receiver);
                self.state.appearance.motion.set_active_regions(1);
                self.conversation.apply_event(LoopEvent::ToolExecuting {
                    id: "manual-compaction".to_owned(),
                    name: "compaction".to_owned(),
                });
            }
            Err(error) => self.conversation.apply_event(LoopEvent::Error {
                error: error.to_string(),
            }),
        }
    }

    fn finish_manual_compaction(&mut self, result: Result<(), String>) {
        self.state
            .appearance
            .motion
            .set_active_regions(u8::from(matches!(
                self.state.agent_run,
                state::AgentRunState::Running
            )));
        match result {
            Ok(()) => {
                let loaded = self
                    .runtime
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Runtime services are unavailable."))
                    .and_then(RuntimeServices::reload_current_session);
                match loaded {
                    Ok(loaded) => self.apply_loaded_session(loaded),
                    Err(error) => self.conversation.apply_event(LoopEvent::Error {
                        error: format!("Conversation compacted, but reload failed: {error}"),
                    }),
                }
            }
            Err(error) => self.conversation.apply_event(LoopEvent::ToolResult {
                id: "manual-compaction".to_owned(),
                output: format!("Compaction failed: {error}"),
                is_error: true,
            }),
        }
    }

    fn submit_prompt(&mut self, text: String, display_override: Option<String>) {
        if self.runtime.is_some() {
            let message_id = format!("local-{}", self.next_message_id);
            let prepared = self.runtime.as_ref().expect("checked above").prepare_input(
                &text,
                &message_id,
                &mut self.pending_clipboard_images,
            );
            let PreparedInput {
                content,
                display_text,
                attachments,
                consumed_clipboard_ids,
            } = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.state.composer.insert(&text);
                    self.conversation.apply_event(LoopEvent::Error {
                        error: error.to_string(),
                    });
                    return;
                }
            };

            if self.server_bridge.is_some() {
                self.last_synced_composer_text.clear();
                self.state.remote_typist = None;
                if matches!(self.state.agent_run, state::AgentRunState::Running) {
                    if let Some(sid) = self.active_server_session_id.clone() {
                        let pending_id = format!("tui-v2-{message_id}");
                        if let Some(bridge) = self.server_bridge.as_ref() {
                            bridge.send_steer(&sid, text, content);
                        }
                        self.conversation.push_user_prompt(
                            &format!("steering:{pending_id}"),
                            display_override.unwrap_or(display_text),
                            attachments,
                            true,
                        );
                        self.next_message_id = self.next_message_id.saturating_add(1);
                        for id in consumed_clipboard_ids {
                            self.pending_clipboard_images.remove(&id);
                        }
                    } else {
                        self.state.composer.insert(&text);
                    }
                    return;
                }

                let draft_key = self.active_draft_key();
                let existing_sid = self.active_server_session_id.clone();
                let (
                    working_dir,
                    model,
                    model_key,
                    thinking_level,
                    work_mode,
                    permission_mode,
                    fast_mode,
                ) = self
                    .runtime
                    .as_ref()
                    .map(|rt| {
                        (
                            rt.working_dir().to_string_lossy().to_string(),
                            rt.current_model().map(ToOwned::to_owned),
                            rt.current_model_key(),
                            rt.current_thinking_level_str(),
                            rt.current_work_mode(),
                            rt.current_permission_mode(),
                            rt.current_fast_mode(),
                        )
                    })
                    .unwrap_or_else(|| {
                        (
                            self.launch_working_dir.clone(),
                            None,
                            None,
                            "off",
                            mitsuro_core::storage::WorkMode::default(),
                            mitsuro_core::tools::registry::PermissionMode::default(),
                            false,
                        )
                    });

                self.next_message_id = self.next_message_id.saturating_add(1);
                self.conversation.push_user_prompt(
                    &message_id,
                    display_override.unwrap_or(display_text),
                    attachments,
                    false,
                );
                for id in consumed_clipboard_ids {
                    self.pending_clipboard_images.remove(&id);
                }
                if existing_sid.is_none() && matches!(self.state.route, AppRoute::Home) {
                    let _ = reduce(
                        &mut self.state,
                        UiAction::RouteChanged(AppRoute::Conversation {
                            session_id: SessionId::from_canonical("pending-server-session"),
                        }),
                    );
                }
                let _ = reduce(
                    &mut self.state,
                    UiAction::AgentRunChanged(state::AgentRunState::Running),
                );
                self.sync_motion_regions();
                if let Some(bridge) = self.server_bridge.as_ref() {
                    bridge.send_chat(ServerChatParams {
                        session_id: existing_sid,
                        message: text,
                        content,
                        working_dir,
                        model,
                        model_key,
                        thinking_level,
                        work_mode,
                        permission_mode,
                        fast_mode,
                        draft_key,
                    });
                }
                return;
            }

            if matches!(self.state.agent_run, state::AgentRunState::Running) {
                let pending_id = format!("tui-v2-{message_id}");
                let sent = self.send_loop_input(LoopInput::Steer {
                    pending_id: Some(pending_id.clone()),
                    content,
                });
                if sent {
                    self.conversation.push_user_prompt(
                        &format!("steering:{pending_id}"),
                        display_override.unwrap_or(display_text),
                        attachments,
                        true,
                    );
                    self.next_message_id = self.next_message_id.saturating_add(1);
                    for id in consumed_clipboard_ids {
                        self.pending_clipboard_images.remove(&id);
                    }
                } else {
                    self.state.composer.insert(&text);
                }
                return;
            }

            match self
                .runtime
                .as_mut()
                .expect("checked above")
                .start_run(&text, content)
            {
                Ok(started) => {
                    if self.conversation.presentation().metadata.session_id != started.session_id {
                        self.conversation = ConversationProjection::new(&started.session_id);
                    }
                    self.conversation.set_title(Some(started.title));
                    self.next_message_id = self.next_message_id.saturating_add(1);
                    self.conversation.push_user_prompt(
                        &message_id,
                        display_override.unwrap_or(display_text),
                        attachments,
                        false,
                    );
                    for id in consumed_clipboard_ids {
                        self.pending_clipboard_images.remove(&id);
                    }
                    let _ = reduce(
                        &mut self.state,
                        UiAction::RouteChanged(AppRoute::Conversation {
                            session_id: SessionId::from_canonical(&started.session_id),
                        }),
                    );
                    self.loop_events = Some(started.events);
                    self.loop_input = Some(started.input);
                    let _ = reduce(
                        &mut self.state,
                        UiAction::AgentRunChanged(state::AgentRunState::Running),
                    );
                }
                Err(error) => {
                    self.state.composer.insert(&text);
                    self.conversation.apply_event(LoopEvent::Error {
                        error: error.to_string(),
                    });
                    if matches!(self.state.route, AppRoute::Home) {
                        let _ = reduce(
                            &mut self.state,
                            UiAction::RouteChanged(AppRoute::Conversation {
                                session_id: SessionId::from_canonical("configuration-error"),
                            }),
                        );
                    }
                }
            }
            return;
        }

        if matches!(self.state.route, AppRoute::Home) {
            let _ = reduce(
                &mut self.state,
                UiAction::RouteChanged(AppRoute::Conversation {
                    session_id: SessionId::from_canonical("preview-session"),
                }),
            );
        }
        let message_id = format!("preview-{}", self.next_message_id);
        self.next_message_id = self.next_message_id.saturating_add(1);
        self.conversation.push_user_prompt(
            &message_id,
            display_override.unwrap_or(text),
            Vec::new(),
            false,
        );
    }

    fn resolve_decision(&mut self, target: DecisionTarget, action: DecisionAction) {
        // Questions: any non-deny action confirms the focused option. Works in
        // preview and live. Runs before Inspect early-out — ActivateDecision
        // defaults focused_action to Inspect.
        if target.kind == DecisionTargetKind::Questions {
            if action == DecisionAction::Deny {
                return;
            }
            let Some(pending) = self
                .conversation
                .presentation()
                .pending_interactions
                .first()
                .and_then(|pending| match pending {
                    PendingInteraction::Questions(value) => Some(value.clone()),
                    _ => None,
                })
            else {
                return;
            };
            self.confirm_question_answer(&pending);
            return;
        }
        if self.runtime.is_none() {
            self.resolve_preview_decision(target, action);
            return;
        }
        if action == DecisionAction::Inspect {
            self.resolve_preview_decision(target, action);
            return;
        }
        match target.kind {
            DecisionTargetKind::ToolApproval => {
                if let (Some(bridge), Some(sid)) = (
                    self.server_bridge.as_ref(),
                    self.active_server_session_id.clone(),
                ) {
                    bridge.send_tool_approval(
                        &sid,
                        target.tool_call_id,
                        action == DecisionAction::Approve,
                    );
                } else {
                    self.send_loop_input(LoopInput::ToolApproval {
                        tool_call_id: target.tool_call_id,
                        approved: action == DecisionAction::Approve,
                    });
                }
            }
            DecisionTargetKind::PlanConfirmation => match action {
                DecisionAction::Approve => {
                    self.continue_pending_interaction(&target.tool_call_id, "execute")
                }
                DecisionAction::Deny => {
                    self.continue_pending_interaction(&target.tool_call_id, "abandon")
                }
                DecisionAction::Inspect => {}
            },
            DecisionTargetKind::Questions => {}
        }
    }

    fn send_loop_input(&mut self, input: LoopInput) -> bool {
        let sent = self
            .loop_input
            .as_ref()
            .is_some_and(|sender| sender.send(input).is_ok());
        if !sent {
            self.conversation.apply_event(LoopEvent::Error {
                error: "The active agent run is no longer accepting input.".to_owned(),
            });
        }
        sent
    }

    fn handle_child_completion(&mut self, event: mitsuro_core::agent::ChildCompletionEvent) {
        let Some(runtime) = self.runtime.as_mut() else {
            return;
        };
        let is_active_parent =
            runtime.current_session_id() == Some(event.parent_session_id.as_str());
        if is_active_parent && matches!(self.state.agent_run, state::AgentRunState::Running) {
            match runtime.queue_child_wake_steering(&event) {
                Ok(None) => return,
                Ok(Some(loop_input)) => {
                    if self
                        .loop_input
                        .as_ref()
                        .is_some_and(|sender| sender.send(loop_input).is_ok())
                    {
                        return;
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        parent_session_id = %event.parent_session_id,
                        child_session_id = %event.child_session_id,
                        "Failed to queue background child completion steering"
                    );
                    return;
                }
            }
        }

        match runtime.deliver_idle_child_wake(&event) {
            Ok(Some(started)) => {
                self.loop_events = Some(started.events);
                self.loop_input = Some(started.input);
                let _ = reduce(
                    &mut self.state,
                    UiAction::AgentRunChanged(state::AgentRunState::Running),
                );
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(
                    %error,
                    parent_session_id = %event.parent_session_id,
                    child_session_id = %event.child_session_id,
                    "Failed to resume TUI session after background child completion"
                );
                if is_active_parent {
                    self.conversation.apply_event(LoopEvent::Error {
                        error: format!("Background worker finished but could not resume: {error}"),
                    });
                }
            }
        }
    }

    fn handle_child_progress(&mut self, snapshot: mitsuro_core::agent::ChildAgentSnapshot) {
        let active_session = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.current_session_id())
            .or_else(|| match &self.state.route {
                AppRoute::Conversation { session_id } => Some(session_id.as_str()),
                _ => None,
            });
        if let (Some(parent), Some(active)) =
            (snapshot.parent_session_id.as_deref(), active_session)
        {
            if parent != active {
                return;
            }
        }
        if !snapshot.status.is_active() {
            self.conversation.settle_background_agent(
                &snapshot.child_session_id,
                snapshot.status == mitsuro_core::agent::ChildAgentStatus::Completed,
                snapshot.summary.as_deref(),
            );
        }
        if let Some(existing) = self
            .subagents
            .iter_mut()
            .find(|item| item.child_session_id == snapshot.child_session_id)
        {
            *existing = snapshot.clone();
        } else {
            self.subagents.push(snapshot.clone());
        }
        self.subagents.sort_by(|left, right| {
            right
                .status
                .is_active()
                .cmp(&left.status.is_active())
                .then_with(|| {
                    if left.status.is_active() {
                        left.started_at_ms.cmp(&right.started_at_ms)
                    } else {
                        right
                            .finished_at_ms
                            .unwrap_or(right.started_at_ms)
                            .cmp(&left.finished_at_ms.unwrap_or(left.started_at_ms))
                    }
                })
        });
        if matches!(
            self.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::SubagentInspector { child_session_id })
                if child_session_id == &snapshot.child_session_id
        ) {
            if let Some(runtime) = self.runtime.as_ref() {
                self.subagent_inspector_messages =
                    runtime.load_subagent_messages(&snapshot.child_session_id);
            }
        }
        self.sync_motion_regions();
    }

    fn sync_motion_regions(&mut self) {
        let active_subagents = self
            .subagents
            .iter()
            .filter(|snap| snap.status.is_active())
            .count();
        let active_parent = usize::from(matches!(
            self.state.agent_run,
            state::AgentRunState::Running
        ));
        let splash =
            usize::from(matches!(self.state.route, AppRoute::Home) && !self.state.splash.settled);
        let regions = u8::try_from(active_parent + active_subagents + splash).unwrap_or(u8::MAX);
        self.state.appearance.motion.set_active_regions(regions);
    }

    /// Apply a bounded burst before rendering and returning to terminal-first
    /// selection. The time limit is checked between handlers, not within one.
    fn handle_loop_event_batch(
        &mut self,
        first: LoopEvent,
        mut before_event: impl FnMut(),
    ) -> usize {
        let started = Instant::now();
        let mut event = first;
        let mut processed = 0;
        loop {
            let boundary = matches!(
                &event,
                LoopEvent::Finished { .. }
                    | LoopEvent::Error { .. }
                    | LoopEvent::AwaitingInput { .. }
            );
            before_event();
            self.handle_loop_event(event);
            processed += 1;
            // Some tool calls create an interaction before AwaitingInput arrives.
            // Publish that state before consuming any following loop event.
            if boundary
                || !self
                    .conversation
                    .presentation()
                    .pending_interactions
                    .is_empty()
                || processed >= LOOP_BATCH_MAX_EVENTS
                || started.elapsed() >= LOOP_BATCH_MAX_DURATION
            {
                break;
            }
            let Some(next) = self
                .loop_events
                .as_mut()
                .and_then(|receiver| receiver.try_recv().ok())
            else {
                // Leave disconnection cleanup to the main loop's Loop(None).
                break;
            };
            event = next;
        }
        processed
    }

    fn handle_loop_event(&mut self, event: LoopEvent) {
        let prior_parts = part_count(self.conversation.presentation());
        let updates_visible_content = matches!(
            &event,
            LoopEvent::TextDelta { .. }
                | LoopEvent::TextDeltaWithCitations { .. }
                | LoopEvent::ThinkingDelta { .. }
                | LoopEvent::ThinkingComplete { .. }
                | LoopEvent::ToolOutputDelta { .. }
                | LoopEvent::WebSearchResults { .. }
                | LoopEvent::WebFetchResult { .. }
        );
        let had_pending = !self
            .conversation
            .presentation()
            .pending_interactions
            .is_empty();
        // workflow_propose / workflow_update emit WorkflowUpdated (not PlanUpdate).
        // Refresh the dock from durable storage on all plan/goal lifecycle signals.
        let refresh_plan = matches!(
            &event,
            LoopEvent::PlanUpdate { .. }
                | LoopEvent::PlanComplete { .. }
                | LoopEvent::WorkflowUpdated { .. }
                | LoopEvent::Finished { .. }
                | LoopEvent::ModeChange { .. }
        );
        let finished = matches!(event, LoopEvent::Finished { .. });
        self.conversation.apply_event(event);
        if refresh_plan {
            if let Some(runtime) = &self.runtime {
                self.plan = runtime.plan_snapshot();
            }
        }
        let next_parts = part_count(self.conversation.presentation());
        if !self.state.transcript.follow_live
            && (next_parts > prior_parts || updates_visible_content)
        {
            self.state.transcript.unseen_parts = self
                .state
                .transcript
                .unseen_parts
                .saturating_add((next_parts - prior_parts).max(1));
        }
        let has_pending = !self
            .conversation
            .presentation()
            .pending_interactions
            .is_empty();
        if !had_pending && has_pending {
            self.state.decision_dock = Default::default();
            self.state.focus = crate::tui_v2::model::focus::FocusTarget::DecisionDock;
        } else if had_pending
            && !has_pending
            && matches!(
                self.state.focus,
                crate::tui_v2::model::focus::FocusTarget::DecisionDock
            )
        {
            self.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
        }
        if finished {
            self.loop_input = None;
            let _ = reduce(
                &mut self.state,
                UiAction::AgentRunChanged(state::AgentRunState::Idle),
            );
            self.sync_motion_regions();
        }
    }

    async fn handle_oauth_update(&mut self, update: crate::tui_support::utils::OAuthStatusUpdate) {
        if let Some(device) = update.device_code {
            self.state.setup.oauth_message = Some(update.message);
            self.state.setup.oauth_url = Some(device.verification_uri);
            self.state.setup.device_code = Some(device.user_code);
            self.state.setup.error = None;
            return;
        }
        if !update.success {
            self.state.setup.error = Some(update.message);
            self.state.setup.step = SetupStep::AuthMethod;
            return;
        }
        let Some(token) = update.token else {
            self.state.setup.oauth_message = Some(update.message);
            return;
        };
        let result = match &mut self.runtime {
            Some(runtime) => runtime.complete_oauth(update.provider, token),
            None => Err(anyhow::anyhow!("Runtime services are unavailable.")),
        };
        match result {
            Ok(loading) => {
                if let Some(setup) = &mut self.setup {
                    if let Some((index, provider)) = setup
                        .providers
                        .iter_mut()
                        .enumerate()
                        .find(|(_, provider)| provider.id == update.provider)
                    {
                        provider.connected = true;
                        self.state.setup.provider_index = index;
                    }
                }
                self.state.setup.step = if loading {
                    SetupStep::CatalogLoading
                } else {
                    SetupStep::Model
                };
                self.state.setup.model_index = 0;
                self.state.setup.oauth_message = Some(if loading {
                    "Connected securely. Loading models for this account…".to_owned()
                } else {
                    "Connected securely.".to_owned()
                });
                self.state.setup.oauth_url = None;
                self.state.setup.device_code = None;
                self.state.setup.error = None;
            }
            Err(error) => {
                self.state.setup.error = Some(error.to_string());
                self.state.setup.step = SetupStep::AuthMethod;
            }
        }
    }

    async fn handle_setup_service_update(&mut self, update: SetupServiceUpdate) {
        let SetupServiceUpdate::CatalogRefresh { provider, result } = update;
        let selected_provider = self.setup.as_ref().and_then(|setup| {
            setup
                .providers
                .get(self.state.setup.provider_index)
                .map(|provider| provider.id)
        });
        let waiting_for_provider = self.setup_flow_active()
            && selected_provider == Some(provider)
            && self.state.setup.step == SetupStep::CatalogLoading;
        let error = match result {
            Ok(models) => match &mut self.runtime {
                Some(runtime) => runtime
                    .apply_catalog_refresh(provider, models)
                    .await
                    .err()
                    .map(|error| error.to_string()),
                None => Some("Runtime services are unavailable.".to_owned()),
            },
            Err(error) => {
                if !waiting_for_provider {
                    tracing::debug!(?provider, %error, "Background model catalog refresh skipped");
                }
                Some(error)
            }
        };
        if let Some(runtime) = &self.runtime {
            self.setup = Some(runtime.setup_snapshot().await);
            self.home = Some(runtime.home_snapshot());
            self.controls = runtime.controls_snapshot();
            self.refresh_workspace_chrome();
        }
        if waiting_for_provider {
            if let Some(setup) = &self.setup {
                if let Some(index) = setup
                    .providers
                    .iter()
                    .position(|candidate| candidate.id == provider)
                {
                    self.state.setup.provider_index = index;
                }
            }
            self.state.setup.step = SetupStep::Model;
            self.state.setup.model_index = 0;
            self.state.setup.oauth_message = if error.is_some() {
                None
            } else {
                Some("Model catalog ready.".to_owned())
            };
            self.state.setup.error = error;
        }
    }

    fn handle_update_status(&mut self, status: mitsuro_core::updater::UpdateStatus) {
        match status {
            mitsuro_core::updater::UpdateStatus::Available(info) => {
                self.state.update = Some(state::UpdateNotice {
                    current_version: info.current_version,
                    new_version: info.new_version,
                    can_apply: info.apply.can_apply(),
                    hint: if info.apply.can_apply() {
                        "Ctrl+U to install".to_owned()
                    } else {
                        info.apply.guidance()
                    },
                });
            }
            mitsuro_core::updater::UpdateStatus::UpToDate => {
                self.state.update = None;
            }
            mitsuro_core::updater::UpdateStatus::Error(error) => {
                tracing::debug!("Update check failed: {error}");
            }
            _ => {}
        }
    }

    fn resolve_preview_decision(&mut self, target: DecisionTarget, action: DecisionAction) {
        if self.conversation.presentation().metadata.session_id != target.session_id {
            return;
        }
        match action {
            DecisionAction::Approve if target.kind == DecisionTargetKind::ToolApproval => {
                self.conversation.apply_event(LoopEvent::ToolApproved {
                    id: target.tool_call_id,
                });
                self.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
            }
            DecisionAction::Deny if target.kind == DecisionTargetKind::ToolApproval => {
                self.conversation.apply_event(LoopEvent::ToolDenied {
                    id: target.tool_call_id,
                });
                self.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
            }
            DecisionAction::Inspect => {
                let part_id = self
                    .conversation
                    .presentation()
                    .turns
                    .iter()
                    .flat_map(|turn| &turn.parts)
                    .find_map(|part| match part {
                        TimelinePart::Tool(tool) if tool.tool_call_id == target.tool_call_id => {
                            Some(tool.id.clone())
                        }
                        _ => None,
                    });
                if let Some(part_id) = part_id {
                    let effects = reduce(
                        &mut self.state,
                        UiAction::OverlayOpened(OverlayKind::FileArtifactInspector { part_id }),
                    );
                    debug_assert!(matches!(
                        effects.as_slice(),
                        [UiEffect::PrepareOverlay { .. }]
                    ));
                }
            }
            _ => {}
        }
    }

    fn scroll_transcript(&mut self, direction: ScrollDirection, rows: u32) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let maximum = layout
            .transcript
            .total_height
            .saturating_sub(u32::from(layout.transcript.viewport.height));
        let current = layout.transcript.scroll_top;
        let next = match direction {
            ScrollDirection::Backward => current.saturating_sub(rows),
            ScrollDirection::Forward => current.saturating_add(rows).min(maximum),
            ScrollDirection::Start => 0,
            ScrollDirection::End => maximum,
        };
        self.state.transcript.scroll_rows = next;
        self.state.transcript.follow_live = next == maximum;
        if self.state.transcript.follow_live {
            self.state.transcript.unseen_parts = 0;
        }
    }

    /// Rows from the top/bottom of a surface that arm continuous edge-scroll.
    const TRANSCRIPT_EDGE_ZONE: u16 = 2;
    const COMPOSER_EDGE_ZONE: u16 = 1;

    /// While drag-selecting the stream, scroll when the pointer sits in the edge band.
    /// Returns true if a scroll step was taken.
    fn nudge_transcript_edge_scroll_for_selection(&mut self, column: u16, row: u16) -> bool {
        let (vp_y, vp_bottom, vp_height, maximum, current) = {
            let Some(layout) = self.last_layout.as_ref() else {
                self.state.mouse.edge_scroll.clear();
                return false;
            };
            let vp = layout.transcript.viewport;
            if vp.height == 0 {
                self.state.mouse.edge_scroll.clear();
                return false;
            }
            let maximum = layout
                .transcript
                .total_height
                .saturating_sub(u32::from(vp.height));
            (
                vp.y,
                vp.bottom(),
                vp.height,
                maximum,
                layout.transcript.scroll_top,
            )
        };
        let edge = Self::TRANSCRIPT_EDGE_ZONE.min(vp_height.saturating_sub(1).max(1));
        let at_top = row <= vp_y.saturating_add(edge);
        let at_bottom = row >= vp_bottom.saturating_sub(edge.max(1));
        if at_top && current > 0 {
            self.scroll_transcript(ScrollDirection::Backward, 1);
            self.state.mouse.edge_scroll.arm(
                state::EdgeScrollDirection::Up,
                state::EdgeScrollArea::Transcript,
                column,
            );
            return true;
        }
        if at_bottom && current < maximum {
            self.scroll_transcript(ScrollDirection::Forward, 1);
            self.state.mouse.edge_scroll.arm(
                state::EdgeScrollDirection::Down,
                state::EdgeScrollArea::Transcript,
                column,
            );
            return true;
        }
        self.state.mouse.edge_scroll.clear();
        false
    }

    /// While drag-selecting in the composer, pan the input viewport at its edges.
    fn nudge_composer_edge_scroll_for_selection(&mut self, column: u16, row: u16) -> bool {
        let (field_y, field_bottom, field_height) = {
            let Some(field) = self.last_layout.as_ref().and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
            }) else {
                self.state.mouse.edge_scroll.clear();
                return false;
            };
            (field.y, field.bottom(), field.height)
        };
        let (width, visible) = self.composer_layout_metrics();
        let total = self.state.composer.visual_row_count(width);
        if total <= visible || field_height == 0 {
            self.state.mouse.edge_scroll.clear();
            return false;
        }
        let edge = Self::COMPOSER_EDGE_ZONE.min(field_height.saturating_sub(1).max(1));
        let at_top = row <= field_y.saturating_add(edge);
        let at_bottom = row >= field_bottom.saturating_sub(edge.max(1));
        let offset = self.state.composer.viewport_offset();
        let max_off = total.saturating_sub(visible);
        if at_top && offset > 0 {
            // Selection edge-scroll: pan without re-enabling follow_cursor.
            self.state.composer.follow_cursor = false;
            self.state.composer.scroll_viewport(-1, width, visible);
            self.state.mouse.edge_scroll.arm(
                state::EdgeScrollDirection::Up,
                state::EdgeScrollArea::Composer,
                column,
            );
            return true;
        }
        if at_bottom && offset < max_off {
            self.state.composer.follow_cursor = false;
            self.state.composer.scroll_viewport(1, width, visible);
            self.state.mouse.edge_scroll.arm(
                state::EdgeScrollDirection::Down,
                state::EdgeScrollArea::Composer,
                column,
            );
            return true;
        }
        self.state.mouse.edge_scroll.clear();
        false
    }

    /// Continuous edge-scroll while the pointer stays in the edge band (motion tick).
    fn process_selection_edge_scroll(&mut self) -> bool {
        if !self.state.mouse.edge_scroll.is_active() {
            return false;
        }
        if !self.state.mouse.selecting && !self.state.mouse.selecting_composer {
            self.state.mouse.edge_scroll.clear();
            return false;
        }
        let direction = self.state.mouse.edge_scroll.direction;
        let area = self.state.mouse.edge_scroll.area;
        let last_x = self.state.mouse.edge_scroll.last_x;
        let Some(direction) = direction else {
            return false;
        };
        match area {
            state::EdgeScrollArea::Transcript => {
                let (vp_y, vp_bottom, maximum, current) = {
                    let Some(layout) = self.last_layout.as_ref() else {
                        return false;
                    };
                    let vp = layout.transcript.viewport;
                    let maximum = layout
                        .transcript
                        .total_height
                        .saturating_sub(u32::from(vp.height));
                    (vp.y, vp.bottom(), maximum, layout.transcript.scroll_top)
                };
                let can = match direction {
                    state::EdgeScrollDirection::Up => current > 0,
                    state::EdgeScrollDirection::Down => current < maximum,
                };
                if !can {
                    self.state.mouse.edge_scroll.clear();
                    return false;
                }
                match direction {
                    state::EdgeScrollDirection::Up => {
                        self.scroll_transcript(ScrollDirection::Backward, 1);
                    }
                    state::EdgeScrollDirection::Down => {
                        self.scroll_transcript(ScrollDirection::Forward, 1);
                    }
                }
                // Extend selection to the edge row under last_x (pre-reflow best-effort).
                let y = match direction {
                    state::EdgeScrollDirection::Up => vp_y.saturating_add(1),
                    state::EdgeScrollDirection::Down => vp_bottom.saturating_sub(1),
                };
                if let Some(layout) = self.last_layout.as_ref() {
                    let pos = ratatui::layout::Position::new(last_x, y);
                    if let Some(point) = layout.transcript.selection_at_clamped(pos) {
                        self.state.mouse.drag_selection(point);
                    }
                }
                true
            }
            state::EdgeScrollArea::Composer => {
                let (width, visible) = self.composer_layout_metrics();
                let total = self.state.composer.visual_row_count(width);
                let max_off = total.saturating_sub(visible);
                let offset = self.state.composer.viewport_offset();
                let delta: isize = match direction {
                    state::EdgeScrollDirection::Up if offset > 0 => -1,
                    state::EdgeScrollDirection::Down if offset < max_off => 1,
                    _ => {
                        self.state.mouse.edge_scroll.clear();
                        return false;
                    }
                };
                self.state.composer.follow_cursor = false;
                self.state.composer.scroll_viewport(delta, width, visible);
                let field_y_bottom = self.last_layout.as_ref().and_then(|layout| {
                    layout
                        .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
                        .map(|field| (field.y, field.bottom()))
                });
                let Some((field_y, field_bottom)) = field_y_bottom else {
                    return true;
                };
                let y = match direction {
                    state::EdgeScrollDirection::Up => field_y.saturating_add(1),
                    state::EdgeScrollDirection::Down => field_bottom.saturating_sub(1),
                };
                let byte = self.composer_byte_from_click(last_x, y);
                self.state.composer.buffer.set_cursor(byte);
                self.state.mouse.drag_composer_selection(byte);
                if let Some((start, end)) = self.state.mouse.composer_selection {
                    self.state.composer.set_selection(start, end);
                }
                true
            }
        }
    }

    fn scroll_artifact(&mut self, part_id: &PartId, direction: ScrollDirection, rows: u32) {
        let viewport_height = self
            .last_layout
            .as_ref()
            .and_then(|layout| {
                let region = if self.state.overlay.as_ref().is_some_and(|overlay| {
                    matches!(
                        &overlay.kind,
                        OverlayKind::FileArtifactInspector { part_id: inspected }
                            if inspected == part_id
                    )
                }) {
                    crate::tui_v2::layout::snapshot::LayoutRegionId::Overlay
                } else {
                    crate::tui_v2::layout::snapshot::LayoutRegionId::FullScreenArtifact
                };
                layout.region(region)
            })
            .map_or(1, |area| u32::from(area.height.saturating_sub(2).max(1)));
        let display = ConversationDisplayList::build_with_materialize(
            self.conversation.presentation(),
            &self.state.artifacts,
            self.state.viewport.1,
            Some(part_id),
        );
        let total = display
            .parts
            .iter()
            .find(|part| &part.id == part_id)
            .map_or(0_u32, |part| match &part.kind {
                crate::tui_v2::presentation::transcript::DisplayPartKind::Tool(tool) => {
                    tool.artifact_lines.len().try_into().unwrap_or(u32::MAX)
                }
                crate::tui_v2::presentation::transcript::DisplayPartKind::Thinking {
                    lines,
                    ..
                } => lines.len().try_into().unwrap_or(u32::MAX),
                _ => 0,
            });
        let maximum = total.saturating_sub(viewport_height);
        let artifact = self.state.artifacts.entry(part_id.clone()).or_default();
        artifact.inner_scroll = match direction {
            ScrollDirection::Backward => artifact.inner_scroll.saturating_sub(rows),
            ScrollDirection::Forward => artifact.inner_scroll.saturating_add(rows).min(maximum),
            ScrollDirection::Start => 0,
            ScrollDirection::End => maximum,
        };
        // Terminal live-tail: follow only when parked at the end.
        artifact.follow_live = artifact.inner_scroll >= maximum;
        self.state.bump_artifacts_version();
    }

    fn copy_focused(&mut self) {
        let Some(part_id) = self.state.transcript.selected_part.as_ref() else {
            return;
        };
        // Force full body so copy keeps complete quality even if the row is collapsed.
        let display = ConversationDisplayList::build_with_materialize(
            self.conversation.presentation(),
            &self.state.artifacts,
            self.state.viewport.1,
            Some(part_id),
        );
        let Some(part) = display.parts.iter().find(|part| &part.id == part_id) else {
            return;
        };
        let text = match &part.kind {
            crate::tui_v2::presentation::transcript::DisplayPartKind::Tool(tool) => {
                if tool.artifact_lines.is_empty() {
                    format!("{} · {}", tool.label, tool.summary)
                } else {
                    tool.plain_lines().join("\n")
                }
            }
            crate::tui_v2::presentation::transcript::DisplayPartKind::Thinking {
                lines, ..
            } => lines.join("\n"),
            _ => part.measurement_text.clone().into_owned(),
        };
        if !crate::tui_support::utils::clipboard::write_clipboard_text(&text) {
            self.conversation.apply_event(LoopEvent::Error {
                error: "Could not write the focused content to the clipboard.".to_owned(),
            });
        }
    }

    fn move_interactive_focus(&mut self, direction: FocusDirection) {
        let viewport_height = self
            .last_layout
            .as_ref()
            .map_or(24, |layout| layout.viewport.height);
        let display = ConversationDisplayList::build(
            self.conversation.presentation(),
            &self.state.artifacts,
            viewport_height,
        );
        let ids = display.expandable_ids();
        let Some(next) = next_interactive_id(
            &ids,
            self.state.transcript.selected_part.as_ref(),
            direction,
        ) else {
            return;
        };
        self.state.transcript.selected_part = Some(next.clone());
        self.state.transcript.pending_anchor =
            Some(crate::tui_v2::layout::anchor::TranscriptAnchor::new(
                next.clone(),
                0,
                viewport_height.saturating_sub(1) / 2,
            ));
        self.state.transcript.follow_live = false;
        self.state.focus = crate::tui_v2::model::focus::FocusTarget::Transcript { part_id: next };
    }

    fn render(&mut self, frame: &mut ratatui::Frame) {
        self.refresh_workspace_chrome();
        self.sync_plugin_dock_focus();
        let theme = SemanticTheme::resolve(
            self.state.appearance.theme,
            self.state.capability.color_depth,
        );
        let inspector_requested =
            self.state.sidebar_visible && matches!(self.state.route, AppRoute::Conversation { .. });
        let wrap_width = usize::from(frame.area().width.saturating_sub(4).max(1));
        let composer_total_rows = self
            .state
            .composer
            .visual_row_count(wrap_width)
            .try_into()
            .unwrap_or(u16::MAX);
        // Field grows with content up to 4 content rows (+ borders in layout).
        let composer_content_rows = composer_total_rows.clamp(1, 4);
        let transcript_width = crate::tui_v2::layout::responsive::compose_route(
            frame.area(),
            inspector_requested,
            composer_content_rows,
        )
        .map(|geometry| {
            crate::tui_v2::layout::responsive::transcript_column_with_dock(
                geometry.primary,
                geometry.inspector.is_some(),
            )
            .width
        })
        .unwrap_or(frame.area().width.max(1));
        let inspect_part = self
            .state
            .overlay
            .as_ref()
            .and_then(|overlay| match &overlay.kind {
                crate::tui_v2::model::overlay::OverlayKind::FileArtifactInspector { part_id } => {
                    Some(part_id.clone())
                }
                _ => None,
            });
        if matches!(self.state.route, AppRoute::Conversation { .. }) {
            let cache_key = TranscriptCacheKey {
                projection_instance: self.conversation.instance_id(),
                projection_version: self.conversation.version(),
                artifacts_version: self.state.artifacts_version,
                viewport_height: frame.area().height,
                transcript_width,
                theme: self.state.appearance.theme,
                capability: self.state.capability,
                inspect_part: inspect_part.clone(),
            };
            let cache_hit = self
                .transcript_cache
                .as_ref()
                .is_some_and(|cache| cache.key == cache_key);
            if !cache_hit {
                let display = ConversationDisplayList::build_with_materialize(
                    self.conversation.presentation(),
                    &self.state.artifacts,
                    frame.area().height,
                    inspect_part.as_ref(),
                );
                let measured = display.measure(
                    &mut self.measurements,
                    transcript_width,
                    &self.state.artifacts,
                    self.state.appearance.theme,
                    self.state.capability,
                );
                let expandable_mask = display.expandable_mask();
                let spacing_before = display.spacing_before();
                self.transcript_cache = Some(TranscriptCache {
                    key: cache_key,
                    display,
                    measured,
                    expandable_mask,
                    spacing_before,
                });
            }
        } else {
            self.transcript_cache = None;
        }
        let fullscreen_artifact = self
            .state
            .artifacts
            .iter()
            .find_map(|(part_id, artifact)| artifact.fullscreen.then_some(part_id));
        let requested_anchor = self.state.transcript.pending_anchor.clone();
        let pass = self.layout_engine.layout(LayoutRequest {
            viewport: frame.area(),
            route: &self.state.route,
            overlay: self.state.overlay.as_ref(),
            focus: &self.state.focus,
            inspector_requested,
            dock_plan_ratio: self.state.dock.plan_ratio(),
            plugin_focused: self.state.dock.plugin_focused
                || matches!(self.state.focus, FocusTarget::PluginDock),
            fullscreen_artifact,
            decision_dock_height: decision_dock_height(
                self.conversation
                    .presentation()
                    .pending_interactions
                    .first(),
            ),
            composer_content_rows,
            composer_total_rows,
            composer_fullscreen: self.state.composer.fullscreen,
            composer_autocomplete_rows: if self.state.composer.autocomplete_open {
                crate::tui_v2::input::slash::suggestions_with_skills(
                    self.state.composer.text(),
                    &self.skill_slash_items,
                )
                .len()
                .try_into()
                .unwrap_or(u16::MAX)
            } else if self.state.composer.file_search_open {
                file_search::suggestions(
                    &self.project_entries,
                    self.state.composer.text(),
                    self.state.composer.cursor_byte(),
                )
                .len()
                .max(1)
                .try_into()
                .unwrap_or(u16::MAX)
            } else {
                0
            },
            transcript: self
                .transcript_cache
                .as_ref()
                .map(|cache| TranscriptRequest {
                    items: &cache.measured,
                    spacing_before: &cache.spacing_before,
                    expandable: &[],
                    expandable_mask: Some(&cache.expandable_mask),
                    anchor: if let Some(anchor) = requested_anchor.clone() {
                        AnchorMode::Fixed(anchor)
                    } else if self.state.transcript.follow_live {
                        AnchorMode::FollowLive
                    } else {
                        AnchorMode::ScrollTop(self.state.transcript.scroll_rows)
                    },
                    new_content_count: self.state.transcript.unseen_parts,
                }),
        });
        // Lock soft-wrap + viewport pan to the real composer content box so the
        // caret never paints outside the field when follow_cursor is on.
        if let Some(field) = pass
            .snapshot
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
        {
            let width = usize::from(field.width.saturating_sub(2).max(1));
            let rows = usize::from(field.height.saturating_sub(2).max(1));
            self.state.composer.sync_field_metrics(width, rows);
        }
        self.state.viewport = (frame.area().width, frame.area().height);
        let conversation = self
            .transcript_cache
            .as_ref()
            .map(|cache| ConversationRenderData {
                display: &cache.display,
                measured: &cache.measured,
                metadata: &self.conversation.presentation().metadata,
                pending: &self.conversation.presentation().pending_interactions,
            });
        render_preview(
            frame,
            &self.state,
            theme,
            &pass.snapshot,
            conversation,
            self.home.as_ref(),
            self.setup.as_ref(),
            &self.sessions,
            &self.project_entries,
            &self.processes,
            self.plan.as_ref(),
            &self.subagents,
            &self.subagent_inspector_messages,
            &self.skill_slash_items,
            &self.skill_origins,
            &self.registry_skills,
            &self.extensions,
            &self.controls,
            self.attachment_image.as_mut(),
            Some(&mut self.plugin_dock),
        );
        if requested_anchor.is_some() {
            self.state.transcript.scroll_rows = pass.snapshot.transcript.scroll_top;
            self.state.transcript.pending_anchor = None;
        }
        self.last_layout = Some(pass.snapshot);
    }

    /// Fast path during text-selection drag: reuse last layout and measurements.
    fn render_light(&mut self, frame: &mut ratatui::Frame<'_>) {
        let Some(layout) = self.last_layout.as_ref() else {
            self.render(frame);
            return;
        };
        let theme = SemanticTheme::resolve(
            self.state.appearance.theme,
            self.state.capability.color_depth,
        );
        let conversation = self
            .transcript_cache
            .as_ref()
            .map(|cache| ConversationRenderData {
                display: &cache.display,
                measured: &cache.measured,
                metadata: &self.conversation.presentation().metadata,
                pending: &self.conversation.presentation().pending_interactions,
            });
        render_preview(
            frame,
            &self.state,
            theme,
            layout,
            conversation,
            self.home.as_ref(),
            self.setup.as_ref(),
            &self.sessions,
            &self.project_entries,
            &self.processes,
            self.plan.as_ref(),
            &self.subagents,
            &self.subagent_inspector_messages,
            &self.skill_slash_items,
            &self.skill_origins,
            &self.registry_skills,
            &self.extensions,
            &self.controls,
            self.attachment_image.as_mut(),
            Some(&mut self.plugin_dock),
        );
    }

    fn active_draft_key(&self) -> String {
        if let Some(sid) = self.active_server_session_id.as_deref() {
            return sid.to_owned();
        }
        if let AppRoute::Conversation { session_id } = &self.state.route {
            let sid = session_id.as_str();
            if sid != "pending-server-session"
                && sid != "preview-session"
                && sid != "new-conversation"
            {
                return sid.to_owned();
            }
        }
        format!(
            "new:{}",
            mitsuro_core::storage::normalize_continuity_dir(&self.launch_working_dir)
                .unwrap_or_else(|| "global".to_owned())
        )
    }

    fn is_credential_or_setup_input(&self) -> bool {
        matches!(self.state.route, AppRoute::Setup)
            || self
                .state
                .overlay
                .as_ref()
                .is_some_and(|overlay| matches!(overlay.kind, OverlayKind::Connections))
    }

    fn sync_composer_draft_if_changed(&mut self) {
        if self.is_credential_or_setup_input() {
            return;
        }
        let Some(bridge) = &self.server_bridge else {
            return;
        };
        let current = self.state.composer.text();
        if current == self.last_synced_composer_text {
            return;
        }
        let next_text = current.to_owned();
        let cursor = u32::try_from(self.state.composer.cursor_byte()).ok();
        let draft_key = self.active_draft_key();
        let session_id = self.active_server_session_id.clone();
        self.last_synced_composer_text = next_text.clone();
        self.state.remote_typist = None;
        bridge.update_draft(&draft_key, session_id.as_deref(), next_text, cursor);
    }

    fn apply_remote_draft_dto(&mut self, draft: &mitsuro_protocol::SessionDraftDto) {
        if self.is_credential_or_setup_input() {
            return;
        }
        if draft.draft_key != self.active_draft_key() {
            return;
        }
        let my_client_id = self.server_bridge.as_ref().map(TuiServerBridge::client_id);
        if my_client_id.is_some() && draft.updated_by_client_id.as_deref() == my_client_id {
            return;
        }
        if self.state.composer.text() != draft.text {
            self.state
                .composer
                .apply_remote_draft(&draft.text, draft.cursor_offset.map(|n| n as usize));
        }
        self.last_synced_composer_text = draft.text.clone();
        if draft.text.is_empty() {
            self.state.remote_typist = None;
        } else if let Some(surface) = draft.updated_by_surface.as_deref() {
            self.state.remote_typist = Some(friendly_surface_label(surface));
        }
    }

    fn apply_remote_presence(
        &mut self,
        target_key: &str,
        clients: &[mitsuro_protocol::SyncPresenceClientDto],
    ) {
        if target_key != self.active_draft_key() {
            return;
        }
        let my_client_id = self.server_bridge.as_ref().map(TuiServerBridge::client_id);
        let remote_typist = clients
            .iter()
            .find(|client| {
                client.typing && my_client_id.is_none_or(|mine| client.client_id != mine)
            })
            .map(|client| friendly_surface_label(&client.surface));
        self.state.remote_typist = remote_typist;
    }

    fn upsert_server_session_summary(&mut self, summary: mitsuro_protocol::SyncSessionSummaryDto) {
        if !summary.session_type.eq_ignore_ascii_case("code") {
            return;
        }
        let entry = RecentSession {
            session_id: summary.id.clone(),
            title: summary.title.clone(),
            model: summary.model.clone(),
        };
        if let Some(pos) = self
            .sessions
            .iter()
            .position(|existing| existing.session_id == summary.id)
        {
            self.sessions.remove(pos);
        }
        self.sessions.insert(0, entry);
        if self.sessions.len() > 200 {
            self.sessions.truncate(200);
        }
        if let Some(home) = self.home.as_mut() {
            home.recent_sessions = self.sessions.iter().take(5).cloned().collect();
        }
        if self.active_server_session_id.as_deref() == Some(summary.id.as_str()) {
            self.conversation.set_title(Some(summary.title));
        }
    }

    fn remove_server_session_summary(&mut self, session_id: &str) {
        self.sessions
            .retain(|existing| existing.session_id != session_id);
        if let Some(home) = self.home.as_mut() {
            home.recent_sessions = self.sessions.iter().take(5).cloned().collect();
        }
    }

    fn handle_server_event(&mut self, event: TuiServerEvent) -> Redraw {
        match event {
            TuiServerEvent::LoadedSession {
                loaded,
                working_dir,
                work_mode,
                permission_mode,
                is_live,
                draft,
                cursor,
            } => {
                let sid = loaded.session_id.clone();
                self.active_server_session_id = Some(sid.clone());
                if let Some(runtime) = self.runtime.as_mut() {
                    runtime.sync_external_session_context(
                        Some(&sid),
                        working_dir.as_deref(),
                        Some(work_mode),
                        Some(permission_mode),
                    );
                }
                self.apply_loaded_session(loaded);
                let run_state = if is_live {
                    state::AgentRunState::Running
                } else {
                    state::AgentRunState::Idle
                };
                let _ = reduce(&mut self.state, UiAction::AgentRunChanged(run_state));
                self.sync_motion_regions();

                // Restore live draft without triggering an echo back to the server.
                if let Some(draft_dto) = draft {
                    self.state.composer.apply_remote_draft(
                        &draft_dto.text,
                        draft_dto.cursor_offset.map(|n| n as usize),
                    );
                    self.last_synced_composer_text = draft_dto.text.clone();
                    let my_client_id = self.server_bridge.as_ref().map(TuiServerBridge::client_id);
                    if !draft_dto.text.is_empty()
                        && draft_dto.updated_by_client_id.as_deref() != my_client_id
                    {
                        self.state.remote_typist = draft_dto
                            .updated_by_surface
                            .as_deref()
                            .map(friendly_surface_label);
                    } else {
                        self.state.remote_typist = None;
                    }
                } else {
                    self.state.composer.clear_all();
                    self.last_synced_composer_text.clear();
                    self.state.remote_typist = None;
                }

                if let Some(bridge) = &self.server_bridge {
                    bridge.subscribe_session(&sid, cursor.0, cursor.1, true);
                }
                Redraw::Full
            }
            TuiServerEvent::LoadSessionError { session_id, error } => {
                tracing::warn!(%session_id, %error, "Failed to load session from server");
                self.state.picker.error = Some(error);
                Redraw::Full
            }
            TuiServerEvent::SessionBound { session_id, title } => {
                self.active_server_session_id = Some(session_id.clone());
                self.conversation.set_session_id(&session_id);
                self.conversation.set_title(Some(title));
                if let Some(runtime) = self.runtime.as_mut() {
                    runtime.sync_external_session_context(Some(&session_id), None, None, None);
                }
                let _ = reduce(
                    &mut self.state,
                    UiAction::RouteChanged(AppRoute::Conversation {
                        session_id: SessionId::from_canonical(&session_id),
                    }),
                );
                Redraw::Full
            }
            TuiServerEvent::LocalStreamEvent { session_id, event } => {
                if self.active_server_session_id.as_deref() == Some(session_id.as_str()) {
                    self.handle_loop_event(event);
                    Redraw::Full
                } else {
                    Redraw::None
                }
            }
            TuiServerEvent::LocalStreamEnded { session_id } => {
                if self.active_server_session_id.as_deref() == Some(session_id.as_str()) {
                    let _ = reduce(
                        &mut self.state,
                        UiAction::AgentRunChanged(state::AgentRunState::Idle),
                    );
                    self.sync_motion_regions();
                    Redraw::Full
                } else {
                    Redraw::None
                }
            }
            TuiServerEvent::LocalStreamError { session_id, error } => {
                if session_id.is_empty()
                    || self.active_server_session_id.as_deref() == Some(session_id.as_str())
                {
                    self.conversation.apply_event(LoopEvent::Error { error });
                    let _ = reduce(
                        &mut self.state,
                        UiAction::AgentRunChanged(state::AgentRunState::Idle),
                    );
                    self.sync_motion_regions();
                    Redraw::Full
                } else {
                    Redraw::None
                }
            }
            TuiServerEvent::SessionsRefreshed(sessions) => {
                self.sessions = sessions;
                if let Some(home) = self.home.as_mut() {
                    home.recent_sessions = self.sessions.iter().take(5).cloned().collect();
                }
                Redraw::Full
            }
            TuiServerEvent::Sync(msg) => self.handle_sync_server_message(msg),
            TuiServerEvent::DevicePairingInvitation { invitation } => {
                self.state.device_pairing.loading = false;
                self.state.device_pairing.error = None;
                self.state.device_pairing.origin = Some(invitation.origin.clone());
                self.state.device_pairing.invitation_id = Some(invitation.id.clone());
                self.state.device_pairing.expires_at = Some(invitation.expires_at);
                let uri =
                    mitsuro_protocol::build_pairing_uri(&invitation.origin, &invitation.secret);
                match mitsuro_protocol::QrMatrix::encode(&uri) {
                    Ok(qr) => {
                        self.state.device_pairing.qr_lines = qr.render_unicode_half_blocks();
                        self.state.device_pairing.pair_uri = Some(uri);
                    }
                    Err(err) => {
                        self.state.device_pairing.qr_lines.clear();
                        self.state.device_pairing.pair_uri = None;
                        self.state.device_pairing.error =
                            Some(format!("Failed to encode pairing QR: {err}"));
                    }
                }
                Redraw::Full
            }
            TuiServerEvent::DevicePairingOverview(overview) => {
                self.state.device_pairing.pending = overview.pending;
                self.state.device_pairing.devices = overview.devices;
                let active_len = self
                    .state
                    .device_pairing
                    .devices
                    .iter()
                    .filter(|d| d.revoked_at.is_none())
                    .count();
                if active_len == 0 {
                    self.state.device_pairing.selected_device = 0;
                } else {
                    self.state.device_pairing.selected_device = self
                        .state
                        .device_pairing
                        .selected_device
                        .min(active_len - 1);
                }
                if let Some(expires_at) = self.state.device_pairing.expires_at {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs() as i64);
                    if now >= expires_at {
                        self.state.device_pairing.invitation_id = None;
                        self.state.device_pairing.pair_uri = None;
                        self.state.device_pairing.qr_lines.clear();
                        self.state.device_pairing.expires_at = None;
                    }
                }
                Redraw::Full
            }
            TuiServerEvent::DevicePairingNotice(msg) => {
                self.state.device_pairing.loading = false;
                self.state.device_pairing.error = None;
                self.state.device_pairing.notice = Some(msg);
                Redraw::Full
            }
            TuiServerEvent::DevicePairingError(msg) => {
                self.state.device_pairing.loading = false;
                self.state.device_pairing.error = Some(msg);
                Redraw::Full
            }
        }
    }

    fn handle_sync_server_message(&mut self, msg: mitsuro_protocol::SyncServerMessage) -> Redraw {
        use mitsuro_protocol::SyncServerMessage;
        match msg {
            SyncServerMessage::Welcome { .. } => {
                if let Some(bridge) = &self.server_bridge {
                    bridge.refresh_sessions();
                }
                Redraw::None
            }
            SyncServerMessage::SessionSynced {
                session_id,
                agent_state,
                recovery,
                draft,
                presence,
                ..
            } => {
                if self.active_server_session_id.as_deref() != Some(session_id.as_str()) {
                    return Redraw::None;
                }
                let is_live = matches!(agent_state.as_str(), "streaming" | "tool_executing");
                let locally_streaming = self
                    .server_bridge
                    .as_ref()
                    .is_some_and(|b| b.is_locally_streaming(&session_id));
                if !locally_streaming {
                    if let Some(recovery_val) = recovery {
                        if let Ok(parsed) = serde_json::from_value::<
                            mitsuro_core::storage::SessionRecoveryState,
                        >(recovery_val)
                        {
                            self.conversation.merge_recovery(&parsed);
                        }
                    }
                    let _ = reduce(
                        &mut self.state,
                        UiAction::AgentRunChanged(if is_live {
                            state::AgentRunState::Running
                        } else {
                            state::AgentRunState::Idle
                        }),
                    );
                    self.sync_motion_regions();
                }
                if let Some(draft_dto) = draft {
                    self.apply_remote_draft_dto(&draft_dto);
                }
                self.apply_remote_presence(&session_id, &presence);
                Redraw::Full
            }
            SyncServerMessage::DraftSynced { draft }
            | SyncServerMessage::DraftUpdated { draft } => {
                self.apply_remote_draft_dto(&draft);
                Redraw::Full
            }
            SyncServerMessage::PresenceUpdated {
                session_id,
                clients,
            } => {
                self.apply_remote_presence(&session_id, &clients);
                Redraw::Full
            }
            SyncServerMessage::UserMessageAdded {
                session_id,
                origin_client_id,
                content,
                ..
            } => {
                if self.active_server_session_id.as_deref() != Some(session_id.as_str()) {
                    return Redraw::None;
                }
                let my_client_id = self.server_bridge.as_ref().map(TuiServerBridge::client_id);
                let locally_streaming = self
                    .server_bridge
                    .as_ref()
                    .is_some_and(|b| b.is_locally_streaming(&session_id));
                if locally_streaming
                    || (my_client_id.is_some() && origin_client_id.as_deref() == my_client_id)
                {
                    return Redraw::None;
                }
                let text = extract_user_message_text(&content);
                if !text.is_empty() {
                    let msg_id = format!("remote-{}", self.next_message_id);
                    self.next_message_id = self.next_message_id.saturating_add(1);
                    self.conversation
                        .push_user_prompt(&msg_id, text, Vec::new(), false);
                }
                let _ = reduce(
                    &mut self.state,
                    UiAction::AgentRunChanged(state::AgentRunState::Running),
                );
                self.sync_motion_regions();
                Redraw::Full
            }
            SyncServerMessage::AgentEvent {
                session_id,
                generation,
                sequence,
                event,
            } => {
                if let Some(bridge) = &self.server_bridge {
                    bridge.note_stream_cursor(&session_id, generation, sequence);
                    if bridge.is_locally_streaming(&session_id) {
                        return Redraw::None;
                    }
                }
                if self.active_server_session_id.as_deref() != Some(session_id.as_str()) {
                    return Redraw::None;
                }
                if let Some(loop_event) = agentic_event_json_to_loop_event(&event) {
                    let is_finish = matches!(loop_event, LoopEvent::Finished { .. });
                    if !is_finish && matches!(self.state.agent_run, state::AgentRunState::Idle) {
                        let _ = reduce(
                            &mut self.state,
                            UiAction::AgentRunChanged(state::AgentRunState::Running),
                        );
                        self.sync_motion_regions();
                    }
                    self.handle_loop_event(loop_event);
                    Redraw::Full
                } else {
                    Redraw::None
                }
            }
            SyncServerMessage::SessionStateChanged {
                session_id,
                agent_state,
            } => {
                if self.active_server_session_id.as_deref() != Some(session_id.as_str()) {
                    return Redraw::None;
                }
                let locally_streaming = self
                    .server_bridge
                    .as_ref()
                    .is_some_and(|b| b.is_locally_streaming(&session_id));
                if locally_streaming {
                    return Redraw::None;
                }
                let next_state = match agent_state.as_str() {
                    "streaming" | "tool_executing" => state::AgentRunState::Running,
                    _ => state::AgentRunState::Idle,
                };
                if self.state.agent_run != next_state {
                    let _ = reduce(&mut self.state, UiAction::AgentRunChanged(next_state));
                    self.sync_motion_regions();
                    Redraw::Full
                } else {
                    Redraw::None
                }
            }
            SyncServerMessage::ApprovalResolved {
                session_id,
                tool_call_id,
                approved,
            } => {
                if self.active_server_session_id.as_deref() != Some(session_id.as_str()) {
                    return Redraw::None;
                }
                self.handle_loop_event(if approved {
                    LoopEvent::ToolApproved { id: tool_call_id }
                } else {
                    LoopEvent::ToolDenied { id: tool_call_id }
                });
                Redraw::Full
            }
            SyncServerMessage::InteractionResolved {
                session_id,
                tool_call_id,
                result,
            } => {
                if self.active_server_session_id.as_deref() != Some(session_id.as_str()) {
                    return Redraw::None;
                }
                self.handle_loop_event(LoopEvent::ToolResult {
                    id: tool_call_id,
                    output: result,
                    is_error: false,
                });
                Redraw::Full
            }
            SyncServerMessage::SessionCreated { session }
            | SyncServerMessage::SessionUpdated { session } => {
                self.upsert_server_session_summary(session);
                Redraw::Full
            }
            SyncServerMessage::SessionDeleted { session_id } => {
                self.remove_server_session_summary(&session_id);
                Redraw::Full
            }
            SyncServerMessage::DraftAck { .. }
            | SyncServerMessage::QueueUpdated { .. }
            | SyncServerMessage::TasksUpdated { .. }
            | SyncServerMessage::ActiveContextChanged { .. }
            | SyncServerMessage::GitChanged { .. }
            | SyncServerMessage::Error { .. }
            | SyncServerMessage::Pong => Redraw::None,
        }
    }
}

pub async fn run_with_options(
    options: crate::tui_v2::TuiLaunchOptions,
) -> Result<crate::tui_v2::TuiOutcome> {
    if let Some(ref cwd) = options.cwd {
        std::env::set_current_dir(cwd)?;
    }
    let launch_cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let launch_cwd_str = launch_cwd.to_string_lossy().to_string();
    let mut app = PreviewApp::initialize().await?;
    app.launch_working_dir = launch_cwd_str.clone();
    if let Some(runtime) = app.runtime.as_mut() {
        if options.yolo {
            app.controls = runtime
                .set_permission_mode(mitsuro_core::tools::registry::PermissionMode::Autonomous);
        }
        if let Some(ref model_slug) = options.model {
            if let Err(error) = runtime.select_model_by_slug(model_slug).await {
                tracing::warn!(%error, model = %model_slug, "Ignoring unknown --model override");
            } else {
                app.controls = runtime.controls_snapshot();
                app.home = Some(runtime.home_snapshot());
            }
        }
    }

    if let Some((bridge, server_rx)) = TuiServerBridge::connect(
        options.local_only,
        options.server_url.as_deref(),
        &launch_cwd,
    )
    .await
    {
        bridge.refresh_sessions();
        let continuity = bridge.fetch_continuity(&launch_cwd_str).await.ok();
        let target_session = match options.resume_session_id.as_deref() {
            Some(crate::oneshot::RESUME_LATEST_SENTINEL) => continuity.as_ref().and_then(|c| {
                c.directory_session_id
                    .clone()
                    .or_else(|| c.recommended_session_id.clone())
            }),
            Some(explicit) => Some(explicit.to_owned()),
            None if !matches!(app.state.route, AppRoute::Setup) => continuity
                .as_ref()
                .and_then(|c| c.directory_session_id.clone()),
            None => None,
        };
        if let Some(session_id) = target_session {
            bridge.load_session(&session_id);
        } else {
            let draft_key = app.active_draft_key();
            bridge.subscribe_draft(&draft_key);
        }
        app.server_bridge = Some(bridge);
        app.server_events = Some(server_rx);
    } else if let Some(ref resume_arg) = options.resume_session_id {
        if let Some(resolved) =
            crate::oneshot::resolve_local_resume_session(resume_arg, &launch_cwd)
        {
            app.open_session_by_id(&resolved);
        }
    }
    let mut terminal = TerminalSession::enter()?;
    let mut events = EventStream::new();
    let motion_started = std::time::Instant::now();
    // Prefer the splash cadence while Home is alive; falls back fine for
    // conversation spinners (they key off elapsed_ms, not tick count).
    // Splash uses a faster cadence; agent spinners use the slower shared clock.
    // Rebuild the interval when the mode changes so we never leave a 16ms timer
    // armed after the wordmark settles (that starves input under load).
    let mut splash_motion = true;
    let mut motion_tick =
        tokio::time::interval(crate::tui_v2::motion::clock::SPLASH_FRAME_INTERVAL);
    motion_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dock_tick_ms: u64 = 50;
    let mut dock_tick = tokio::time::interval(Duration::from_millis(dock_tick_ms));
    dock_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    terminal.draw_with_post_flush(
        &mut app,
        |app, frame| app.render(frame),
        |app, mut writer| app.plugin_dock.flush_kitty(&mut writer),
    )?;

    while !app.state.should_exit() {
        enum NextEvent {
            Terminal(Option<std::io::Result<Event>>),
            Server(Option<Box<TuiServerEvent>>),
            StartupWarmup(Option<StartupWarmup>),
            Loop(Option<LoopEvent>),
            Auth(Option<crate::tui_support::utils::OAuthStatusUpdate>),
            Setup(Option<SetupServiceUpdate>),
            ChildWake(Option<mitsuro_core::agent::ChildCompletionEvent>),
            ChildProgress(Option<mitsuro_core::agent::ChildAgentSnapshot>),
            Compaction(Option<Result<(), String>>),
            ExtensionToggle(Option<Result<(), String>>),
            RegistryBrowse(Option<Result<Vec<mitsuro_core::skills::RemoteSkillEntry>, String>>),
            RegistryInstall(Option<Result<mitsuro_core::skills::InstalledSkillReport, String>>),
            Update(Option<mitsuro_core::updater::UpdateStatus>),
            DockTick,
            Motion(u64),
        }
        let edge_scrolling = app.state.mouse.edge_scroll.is_active();
        let subagent_inspector_open = matches!(
            app.state.overlay.as_ref().map(|o| &o.kind),
            Some(OverlayKind::SubagentInspector { .. })
        );
        let desired_dock_tick_ms = if app.state.overlay.is_none() && app.state.sidebar_visible {
            app.plugin_dock.tick_interval_ms()
        } else {
            None
        };
        let wants_dock_tick = desired_dock_tick_ms.is_some();
        if let Some(ms) = desired_dock_tick_ms {
            if ms != dock_tick_ms {
                dock_tick_ms = ms;
                dock_tick = tokio::time::interval(Duration::from_millis(dock_tick_ms));
                dock_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                dock_tick.reset();
            }
        }
        let wants_motion = edge_scrolling
            || (app.state.appearance.motion.wants_tick()
                && (app.state.overlay.is_none() || subagent_inspector_open));
        let home_splash = matches!(app.state.route, AppRoute::Home) && !app.state.splash.settled;
        // Edge-scroll wants a snappy cadence (~60fps); splash keeps its own clock.
        let want_splash_cadence = home_splash && !edge_scrolling;
        if want_splash_cadence != splash_motion {
            splash_motion = want_splash_cadence;
            let period = if splash_motion {
                crate::tui_v2::motion::clock::SPLASH_FRAME_INTERVAL
            } else {
                crate::tui_v2::motion::clock::MOTION_FRAME_INTERVAL
            };
            motion_tick = tokio::time::interval(period);
            motion_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // Consume the immediate first tick so we don't redraw twice in a row.
            motion_tick.reset();
        }
        let next = {
            let server_events = &mut app.server_events;
            let startup_warmup = &mut app.startup_warmup;
            let loop_events = &mut app.loop_events;
            let auth_events = &mut app.auth_events;
            let setup_events = &mut app.setup_events;
            let child_wake_events = &mut app.child_wake_events;
            let child_progress_events = &mut app.child_progress_events;
            let compaction = &mut app.compaction;
            let extension_toggle = &mut app.extension_toggle;
            let registry_browse = &mut app.registry_browse;
            let registry_install = &mut app.registry_install;
            let update_events = &mut app.update_events;
            // Prefer terminal input over motion so splash/spinner ticks cannot
            // monopolize the loop and make typing feel frozen.
            tokio::select! {
                biased;
                event = events.next() => NextEvent::Terminal(event),
                event = async {
                    match server_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<TuiServerEvent>>().await,
                    }
                } => NextEvent::Server(event.map(Box::new)),
                event = async {
                    match startup_warmup.as_mut() {
                        Some(receiver) => receiver.await.ok(),
                        None => std::future::pending::<Option<StartupWarmup>>().await,
                    }
                } => NextEvent::StartupWarmup(event),
                event = async {
                    match loop_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<LoopEvent>>().await,
                    }
                } => NextEvent::Loop(event),
                event = async {
                    match auth_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<crate::tui_support::utils::OAuthStatusUpdate>>().await,
                    }
                } => NextEvent::Auth(event),
                event = async {
                    match setup_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<SetupServiceUpdate>>().await,
                    }
                } => NextEvent::Setup(event),
                event = async {
                    match child_wake_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<mitsuro_core::agent::ChildCompletionEvent>>().await,
                    }
                } => NextEvent::ChildWake(event),
                event = async {
                    match child_progress_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<mitsuro_core::agent::ChildAgentSnapshot>>().await,
                    }
                } => NextEvent::ChildProgress(event),
                event = async {
                    match compaction.as_mut() {
                        Some(receiver) => receiver.await.ok(),
                        None => std::future::pending::<Option<Result<(), String>>>().await,
                    }
                } => NextEvent::Compaction(event),
                event = async {
                    match extension_toggle.as_mut() {
                        Some(receiver) => receiver.await.ok(),
                        None => std::future::pending::<Option<Result<(), String>>>().await,
                    }
                } => NextEvent::ExtensionToggle(event),
                event = async {
                    match registry_browse.as_mut() {
                        Some(receiver) => receiver.await.ok(),
                        None => std::future::pending::<Option<Result<Vec<mitsuro_core::skills::RemoteSkillEntry>, String>>>().await,
                    }
                } => NextEvent::RegistryBrowse(event),
                event = async {
                    match registry_install.as_mut() {
                        Some(receiver) => receiver.await.ok(),
                        None => std::future::pending::<Option<Result<mitsuro_core::skills::InstalledSkillReport, String>>>().await,
                    }
                } => NextEvent::RegistryInstall(event),
                event = async {
                    match update_events.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending::<Option<mitsuro_core::updater::UpdateStatus>>().await,
                    }
                } => NextEvent::Update(event),
                _ = dock_tick.tick(), if wants_dock_tick => {
                    NextEvent::DockTick
                }
                _ = motion_tick.tick(), if wants_motion => {
                    NextEvent::Motion(motion_started.elapsed().as_millis().try_into().unwrap_or(u64::MAX))
                }
            }
        };
        let redraw = match next {
            // Never poll EventStream with now_or_never: Pending arms crossterm's
            // wake thread with a disposable waker and can leave input permanently
            // unwakeable once motion ticks stop after the splash settles.
            NextEvent::Terminal(Some(event)) => {
                let redraw = app.handle_event(event?);
                app.sync_composer_draft_if_changed();
                redraw
            }
            NextEvent::Terminal(None) => bail!("terminal event stream ended unexpectedly"),
            NextEvent::Server(Some(server_event)) => app.handle_server_event(*server_event),
            NextEvent::Server(None) => {
                app.server_events = None;
                Redraw::None
            }
            NextEvent::StartupWarmup(Some(warmup)) => {
                app.startup_warmup = None;
                if let Some(runtime) = app.runtime.as_mut() {
                    runtime.set_project_entries(warmup.project_entries.clone());
                }
                app.project_entries = warmup.project_entries;
                app.extensions = warmup.extensions;
                app.skill_slash_items = warmup.skill_slash_items;
                app.skill_origins = warmup.skill_origins;
                app.plugin_dock
                    .apply_discovered_catalog(warmup.dock_manifests, warmup.dock_gb_summary);
                Redraw::Full
            }
            NextEvent::StartupWarmup(None) => {
                app.startup_warmup = None;
                Redraw::None
            }
            NextEvent::Loop(Some(event)) => {
                app.handle_loop_event_batch(event, || {});
                Redraw::Full
            }
            NextEvent::Loop(None) => {
                app.loop_events = None;
                app.loop_input = None;
                let _ = reduce(
                    &mut app.state,
                    UiAction::AgentRunChanged(state::AgentRunState::Idle),
                );
                Redraw::Full
            }
            NextEvent::Auth(Some(update)) => {
                app.handle_oauth_update(update).await;
                Redraw::Full
            }
            NextEvent::Auth(None) => {
                app.auth_events = None;
                if matches!(
                    app.state.setup.step,
                    SetupStep::OAuthWaiting | SetupStep::OAuthPasteCode
                ) {
                    app.state.setup.error =
                        Some("Authentication ended before it completed.".to_owned());
                    app.state.setup.step = SetupStep::AuthMethod;
                }
                Redraw::Full
            }
            NextEvent::Setup(Some(update)) => {
                app.handle_setup_service_update(update).await;
                Redraw::Full
            }
            NextEvent::Setup(None) => {
                app.setup_events = None;
                if app.state.setup.step == SetupStep::CatalogLoading {
                    app.state.setup.error =
                        Some("The model catalog refresh ended unexpectedly.".to_owned());
                    app.state.setup.step = SetupStep::Model;
                }
                Redraw::Full
            }
            NextEvent::ChildWake(Some(event)) => {
                app.handle_child_completion(event);
                Redraw::Full
            }
            NextEvent::ChildWake(None) => {
                app.child_wake_events = None;
                Redraw::None
            }
            NextEvent::ChildProgress(Some(snapshot)) => {
                app.handle_child_progress(snapshot);
                Redraw::Full
            }
            NextEvent::ChildProgress(None) => {
                app.child_progress_events = None;
                Redraw::None
            }
            NextEvent::Compaction(Some(result)) => {
                app.compaction = None;
                app.finish_manual_compaction(result);
                Redraw::Full
            }
            NextEvent::Compaction(None) => {
                app.compaction = None;
                app.finish_manual_compaction(Err(
                    "Compaction task ended before returning a result.".to_owned(),
                ));
                Redraw::Full
            }
            NextEvent::ExtensionToggle(result) => {
                app.extension_toggle = None;
                app.finish_extension_toggle(result.unwrap_or_else(|| {
                    Err("Extension action ended before returning a result.".to_owned())
                }))
                .await;
                Redraw::Full
            }
            NextEvent::RegistryBrowse(result) => {
                app.registry_browse = None;
                app.finish_registry_browse(result.unwrap_or_else(|| {
                    Err("Registry request ended before returning a result.".to_owned())
                }));
                Redraw::Full
            }
            NextEvent::RegistryInstall(result) => {
                app.registry_install = None;
                app.finish_registry_install(result.unwrap_or_else(|| {
                    Err("Skill install ended before returning a result.".to_owned())
                }))
                .await;
                Redraw::Full
            }
            NextEvent::Update(Some(status)) => {
                app.handle_update_status(status);
                Redraw::Full
            }
            NextEvent::Update(None) => {
                app.update_events = None;
                Redraw::None
            }
            NextEvent::DockTick => {
                if app.plugin_dock.tick(dock_tick_ms as u32) {
                    Redraw::Full
                } else {
                    Redraw::None
                }
            }
            NextEvent::Motion(elapsed_ms) => {
                let mut need = Redraw::None;
                if app.process_selection_edge_scroll() {
                    need = Redraw::Full;
                }
                if app.state.appearance.motion.wants_tick() {
                    let _ = reduce(&mut app.state, UiAction::MotionAdvancedTo(elapsed_ms));
                    if matches!(app.state.route, AppRoute::Home) {
                        let wall = app.state.appearance.motion.clock.elapsed_ms();
                        app.state
                            .splash
                            .mark_settled_if_ready(wall, app.state.appearance.motion.preference);
                        // Stroke-in only — stop ticking once the wordmark is settled.
                        app.state
                            .appearance
                            .motion
                            .set_active_regions(u8::from(!app.state.splash.settled));
                    }
                    need = Redraw::Full;
                }
                need
            }
        };
        match redraw {
            Redraw::None => {}
            Redraw::Light => {
                terminal.draw_with_post_flush(
                    &mut app,
                    |app, frame| app.render_light(frame),
                    |app, mut writer| app.plugin_dock.flush_kitty(&mut writer),
                )?;
            }
            Redraw::Full => {
                terminal.draw_with_post_flush(
                    &mut app,
                    |app, frame| app.render(frame),
                    |app, mut writer| app.plugin_dock.flush_kitty(&mut writer),
                )?;
            }
        }
    }

    let outcome = if let Some(version) = app.state.apply_update_version() {
        crate::tui_v2::TuiOutcome::ApplyUpdate { version }
    } else {
        crate::tui_v2::TuiOutcome::Quit
    };

    if let Some(runtime) = &app.runtime {
        runtime.shutdown().await;
    }

    Ok(outcome)
}

/// Char-safe inclusive slice for selection copy.
fn slice_inclusive(text: &str, a: usize, b: usize) -> String {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let start = text.floor_char_boundary(lo.min(text.len()));
    let end = inclusive_end_boundary(text, hi);
    if start >= end {
        String::new()
    } else {
        text[start..end].to_owned()
    }
}

fn inclusive_end_boundary(text: &str, offset: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let offset = text.floor_char_boundary(offset.min(text.len()));
    if offset >= text.len() {
        return text.len();
    }
    // Include the character that starts at `offset`.
    text[offset..]
        .chars()
        .next()
        .map(|ch| offset + ch.len_utf8())
        .unwrap_or(text.len())
}

/// Reconstruct selectable plain text from measured rows (matches hit-test offsets).
fn measured_plain_text(part: &crate::tui_v2::layout::measure::MeasuredPart) -> String {
    let mut out = String::new();
    for (index, row) in part.rows.iter().enumerate() {
        if index > 0 {
            // measure_from_markdown_lines inserts a synthetic gap of 1 between rows.
            while out.len() < row.source_start {
                out.push('\n');
            }
        } else {
            while out.len() < row.source_start {
                out.push('\n');
            }
        }
        out.push_str(&row.text);
    }
    out
}

fn slice_measured_inclusive(
    part: &crate::tui_v2::layout::measure::MeasuredPart,
    a: usize,
    b: usize,
) -> String {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let plain = measured_plain_text(part);
    if plain.is_empty() {
        // Empty chrome rows (user bubble borders) — fall back to joining row text.
        return part
            .rows
            .iter()
            .map(|row| row.text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
    }
    slice_inclusive(&plain, lo, hi)
}

fn slice_measured_from(
    part: &crate::tui_v2::layout::measure::MeasuredPart,
    start: usize,
) -> String {
    let plain = measured_plain_text(part);
    let start = plain.floor_char_boundary(start.min(plain.len()));
    plain[start..].to_owned()
}

fn slice_measured_until_inclusive(
    part: &crate::tui_v2::layout::measure::MeasuredPart,
    end: usize,
) -> String {
    let plain = measured_plain_text(part);
    let end = inclusive_end_boundary(&plain, end);
    plain[..end].to_owned()
}

#[cfg(test)]
mod measured_selection_copy_tests {
    use super::{measured_plain_text, slice_measured_inclusive};
    use crate::tui_v2::{
        layout::measure::{ExpansionMode, MeasuredPart, MeasuredRow, MeasurementKey, ThemeMetrics},
        model::{
            artifact::PartId,
            capability::{CapabilityProfile, ColorDepth, GlyphMode},
        },
        presentation::theme::ThemeKind,
    };

    fn part_with_rows(rows: Vec<MeasuredRow>) -> MeasuredPart {
        MeasuredPart {
            key: MeasurementKey {
                part_id: PartId::from_semantic("p1"),
                revision: 1,
                width: 40,
                expansion: ExpansionMode::Collapsed,
                theme_metrics: ThemeMetrics::new(ThemeKind::MitsuroDark),
                capability: CapabilityProfile {
                    glyph_mode: GlyphMode::Unicode,
                    color_depth: ColorDepth::TrueColor,
                },
            },
            rows,
            markdown: None,
            weight: 32,
        }
    }

    #[test]
    fn measured_copy_uses_rendered_row_offsets_not_raw_markdown() {
        // Mirrors measure_from_markdown_lines: row0 0..5, gap, row1 6..11
        let part = part_with_rows(vec![
            MeasuredRow {
                text: "hello".into(),
                source_start: 0,
                source_end: 5,
                column_offsets: vec![0, 1, 2, 3, 4, 5],
            },
            MeasuredRow {
                text: "world".into(),
                source_start: 6,
                source_end: 11,
                column_offsets: vec![6, 7, 8, 9, 10, 11],
            },
        ]);
        assert_eq!(measured_plain_text(&part), "hello\nworld");
        // Select "wor" on second line (offsets 6,7,8)
        assert_eq!(slice_measured_inclusive(&part, 6, 8), "wor");
        // Cross-line selection
        assert_eq!(slice_measured_inclusive(&part, 3, 8), "lo\nwor");
    }
}

fn bracket_ref_at_byte(text: &str, byte: usize) -> Option<(usize, usize, String)> {
    let byte = byte.min(text.len());
    let mut depth_start = None;
    for (idx, ch) in text.char_indices() {
        if ch == '[' {
            depth_start = Some(idx);
        } else if ch == ']' {
            if let Some(start) = depth_start {
                let end = idx + ch.len_utf8();
                if byte >= start && byte < end {
                    let inner = text[start + 1..idx].to_owned();
                    if !inner.is_empty() {
                        return Some((start, end, inner));
                    }
                }
                depth_start = None;
            }
        }
    }
    None
}

fn dirs_next_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

fn attachment_preview_for_path(path: &std::path::Path, label: &str) -> AttachmentPreview {
    let title = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(label)
        .to_owned();
    if !path.exists() {
        return AttachmentPreview {
            title,
            kind_label: "Missing file".to_owned(),
            detail: path.display().to_string(),
            body: "This path does not exist on disk.".to_owned(),
            image_path: None,
        };
    }
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind_label = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => "Image file",
        "pdf" => "PDF",
        "rs" | "ts" | "tsx" | "js" | "py" | "md" | "txt" | "toml" | "json" | "yaml" | "yml" => {
            "Text file"
        }
        _ => "File",
    }
    .to_owned();
    let body = if matches!(
        ext.as_str(),
        "rs" | "ts" | "tsx" | "js" | "py" | "md" | "txt" | "toml" | "json" | "yaml" | "yml"
    ) {
        std::fs::read_to_string(path)
            .map(|content| content.lines().take(40).collect::<Vec<_>>().join("\n"))
            .unwrap_or_else(|error| format!("Could not read file: {error}"))
    } else if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "pdf"
    ) {
        format!(
            "Binary {} attachment.\nOpen in an external viewer for full graphics.\n\n{}",
            kind_label.to_ascii_lowercase(),
            path.display()
        )
    } else {
        format!("Attached path:\n{}", path.display())
    };
    let image_path = matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
    .then(|| path.to_path_buf());
    AttachmentPreview {
        title,
        kind_label,
        detail: format!("{} · {size} bytes", path.display()),
        body,
        image_path,
    }
}

/// Bracket file-looking tokens on paste (legacy input-bar behavior, light).
fn prepare_pasted_composer_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return text.to_owned();
    }
    // Single path-like token → wrap for attachment preview.
    if !trimmed.contains(|c: char| c.is_whitespace())
        && !trimmed.starts_with('[')
        && (trimmed.starts_with('/')
            || trimmed.starts_with("~/")
            || trimmed.contains('/')
                && trimmed
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| !ext.is_empty() && ext.len() <= 8))
    {
        return format!("[{trimmed}]");
    }
    text.to_owned()
}

fn composer_key_action(
    state: &UiState,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> Option<UiAction> {
    if matches!(state.route, AppRoute::Setup) || !state.focus.is_composer() {
        return None;
    }
    if modifiers == KeyModifiers::CONTROL
        || modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
    {
        return match code {
            KeyCode::Char('w') | KeyCode::Char('W') => Some(UiAction::ComposerDeletePreviousWord),
            KeyCode::Char('u') | KeyCode::Char('U') => Some(UiAction::ComposerClearToLineStart),
            // Full clear of the input bar (not kill-to-start).
            KeyCode::Char('c') | KeyCode::Char('C') => Some(UiAction::ComposerClear),
            // Ctrl+V is handled before this via system clipboard paste.
            _ => None,
        };
    }
    if modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return None;
    }
    match code {
        KeyCode::Char(character) => Some(UiAction::ComposerInserted(character.to_string())),
        KeyCode::Backspace => Some(UiAction::ComposerBackspace),
        KeyCode::Left => Some(UiAction::ComposerMoveLeft),
        KeyCode::Right => Some(UiAction::ComposerMoveRight),
        KeyCode::Home => Some(UiAction::ComposerMoveLineStart),
        KeyCode::End => Some(UiAction::ComposerMoveLineEnd),
        KeyCode::Up => Some(UiAction::ComposerMoveVisualLine { forward: false }),
        KeyCode::Down => Some(UiAction::ComposerMoveVisualLine { forward: true }),
        _ => None,
    }
}

fn decision_target(pending: &PendingInteraction) -> DecisionTarget {
    match pending {
        PendingInteraction::ToolApproval(value) => DecisionTarget {
            session_id: value.session_id.clone(),
            tool_call_id: value.tool_call_id.clone(),
            kind: DecisionTargetKind::ToolApproval,
        },
        PendingInteraction::Questions(value) => DecisionTarget {
            session_id: value.session_id.clone(),
            tool_call_id: value.tool_call_id.clone(),
            kind: DecisionTargetKind::Questions,
        },
        PendingInteraction::PlanConfirm(value) => DecisionTarget {
            session_id: value.session_id.clone(),
            tool_call_id: value.tool_call_id.clone(),
            kind: DecisionTargetKind::PlanConfirmation,
        },
    }
}

fn decision_dock_height(pending: Option<&PendingInteraction>) -> u16 {
    match pending {
        Some(PendingInteraction::ToolApproval(_)) => 3,
        Some(PendingInteraction::PlanConfirm(_)) => 4,
        // Outer dock height (includes Full border ×2). Inner body is:
        // question + options + footer. No title strip.
        Some(PendingInteraction::Questions(value)) => {
            let max_options = value
                .questions
                .iter()
                .map(|question| question.options.len())
                .max()
                .unwrap_or(0);
            u16::try_from(max_options)
                .unwrap_or(u16::MAX)
                .saturating_add(4) // border×2 + question + footer
                .clamp(5, 12)
        }
        None => 0,
    }
}

fn next_interactive_id(
    ids: &[PartId],
    selected: Option<&PartId>,
    direction: FocusDirection,
) -> Option<PartId> {
    if ids.is_empty() {
        return None;
    }
    let current = selected.and_then(|selected| ids.iter().position(|id| id == selected));
    let index = match (current, direction) {
        (Some(index), FocusDirection::Previous) => {
            index.checked_sub(1).unwrap_or(ids.len().saturating_sub(1))
        }
        (Some(index), FocusDirection::Next) => (index + 1) % ids.len(),
        (None, FocusDirection::Previous) => ids.len().saturating_sub(1),
        (None, FocusDirection::Next) => 0,
    };
    ids.get(index).cloned()
}

fn part_count(
    presentation: &crate::tui_v2::model::conversation::ConversationPresentation,
) -> usize {
    presentation
        .turns
        .iter()
        .map(|turn| turn.parts.len() + usize::from(turn.user.is_some()))
        .sum()
}

fn serialize_question_answers(
    pending: &crate::tui_v2::model::conversation::PendingQuestions,
    selected_answers: &[QuestionAnswer],
) -> String {
    let answers = pending
        .questions
        .iter()
        .zip(selected_answers)
        .map(|(question, answer)| {
            let value = match answer {
                QuestionAnswer::Single(label) => serde_json::Value::String(label.clone()),
                QuestionAnswer::Multiple(labels) => serde_json::Value::Array(
                    labels
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            };
            (question.header.clone(), value)
        })
        .collect::<serde_json::Map<_, _>>();
    serde_json::json!({ "answers": answers }).to_string()
}

fn cycle_index(current: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    if forward {
        (current + 1) % count
    } else {
        current.checked_sub(1).unwrap_or(count - 1)
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use mitsuro_core::{
        agent::loop_events::LoopStopReason,
        ai::{
            models::{ApiFormat, ModelKey},
            providers::ProviderId,
        },
        storage::{
            PartialAssistantState, PendingInteractionSnapshot, RecoveryDecision,
            RecoveryNonResumableReason, RecoveryStatus, SessionRecoveryState,
        },
    };
    use ratatui::{backend::TestBackend, Terminal};
    use serde_json::json;

    use super::*;
    use crate::tui_v2::{
        motion::preference::MotionPreference,
        services::{ExtensionRow, SetupModel, SetupProvider},
    };

    fn unicode_capability() -> CapabilityProfile {
        CapabilityProfile::from_environment(Some("xterm-256color"), Some("truecolor"), false, false)
    }

    #[test]
    fn quit_is_registered_and_plain_input_is_preserved() {
        let mut app = PreviewApp {
            state: UiState::preview(CapabilityProfile::from_environment(
                Some("xterm-256color"),
                Some("truecolor"),
                false,
                false,
            )),
            layout_engine: LayoutEngine::default(),
            measurements: MeasurementCache::default(),
            last_layout: None,
            transcript_cache: None,
            conversation: ConversationProjection::new("preview-session"),
            next_message_id: 1,
            runtime: None,
            startup_warmup: None,
            loop_events: None,
            loop_input: None,
            compaction: None,
            extension_toggle: None,
            registry_browse: None,
            registry_install: None,
            auth_events: None,
            setup_events: None,
            child_wake_events: None,
            child_progress_events: None,
            update_events: None,
            home: None,
            setup: None,
            sessions: Vec::new(),
            project_entries: Vec::new(),
            processes: Vec::new(),
            plan: None,
            subagents: Vec::new(),
            subagent_inspector_messages: Vec::new(),
            skill_slash_items: Vec::new(),
            skill_origins: Vec::new(),
            registry_skills: Vec::new(),
            extensions: Vec::new(),
            controls: ControlSnapshot::default(),
            pending_clipboard_images: std::collections::HashMap::new(),
            attachment_image: None,
            attachment_image_key: None,
            graphics: crate::tui_support::graphics::GraphicsContext { picker: None },
            plugin_dock: crate::tui_v2::plugin_dock::PluginDockManager::lazy(),
            last_git_poll: std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(60))
                .unwrap_or_else(std::time::Instant::now),
            git_poll_rx: None,
            last_ctrl_c_at: None,
            server_bridge: None,
            server_events: None,
            active_server_session_id: None,
            last_synced_composer_text: String::new(),
            launch_working_dir: std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| ".".to_owned()),
        };

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(!app.state.should_exit());
        assert_eq!(app.state.composer.text(), "q");

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert!(app.state.should_exit());
    }

    #[test]
    fn ctrl_u_installs_an_available_update_and_otherwise_kills_the_composer_line() {
        let mut app = PreviewApp::preview();
        app.dispatch(UiAction::ComposerInserted("keep this".to_owned()));
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert_eq!(app.state.composer.text(), "");
        assert!(!matches!(
            app.state.lifecycle,
            state::AppLifecycle::ApplyUpdateRequested
        ));

        app.state.update = Some(state::UpdateNotice {
            current_version: "0.9.22".to_owned(),
            new_version: "0.9.23".to_owned(),
            can_apply: true,
            hint: "Ctrl+U to install".to_owned(),
        });
        app.dispatch(UiAction::ComposerInserted("draft".to_owned()));
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert_eq!(app.state.apply_update_version().as_deref(), Some("0.9.23"));
    }

    #[test]
    fn home_submit_routes_to_a_typed_conversation_and_clears_composer() {
        let mut app = PreviewApp::preview();
        assert!(app
            .handle_event(Event::Paste("Build the clean TUI.".to_owned()))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());

        assert!(matches!(app.state.route, AppRoute::Conversation { .. }));
        assert!(app.state.composer.text().is_empty());
        assert_eq!(
            app.conversation.presentation().turns[0]
                .user
                .as_ref()
                .expect("user prompt")
                .text,
            "Build the clean TUI."
        );
    }

    #[test]
    fn composer_supports_multiline_cursor_and_editing_contract() {
        let mut app = PreviewApp::preview();
        assert!(app
            .handle_event(Event::Paste("alpha beta".to_owned()))
            .handled());
        for _ in 0..4 {
            assert!(app
                .handle_event(Event::Key(
                    KeyEvent::new(KeyCode::Left, KeyModifiers::NONE,)
                ))
                .handled());
        }
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('w'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert_eq!(app.state.composer.text(), "beta");
        assert_eq!(app.state.composer.cursor_byte(), 0);

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('j'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert!(app
            .handle_event(Event::Paste("second".to_owned()))
            .handled());
        assert_eq!(app.state.composer.text(), "\nsecondbeta");
        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Home, KeyModifiers::NONE,)
            ))
            .handled());
        assert_eq!(app.state.composer.cursor_byte(), 1);
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert_eq!(app.state.composer.text(), "\nsecondbeta");
    }

    #[test]
    fn ctrl_c_clears_the_entire_composer_input() {
        let mut app = PreviewApp::preview();
        assert!(app
            .handle_event(Event::Paste("line one\nline two with more".to_owned()))
            .handled());
        assert!(!app.state.composer.text().is_empty());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert!(app.state.composer.text().is_empty());
        assert_eq!(app.state.composer.cursor_byte(), 0);
        assert!(!app.state.composer.autocomplete_open);
        assert!(!app.state.composer.file_search_open);
    }

    #[test]
    fn full_screen_composer_preserves_the_draft_and_restores_the_exact_buffer() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        assert!(app
            .handle_event(Event::Paste(
                "A long prompt\nwith implementation detail\nand validation notes.".to_owned(),
            ))
            .handled());
        let cursor = app.state.composer.cursor_byte();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let before = terminal.backend().buffer().clone();

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('e'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        terminal.draw(|frame| app.render(frame)).expect("render");
        let editor = app
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
            })
            .expect("full-screen composer");
        assert!(app.state.composer.fullscreen);
        assert!(editor.height > 10);

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE,)))
            .handled());
        terminal.draw(|frame| app.render(frame)).expect("render");
        assert!(!app.state.composer.fullscreen);
        assert_eq!(app.state.composer.cursor_byte(), cursor);
        assert_eq!(terminal.backend().buffer(), &before);
    }

    #[test]
    fn home_animation_skip_preserves_the_triggering_key() {
        let mut app = PreviewApp::preview();
        app.state.appearance.motion.preference = MotionPreference::Full;
        app.state.appearance.motion.set_active_regions(1);

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('x'),
                KeyModifiers::NONE,
            )))
            .handled());

        assert_eq!(app.state.composer.text(), "x");
        // Entrance is skipped; no ambient fireflies — motion stops after settle.
        assert!(app.state.splash.settled);
        assert_eq!(app.state.appearance.motion.active_regions(), 0);
        assert!(!app.state.appearance.motion.wants_tick());
    }

    #[test]
    fn agent_activity_uses_one_shared_clock_and_idle_conversation_stops_it() {
        let mut app = PreviewApp::preview();
        app.state.capability = CapabilityProfile::from_environment(
            Some("xterm-256color"),
            Some("truecolor"),
            false,
            false,
        );
        app.state.appearance.motion.preference = MotionPreference::Full;
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("motion-session"),
        };
        app.dispatch(UiAction::AgentRunChanged(state::AgentRunState::Running));
        app.dispatch(UiAction::MotionAdvancedTo(280));
        assert!(app.state.appearance.motion.wants_tick());

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(
            rendered.contains("• working")
                || rendered.contains("working")
                || rendered.contains("…")
                || rendered.to_lowercase().contains("running"),
            "expected activity chrome, got: {rendered:?}"
        );

        app.dispatch(UiAction::AgentRunChanged(state::AgentRunState::Idle));
        assert!(!app.state.appearance.motion.wants_tick());
    }

    #[test]
    fn conversation_chrome_prioritizes_session_and_project_without_product_label() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("context-session"),
        };
        app.home = Some(HomeSnapshot {
            project: "workspace".to_owned(),
            branch: Some("feature/tui-v2".to_owned()),
            model: Some("GPT Codex".to_owned()),
            provider: "OpenAI".to_owned(),
            recent_sessions: Vec::new(),
        });
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).expect("terminal");

        terminal.draw(|frame| app.render(frame)).expect("render");

        let buffer = terminal.backend().buffer();
        let rendered = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let top_row = buffer
            .content()
            .iter()
            .take(usize::from(buffer.area.width))
            .map(|cell| cell.symbol())
            .collect::<String>();
        // Right: session title (original placement). Left is git/context chrome.
        assert!(
            top_row.contains("New conversation") && top_row.contains("workspace"),
            "expected right-side title/project chrome: {top_row:?}"
        );
        let title_at = top_row.find("New conversation").expect("title");
        let mid = top_row.len() / 2;
        assert!(
            title_at >= mid.saturating_sub(8),
            "title should sit toward the right half, got col {title_at} in {top_row:?}"
        );
        assert!(!top_row.contains("mitsuro"));
        assert!(!top_row.contains("plan"));
        // Bottom status: model · reasoning · permission only (no build mode / branch / tokens).
        assert!(
            rendered.contains("GPT Codex"),
            "status should show model: {rendered}"
        );
        assert!(
            rendered.contains("autonomous") || rendered.contains("supervised"),
            "status should show permission mode"
        );
        assert!(
            !rendered.contains("build ·"),
            "status should not lead with build/plan mode"
        );
        assert!(!rendered.contains("foundation"));
    }

    #[test]
    fn session_title_is_editable_via_click_and_enter() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("rename-me"),
        };
        app.conversation.set_title(Some("Old title".to_owned()));
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");

        // Click the right context meta region (title) to start editing.
        let meta = app
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::ContextMeta)
            })
            .expect("context meta");
        assert!(app
            .handle_event(Event::Mouse(crossterm::event::MouseEvent {
                kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: meta.x.saturating_add(meta.width.saturating_sub(4)),
                row: meta.y,
                modifiers: KeyModifiers::NONE,
            }))
            .handled());
        assert!(app.state.title_edit.active);
        assert_eq!(app.state.title_edit.buffer, "Old title");

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::NONE
            )))
            .handled());
        // Clear remaining and type a new title.
        while !app.state.title_edit.buffer.is_empty() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Backspace,
                    KeyModifiers::NONE
                )))
                .handled());
        }
        for ch in "Fresh name".chars() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(ch),
                    KeyModifiers::NONE
                )))
                .handled());
        }
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE
            )))
            .handled());
        assert!(!app.state.title_edit.active);
        assert_eq!(
            app.conversation.presentation().metadata.title.as_deref(),
            Some("Fresh name")
        );
    }

    #[test]
    fn wide_conversation_restores_goal_and_plugin_sidebar_with_a_single_toggle() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("sidebar-session"),
        };
        app.plan = Some(PlanSnapshot {
            title: "Polish the TUI".to_owned(),
            objective: "Finish the interaction and layout system.".to_owned(),
            status: "active".to_owned(),
            completed_steps: 2,
            total_steps: 4,
            current_step: Some("Refine the workspace sidebar".to_owned()),
            steps: vec![
                crate::tui_v2::services::PlanStepRow {
                    description: "Layout system".to_owned(),
                    done: true,
                    active: false,
                },
                crate::tui_v2::services::PlanStepRow {
                    description: "Refine the workspace sidebar".to_owned(),
                    done: false,
                    active: true,
                },
                crate::tui_v2::services::PlanStepRow {
                    description: "Interaction polish".to_owned(),
                    done: false,
                    active: false,
                },
            ],
        });
        app.extensions = vec![ExtensionRow {
            category: "Plugin".to_owned(),
            id: "design-tools".to_owned(),
            name: "Design tools".to_owned(),
            origin: "mitsuro".to_owned(),
            description: String::new(),
            status: "1.0.0".to_owned(),
            enabled: true,
            toggleable: true,
            skill_source: None,
        }];
        let mut terminal = Terminal::new(TestBackend::new(160, 36)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("sidebar");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(!rendered.contains("GOAL / PLAN"));
        assert!(rendered.contains("GOAL"));
        assert!(rendered.contains("PLAN"));
        assert!(rendered.contains("Finish the interaction and layout system."));
        assert!(rendered.contains("Refine the workspace sidebar"));
        // Open-circle checklist under PLAN; no criteria / next footer.
        assert!(
            rendered.contains("○") || rendered.contains("●") || rendered.contains("o "),
            "plan dock should use circle markers for steps"
        );
        assert!(!rendered.contains("Done when"));
        assert!(!rendered.contains("No step in progress"));
        // Title-less purple dock: plan content, plugin well empty-state (no border titles).
        assert!(
            rendered.contains("No plugin loaded"),
            "plugin well should render under the plan band"
        );
        let layout = app.last_layout.as_ref().expect("wide layout");
        let transcript = layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::Transcript)
            .expect("transcript");
        let inspector = layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::Inspector)
            .expect("inspector");
        let plan_dock = layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::PlanDock)
            .expect("plan dock");
        let plugin_dock = layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::PluginDock)
            .expect("plugin dock");
        assert!(plan_dock.bottom() <= plugin_dock.y);
        assert_eq!(plan_dock.x, inspector.x);
        assert_eq!(plugin_dock.x, inspector.x);
        let composer = layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerField)
            .expect("composer");
        assert!(transcript.right() < inspector.x);
        // Dock open: left gutter only; dock channel owns stream→panel separation.
        let primary = layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::Primary)
            .expect("primary");
        assert_eq!(
            transcript.width,
            primary
                .width
                .saturating_sub(crate::tui_v2::layout::responsive::TRANSCRIPT_SIDE_GUTTER)
        );
        assert_eq!(
            transcript.x,
            crate::tui_v2::layout::responsive::TRANSCRIPT_SIDE_GUTTER
        );
        assert_eq!(transcript.right(), primary.right());
        // Scrollbar sits centered in the primary→inspector channel.
        if let Some(sb) =
            layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::TranscriptScrollbar)
        {
            let left_pad = sb.x.saturating_sub(primary.right());
            let right_pad = inspector.x.saturating_sub(sb.right());
            assert_eq!(
                left_pad, right_pad,
                "scrollbar not centered in dock channel"
            );
        }
        // Composer shares the panel's outer right edge (full route width).
        assert_eq!(composer.x, 0);
        assert_eq!(composer.width, 160);
        assert_eq!(composer.right(), inspector.right());

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('t'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        terminal
            .draw(|frame| app.render(frame))
            .expect("sidebar hidden");
        assert!(app.last_layout.as_ref().is_some_and(|layout| {
            layout
                .region(crate::tui_v2::layout::snapshot::LayoutRegionId::Inspector)
                .is_none()
        }));
    }

    #[test]
    fn session_sidebar_omits_goal_nag_and_opens_subagent_inspector_on_click() {
        use mitsuro_core::agent::{
            ChildAgentSnapshot, ChildAgentStatus, SpawnAgentMode, SpawnAgentModel,
        };
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("parent-1"),
        };
        app.home = Some(HomeSnapshot {
            project: "Mitsuro".to_owned(),
            branch: Some("rework".to_owned()),
            model: Some("gpt-6.2-sol".to_owned()),
            provider: "OpenAI".to_owned(),
            recent_sessions: Vec::new(),
        });
        app.handle_child_progress(ChildAgentSnapshot {
            child_session_id: "child-abc".to_owned(),
            parent_session_id: Some("parent-1".to_owned()),
            title: "Audit auth store".to_owned(),
            task: "Audit auth store and session tokens".to_owned(),
            mode: SpawnAgentMode::Read,
            model: SpawnAgentModel::Fast,
            background: true,
            worktree: false,
            status: ChildAgentStatus::Running,
            current_tool: Some("grep session_id".to_owned()),
            tool_calls: 3,
            tokens_used: 1800,
            started_at_ms: 1000,
            finished_at_ms: None,
            stop_reason: None,
            summary: None,
            recent_activity: vec!["▸ grep session_id".to_owned()],
        });

        let mut terminal = Terminal::new(TestBackend::new(160, 36)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("SESSION"));
        assert!(rendered.contains("SUBAGENTS"));
        assert!(rendered.contains("Audit auth store"));
        assert!(!rendered.contains("No active goal"));
        assert!(!rendered.contains("/plan to start"));

        // Click on the subagent row inside the top session dock.
        let plan_dock = app
            .last_layout
            .as_ref()
            .and_then(|l| l.region(crate::tui_v2::layout::snapshot::LayoutRegionId::PlanDock))
            .expect("session dock");
        let clicked_y = (plan_dock.y + 1..plan_dock.bottom().saturating_sub(1))
            .find(|&y| app.hit_test_session_dock_subagent(y).as_deref() == Some("child-abc"))
            .expect("should hit clickable subagent row");
        app.handle_mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: plan_dock.x + 3,
            row: clicked_y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(
            app.state.overlay.as_ref().map(|o| &o.kind),
            Some(OverlayKind::SubagentInspector { child_session_id }) if child_session_id == "child-abc"
        ));
    }

    #[test]
    fn background_agent_completion_never_renders_as_user_bubble() {
        let mut app = PreviewApp::preview();
        app.conversation
            .push_user_prompt("u1", "Build it".to_owned(), Vec::new(), false);
        app.conversation.apply_event(LoopEvent::SteeringInjected {
            pending_id: Some("child-wake-c1".to_owned()),
            message: "[BACKGROUND AGENT COMPLETE]\nchild_session_id: c1\nmode: write\nmodel: inherit\nstatus: completed (completed)\ntool_calls: 4\ntokens_used: 900\n\nResult:\nImplemented server.py cleanly.\n\nSynthesize these findings into your ongoing work without repeating work already completed by the child.".to_owned(),
        });
        let display = ConversationDisplayList::build(
            app.conversation.presentation(),
            &app.state.artifacts,
            30,
        );
        let user_count = display
            .parts
            .iter()
            .filter(|part| {
                matches!(
                    part.kind,
                    crate::tui_v2::presentation::transcript::DisplayPartKind::User { .. }
                )
            })
            .count();
        assert_eq!(user_count, 1, "child wake must not create a user bubble");
        assert!(display.parts.iter().any(|part| {
            matches!(
                part.kind,
                crate::tui_v2::presentation::transcript::DisplayPartKind::Notice { .. }
            ) && part.measurement_text.contains("Agent completed")
        }));
    }

    #[test]
    fn composer_exposes_compact_controls_without_claiming_typed_tab() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.controls = ControlSnapshot {
            reasoning: Some("reasoning high".to_owned()),
            fast_available: true,
            fast_enabled: true,
            permission: "supervised".to_owned(),
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(
            rendered.contains("reasoning")
                || rendered.contains("supervised")
                || rendered.contains("fast")
                || rendered.contains("autonomous"),
            "expected compact controls, got: {rendered:?}"
        );

        app.state.composer.buffer.clear();
        app.state.composer.insert("draft");
        assert!(!app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE,)))
            .handled());
        assert_eq!(app.state.composer.text(), "draft");
    }

    #[test]
    fn extensions_center_exposes_state_and_keeps_toggle_failures_local() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.extensions = vec![
            ExtensionRow {
                category: "Skill".to_owned(),
                id: "release-check".to_owned(),
                name: "release-check".to_owned(),
                origin: "mitsuro".to_owned(),
                description: "Verify release steps".to_owned(),
                status: "disabled".to_owned(),
                enabled: false,
                toggleable: true,
                skill_source: Some(mitsuro_core::skills::SkillSource::Global),
            },
            ExtensionRow {
                category: "MCP".to_owned(),
                id: "filesystem".to_owned(),
                name: "filesystem".to_owned(),
                origin: "mcp".to_owned(),
                description: String::new(),
                status: "connected".to_owned(),
                enabled: true,
                toggleable: false,
                skill_source: None,
            },
        ];
        app.dispatch(UiAction::Invoke(ActionId::OpenExtensions));

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Skill · release-check"));
        assert!(rendered.contains("MCP · filesystem"));
        assert!(rendered.contains("Enter toggle"));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(
            app.state.picker.error.as_deref(),
            Some("Runtime services are unavailable.")
        );
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::ExtensionsCenter)
        ));

        // Typing filters installed extensions live; Tab switches Installed -> Roots -> Registry.
        for ch in "release".chars() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(ch),
                    KeyModifiers::NONE,
                )))
                .handled());
        }
        assert_eq!(app.state.picker.query, "release");
        assert_eq!(app.picker_item_count(&OverlayKind::ExtensionsCenter), 1);

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)))
            .handled());
        assert_eq!(app.state.picker.extensions_tab, state::ExtensionsTab::Roots);

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)))
            .handled());
        assert_eq!(
            app.state.picker.extensions_tab,
            state::ExtensionsTab::Registry
        );
    }

    #[test]
    fn dock_command_opens_snake_focuses_plugin_dock_and_esc_returns_to_composer() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.plugin_dock.set_focused(false);
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("dock-test"),
        };

        app.submit_composer("/dock snake".to_owned());
        assert_eq!(
            app.plugin_dock.active_id(),
            Some(crate::tui_v2::plugin_dock::RETRO_SNAKE_PLUGIN_ID)
        );
        assert!(matches!(app.state.focus, FocusTarget::PluginDock));
        assert!(app.state.dock.plugin_focused);

        // Directional key goes to the plugin dock, not the composer.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('w'),
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(
            app.state.composer.text().is_empty(),
            "game controls must not leak into composer"
        );

        // Esc cleanly unfocuses the plugin dock and returns to composer.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .handled());
        assert!(matches!(app.state.focus, FocusTarget::Composer));
        assert!(!app.state.dock.plugin_focused);
        assert!(!app.plugin_dock.wants_tick());
    }

    #[test]
    fn clicking_plugin_dock_launcher_and_header_controls_manages_plugins_and_focus() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("dock-click-test"),
        };
        app.state.sidebar_visible = true;

        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 44))
            .expect("test terminal");
        terminal
            .draw(|frame| app.render(frame))
            .expect("initial dock render");

        let dock_rect = app
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::PluginDock)
            })
            .expect("plugin dock region");

        // Launcher shows "No plugin loaded" at inner.y (dock_rect.y + 1),
        // row 0 (Game Boy Color) at dock_rect.y + 2, row 1 (Retro Snake) at dock_rect.y + 3.
        // Click row 1 directly to launch Retro Snake with a single mouse click!
        let redraw = app.handle_event(Event::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: dock_rect.x + 4,
            row: dock_rect.y + 3,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(redraw.handled());
        assert!(matches!(app.state.focus, FocusTarget::PluginDock));
        assert_eq!(
            app.plugin_dock.active_id(),
            Some(crate::tui_v2::plugin_dock::RETRO_SNAKE_PLUGIN_ID)
        );
        assert_eq!(app.plugin_dock.tick_interval_ms(), Some(50));

        // Re-render to populate header button hitboxes (focusing expands the dock height),
        // then click the `×` pill at the right edge of the active dock's header row.
        terminal
            .draw(|frame| app.render(frame))
            .expect("render active plugin header");
        let active_dock_rect = app
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::PluginDock)
            })
            .expect("active plugin dock region");
        let header_row = active_dock_rect.y + 1;
        let close_col = active_dock_rect.x + active_dock_rect.width.saturating_sub(2);
        let redraw = app.handle_event(Event::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: close_col,
            row: header_row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(redraw.handled());
        assert!(app.plugin_dock.active_id().is_none());
        assert!(matches!(app.state.focus, FocusTarget::Composer));
        assert!(!app.state.dock.plugin_focused);
        assert_eq!(app.plugin_dock.tick_interval_ms(), None);
    }

    #[test]
    fn transcript_cache_reuses_display_and_measurements_across_composer_keystrokes() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("cache-test"),
        };
        app.conversation.push_user_prompt(
            "u-1",
            "Check caching across composer typing.".to_owned(),
            Vec::new(),
            false,
        );
        app.conversation.apply_event(LoopEvent::TextDelta {
            delta: "Cached response line.".to_owned(),
        });

        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 36))
            .expect("test terminal");
        terminal
            .draw(|frame| app.render(frame))
            .expect("first draw");
        let first_ptr = app
            .transcript_cache
            .as_ref()
            .expect("cache populated")
            .measured
            .as_ptr();

        // Typing into the composer must hit the transcript cache without rebuilding Vec<MeasuredPart>.
        app.handle_event(Event::Key(KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
        )));
        terminal
            .draw(|frame| app.render(frame))
            .expect("second draw");
        let second_ptr = app
            .transcript_cache
            .as_ref()
            .expect("cache still populated")
            .measured
            .as_ptr();
        assert_eq!(
            first_ptr, second_ptr,
            "composer keystrokes must reuse cached transcript display & measurements"
        );

        // New stream delta bumps projection version and refreshes the cache.
        app.conversation.apply_event(LoopEvent::TextDelta {
            delta: " More streamed text.".to_owned(),
        });
        terminal
            .draw(|frame| app.render(frame))
            .expect("third draw");
        assert!(app
            .transcript_cache
            .as_ref()
            .expect("cache refreshed")
            .display
            .parts
            .iter()
            .any(|p| p.measurement_text.contains("More streamed text.")));
    }

    #[test]
    fn slash_commands_dispatch_locally_and_clear_starts_a_fresh_draft() {
        let mut app = PreviewApp::preview();

        app.submit_composer("/model".to_owned());
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::ModelPicker)
        ));
        assert!(app.conversation.presentation().turns.is_empty());

        if let Some(overlay_id) = app.state.overlay.as_ref().map(|overlay| overlay.id) {
            app.dispatch(UiAction::OverlayClosed(overlay_id));
        }
        // /home, /new, and /clear are the same product action.
        for command in ["/home", "/new", "/clear"] {
            app.submit_composer("Keep this first conversation.".to_owned());
            assert_eq!(
                app.conversation.presentation().turns.len(),
                1,
                "seed turn before {command}"
            );
            app.submit_composer(command.to_owned());
            assert!(
                matches!(app.state.route, AppRoute::Home),
                "{command} should route Home"
            );
            assert!(
                app.conversation.presentation().turns.is_empty(),
                "{command} should clear the draft"
            );
            assert_eq!(
                app.conversation.presentation().metadata.session_id,
                "new-conversation"
            );
        }
    }

    #[test]
    fn slash_autocomplete_is_compact_layout_owned_and_completes_without_submitting() {
        let mut app = PreviewApp::preview();
        app.state.capability = CapabilityProfile {
            glyph_mode: crate::tui_v2::model::capability::GlyphMode::Ascii,
            color_depth: crate::tui_v2::model::capability::ColorDepth::Monochrome,
        };
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('/'),
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app.state.composer.autocomplete_open);

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal
            .draw(|frame| app.render(frame))
            .expect("autocomplete");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        // Titleless popup chrome: list + footer hints, no "Commands" title band.
        assert!(rendered.contains("/home"));
        assert!(
            rendered.contains("/home")
                || rendered.contains("complete")
                || rendered.contains("Tab")
                || rendered.contains("enter"),
            "expected slash popup chrome, got: {rendered:?}"
        );
        assert!(rendered.is_ascii());
        assert!(app.last_layout.as_ref().is_some_and(|layout| layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerAutocomplete)
            .is_some()));

        for _ in 1..crate::tui_v2::input::slash::DEFINITIONS.len() {
            assert!(app
                .handle_event(Event::Key(
                    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
                ))
                .handled());
        }
        let mut compact = Terminal::new(TestBackend::new(50, 16)).expect("compact terminal");
        compact
            .draw(|frame| app.render(frame))
            .expect("scrolled command catalog");
        let scrolled = compact
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        // Selection follows keyboard into the last entry; window scrolls.
        assert!(scrolled.contains("/permissions"));
        assert_eq!(
            app.state.composer.autocomplete_selected,
            crate::tui_v2::input::slash::DEFINITIONS.len() - 1
        );

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE,)))
            .handled());
        terminal
            .draw(|frame| app.render(frame))
            .expect("closed autocomplete");
        let closed =
            crate::tui_v2::test_support::BufferSnapshot::capture(terminal.backend().buffer(), None);
        // Semantic close contract: catalog gone and layout drops the popup region.
        assert!(!closed.text().contains("/permissions"));
        assert!(!closed.text().contains("complete"));
        assert!(app.last_layout.as_ref().is_some_and(|layout| layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerAutocomplete)
            .is_none()));
        assert!(closed.text().contains('/'));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('/'),
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app.state.composer.autocomplete_open);

        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE,)))
            .handled());
        assert_eq!(app.state.composer.text(), "/load");
        assert!(!app.state.composer.autocomplete_open);
        assert!(app.conversation.presentation().turns.is_empty());

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::SessionPicker)
        ));
    }

    #[test]
    fn slash_command_enter_executes_immediately_and_hotkeys_handle_ctrl_comma_and_super() {
        let mut app = PreviewApp::preview();
        for ch in "/cmd".chars() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(ch),
                    KeyModifiers::NONE,
                )))
                .handled());
        }
        assert!(app.state.composer.autocomplete_open);
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::Help)
        ));
        assert!(app.state.composer.text().is_empty());

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .handled());
        assert!(app.state.overlay.is_none());

        for ch in "/connections".chars() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(ch),
                    KeyModifiers::NONE,
                )))
                .handled());
        }
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::Connections)
        ));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .handled());
        assert!(app.state.overlay.is_none());

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char(','),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::Connections)
        ));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('k'),
                KeyModifiers::SUPER,
            )))
            .handled());
        assert!(matches!(
            app.state.overlay.as_ref().map(|overlay| &overlay.kind),
            Some(OverlayKind::CommandPalette)
        ));

        // Unmapped Super chord must not leak literal characters into the composer.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .handled());
        assert!(!app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('z'),
                KeyModifiers::SUPER,
            )))
            .handled());
        assert!(app.state.composer.text().is_empty());
    }

    #[test]
    fn project_tree_search_is_compact_ascii_safe_and_artifact_clean() {
        let mut app = PreviewApp::preview();
        app.state.capability = CapabilityProfile {
            glyph_mode: crate::tui_v2::model::capability::GlyphMode::Ascii,
            color_depth: crate::tui_v2::model::capability::ColorDepth::Monochrome,
        };
        app.project_entries = vec![ProjectEntry::new(
            "src".to_owned(),
            crate::tui_v2::services::ProjectEntryKind::Directory,
        )];
        app.project_entries
            .extend(["src/main.rs", "src/model.rs"].into_iter().map(|path| {
                ProjectEntry::new(
                    path.to_owned(),
                    crate::tui_v2::services::ProjectEntryKind::File,
                )
            }));
        assert!(app
            .handle_event(Event::Paste("Review @".to_owned()))
            .handled());
        assert!(app.state.composer.file_search_open);
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.composer.text(), "Review @src/");
        assert!(app.state.composer.file_search_open);

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal
            .draw(|frame| app.render(frame))
            .expect("file search");
        let open =
            crate::tui_v2::test_support::BufferSnapshot::capture(terminal.backend().buffer(), None);
        // Titleless popup chrome — list + footer, no "Project N/M" title.
        open.assert_contains("src/main.rs");
        open.assert_contains("src/model.rs");
        assert!(
            open.text().contains("Enter") || open.text().contains("complete"),
            "expected footer hints, got {}",
            open.text()
        );
        assert!(open.text().is_ascii());
        assert!(app.last_layout.as_ref().is_some_and(|layout| layout
            .region(crate::tui_v2::layout::snapshot::LayoutRegionId::ComposerAutocomplete)
            .is_some()));

        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE,)))
            .handled());
        assert_eq!(app.state.composer.text(), "Review [src/model.rs] ");
        assert!(!app.state.composer.file_search_open);
        assert!(app.conversation.presentation().turns.is_empty());

        terminal
            .draw(|frame| app.render(frame))
            .expect("closed file search");
        let closed =
            crate::tui_v2::test_support::BufferSnapshot::capture(terminal.backend().buffer(), None);
        assert!(closed.text().contains("[src/model.rs]"));
        assert!(!closed.text().contains("Enter open") && !closed.text().contains("scroll wheel"));
        let mut reference = PreviewApp::preview();
        reference.state.capability = app.state.capability;
        reference.state.composer.buffer.clear();
        reference.state.composer.insert(app.state.composer.text());
        reference
            .state
            .composer
            .set_cursor_byte(app.state.composer.cursor_byte());
        let mut reference_terminal =
            Terminal::new(TestBackend::new(80, 24)).expect("reference terminal");
        reference_terminal
            .draw(|frame| reference.render(frame))
            .expect("reference frame");
        let expected = crate::tui_v2::test_support::BufferSnapshot::capture(
            reference_terminal.backend().buffer(),
            None,
        );
        assert_eq!(closed, expected, "file search left stale cells or styles");
    }

    #[test]
    fn init_command_uses_agent_runtime_but_keeps_a_compact_user_prompt() {
        let mut app = PreviewApp::preview();
        app.submit_composer("/init crates/mitsuro-cli".to_owned());

        let user = app.conversation.presentation().turns[0]
            .user
            .as_ref()
            .expect("user prompt");
        assert_eq!(user.text, "/init");
        assert!(matches!(app.state.route, AppRoute::Conversation { .. }));
    }

    #[test]
    fn setup_navigation_is_typed_and_credentials_are_never_rendered() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Setup;
        app.setup = Some(setup_fixture());

        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert_eq!(app.state.setup.provider_index, 1);
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.setup.step, SetupStep::AuthMethod);
        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.setup.step, SetupStep::Credential);

        let secret = "sk-test-secret-that-must-not-render";
        assert!(app.handle_event(Event::Paste(secret.to_owned())).handled());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered =
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .fold(String::new(), |mut text, cell| {
                    text.push_str(cell.symbol());
                    text
                });

        assert!(!rendered.contains(secret));
        assert!(rendered.contains("••••"));
        assert_eq!(app.state.composer.text(), secret);
    }

    #[test]
    fn connected_setup_provider_advances_directly_to_its_model_catalog() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Setup;
        app.setup = Some(setup_fixture());

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.setup.step, SetupStep::Model);
        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert_eq!(app.state.setup.model_index, 1);
    }

    #[test]
    fn setup_renders_every_provider_advertised_auth_method() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Setup;
        app.setup = Some(setup_fixture());
        app.state.setup.provider_index = 1;
        app.state.setup.step = SetupStep::AuthMethod;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");

        terminal.draw(|frame| app.render(frame)).expect("render");

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("OAuth (Browser)"));
        assert!(rendered.contains("API Key"));
        assert!(rendered.contains("Choose how to authenticate"));
        assert!(
            !rendered.contains("selected model"),
            "selected model line is chrome-noise on Connections/setup"
        );
        assert!(
            !rendered.contains("connect mitsuro"),
            "overlay title already names the surface"
        );
    }

    #[test]
    fn every_setup_step_renders_cleanly_in_unicode_and_ascii_modes() {
        for glyph_mode in [
            crate::tui_v2::model::capability::GlyphMode::Unicode,
            crate::tui_v2::model::capability::GlyphMode::Ascii,
        ] {
            for step in [
                SetupStep::Provider,
                SetupStep::AuthMethod,
                SetupStep::Credential,
                SetupStep::OAuthWaiting,
                SetupStep::OAuthPasteCode,
                SetupStep::CatalogLoading,
                SetupStep::Model,
            ] {
                let mut app = PreviewApp::preview();
                app.state.capability = CapabilityProfile {
                    glyph_mode,
                    color_depth: if glyph_mode == crate::tui_v2::model::capability::GlyphMode::Ascii
                    {
                        crate::tui_v2::model::capability::ColorDepth::Monochrome
                    } else {
                        crate::tui_v2::model::capability::ColorDepth::TrueColor
                    },
                };
                app.state.route = AppRoute::Setup;
                app.state.setup.step = step;
                app.state.setup.oauth_message = Some("Waiting securely…".to_owned());
                app.state.setup.device_code = Some("ABCD-EFGH".to_owned());
                app.state.setup.oauth_url = Some("https://example.test/auth".to_owned());
                if matches!(step, SetupStep::Credential | SetupStep::OAuthPasteCode) {
                    app.state.composer.buffer.clear();
                    app.state.composer.insert("never-render-this-secret");
                }
                app.setup = Some(setup_fixture());
                let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
                terminal.draw(|frame| app.render(frame)).expect("setup");
                let rendered = terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                assert!(!rendered.contains("never-render-this-secret"));
                if glyph_mode == crate::tui_v2::model::capability::GlyphMode::Ascii {
                    assert!(
                        rendered.is_ascii(),
                        "{step:?} leaked a Unicode UI glyph in ASCII mode: {rendered}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn oauth_device_code_update_enters_a_stable_waiting_state() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Setup;
        app.setup = Some(setup_fixture());
        app.state.setup.step = SetupStep::OAuthWaiting;

        app.handle_oauth_update(crate::tui_support::utils::OAuthStatusUpdate {
            provider: ProviderId::OpenAI,
            success: true,
            message: "Enter the code in your browser".to_owned(),
            device_code: Some(crate::tui_support::utils::DeviceCodeInfo {
                user_code: "ABCD-EFGH".to_owned(),
                verification_uri: "https://example.test/device".to_owned(),
            }),
            token: None,
        })
        .await;

        assert_eq!(app.state.setup.step, SetupStep::OAuthWaiting);
        assert_eq!(app.state.setup.device_code.as_deref(), Some("ABCD-EFGH"));
        assert_eq!(
            app.state.setup.oauth_url.as_deref(),
            Some("https://example.test/device")
        );
        assert!(app.state.setup.error.is_none());
    }

    #[test]
    fn setup_credential_accepts_shifted_chars_cursor_keys_and_local_edit_disconnect() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Home;
        let mut fixture = setup_fixture();
        fixture.providers.push(SetupProvider {
            id: ProviderId::Exo,
            label: "Exo".to_owned(),
            connected: true,
            auth_methods: ProviderId::Exo.auth_methods(),
            models: (0..12)
                .map(|idx| SetupModel {
                    key: ModelKey::new(ProviderId::Exo, format!("qwen-{idx}"), ApiFormat::OpenAI),
                    label: format!("Qwen {idx}"),
                })
                .collect(),
        });
        app.setup = Some(fixture);
        app.dispatch(UiAction::Invoke(ActionId::OpenConnections));

        // Navigate to Exo (index 2) and press 'e' to edit local endpoint directly.
        app.state.setup.provider_index = 2;
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('e'),
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.setup.step, SetupStep::Credential);
        assert_eq!(app.state.composer.text(), "http://127.0.0.1:52415");

        // Ctrl+U clears, then Shift+':' and uppercase letters type cleanly.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )))
            .handled());
        assert_eq!(app.state.composer.text(), "");
        for (ch, mods) in [
            ('h', KeyModifiers::NONE),
            ('t', KeyModifiers::NONE),
            ('t', KeyModifiers::NONE),
            ('p', KeyModifiers::NONE),
            (':', KeyModifiers::SHIFT),
            ('/', KeyModifiers::NONE),
            ('/', KeyModifiers::NONE),
            ('A', KeyModifiers::SHIFT),
        ] {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(KeyCode::Char(ch), mods)))
                .handled());
        }
        assert_eq!(app.state.composer.text(), "http://A");

        // Esc from single-method local provider returns directly to Provider list.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .handled());
        assert_eq!(app.state.setup.step, SetupStep::Provider);

        // Model list supports > 8 models without truncating navigation.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE
            )))
            .handled());
        assert_eq!(app.state.setup.step, SetupStep::Model);
        for _ in 0..10 {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)))
                .handled());
        }
        assert_eq!(app.state.setup.model_index, 10);

        // Esc back to Provider and press 'd' to disconnect local provider cleanly.
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('d'),
                KeyModifiers::NONE,
            )))
            .handled());
        let exo = &app.setup.as_ref().unwrap().providers[2];
        assert!(!exo.connected);
        assert!(exo.models.is_empty());
    }

    #[test]
    fn picker_accepts_shifted_search_chars_and_clamps_wheel_scroll() {
        let mut app = PreviewApp::preview();
        app.setup = Some(setup_fixture());
        app.dispatch(UiAction::Invoke(ActionId::OpenModelPicker));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('G'),
                KeyModifiers::SHIFT,
            )))
            .handled());
        assert_eq!(app.state.picker.query, "G");

        for _ in 0..10 {
            app.scroll_overlay_picker(ScrollDirection::Forward);
        }
        assert_eq!(app.state.picker.selected, 1);
    }

    #[test]
    fn session_picker_filters_canonical_rows_and_escape_restores_composer() {
        let mut app = PreviewApp::preview();
        app.sessions = vec![
            RecentSession {
                session_id: "one".to_owned(),
                title: "Setup polish".to_owned(),
                model: Some("GPT Alpha".to_owned()),
            },
            RecentSession {
                session_id: "two".to_owned(),
                title: "Artifact cleanup".to_owned(),
                model: Some("Claude Beta".to_owned()),
            },
        ];
        app.dispatch(UiAction::Invoke(ActionId::OpenSessionPicker));
        assert!(app.picker_overlay_active());
        assert_eq!(
            app.state.overlay.as_ref().map(|overlay| overlay.phase),
            Some(crate::tui_v2::model::overlay::OverlayPhase::Ready)
        );

        for character in "claude".chars() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(character),
                    KeyModifiers::NONE,
                )))
                .handled());
        }
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Artifact cleanup"));
        assert!(!rendered.contains("Setup polish"));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE,)))
            .handled());
        assert!(app.state.overlay.is_none());
        assert!(app.state.focus.is_composer());
    }

    #[test]
    fn opening_session_restores_the_exact_pending_question_dock() {
        let recovery = SessionRecoveryState::new_with_pending_interactions(
            RecoveryStatus::AwaitingInput,
            Some(LoopStopReason::AwaitingInput),
            None,
            PartialAssistantState::default(),
            vec![PendingInteractionSnapshot::ask_user_from_call(
                "ask-recovered",
                &json!({
                    "questions": [{
                        "header": "Scope",
                        "question": "Which scope should continue?",
                        "options": [{"label": "Focused"}, {"label": "Complete"}],
                        "multiSelect": false
                    }]
                }),
            )],
            RecoveryDecision::NonResumable {
                reason: RecoveryNonResumableReason::AwaitingHumanInput,
            },
        );
        let mut app = PreviewApp::preview();

        app.apply_loaded_session(LoadedSession {
            session_id: "recovered-session".to_owned(),
            title: "Recovered work".to_owned(),
            messages: Vec::new(),
            recovery: Some(recovery),
            token_count: Some(12_000),
        });
        assert_eq!(
            app.conversation
                .presentation()
                .metadata
                .usage
                .as_ref()
                .map(|usage| usage.total_tokens),
            Some(12_000)
        );

        assert_eq!(
            app.state.route,
            AppRoute::Conversation {
                session_id: SessionId::from_canonical("recovered-session")
            }
        );
        assert!(matches!(
            app.state.focus,
            crate::tui_v2::model::focus::FocusTarget::DecisionDock
        ));
        assert!(matches!(
            app.conversation
                .presentation()
                .pending_interactions
                .first(),
            Some(PendingInteraction::Questions(questions))
                if questions.tool_call_id == "ask-recovered"
                    && questions.questions[0].options[1].label == "Complete"
        ));
    }

    #[test]
    fn command_palette_runs_the_registered_model_picker_action() {
        let mut app = PreviewApp::preview();
        app.setup = Some(setup_fixture());
        app.dispatch(UiAction::Invoke(ActionId::OpenCommandPalette));
        for character in "choose model".chars() {
            assert!(app
                .handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(character),
                    KeyModifiers::NONE,
                )))
                .handled());
        }
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app
            .state
            .overlay
            .as_ref()
            .is_some_and(|overlay| matches!(overlay.kind, OverlayKind::ModelPicker)));

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("GPT Alpha"));
        assert!(!rendered.contains("Claude Alpha"));
    }

    #[test]
    fn appearance_picker_applies_theme_and_motion_without_a_component_timer() {
        let mut app = PreviewApp::preview();
        app.dispatch(UiAction::Invoke(ActionId::OpenThemeAppearance));
        app.state.picker.selected = 1;
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(
            app.state.appearance.theme,
            crate::tui_v2::presentation::theme::ThemeKind::MitsuroLight
        );

        app.state.picker.selected = crate::tui_v2::components::service_inspector::THEMES.len() + 1;
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(
            app.state.appearance.motion.preference,
            MotionPreference::Reduced
        );
        assert!(!app.state.appearance.motion.wants_tick());
    }

    #[test]
    fn agent_markdown_is_quietly_styled_without_exposing_fence_artifacts() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Show the shape.".to_owned(), Vec::new(), false);
        app.handle_loop_event(LoopEvent::TextDelta {
            delta: "# Result\n- compact\n```rust\nlet polished = true;\n```\nUse `cargo test`."
                .to_owned(),
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Result"));
        assert!(rendered.contains("compact"));
        assert!(rendered.contains("let polished = true;"));
        assert!(rendered.contains("cargo test"));
        assert!(!rendered.contains("```"));
    }

    #[test]
    fn agent_markdown_links_share_osc8_and_mouse_geometry() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Show the guide.".to_owned(), Vec::new(), false);
        app.handle_loop_event(LoopEvent::TextDelta {
            delta: "Read [the guide](https://example.com/guide).".to_owned(),
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("\x1b]8;;https://example.com/guide\x07"));
        assert!(app.last_layout.as_ref().is_some_and(|layout| {
            layout.interactions.iter().any(|region| {
                matches!(
                    &region.intent,
                    crate::tui_v2::layout::snapshot::InteractionIntent::OpenLink(url)
                        if url == "https://example.com/guide"
                )
            })
        }));
    }

    #[test]
    fn artifact_inspector_replaces_placeholder_and_scrolls_exact_content() {
        let (mut app, part_id) = app_with_streaming_tool();
        app.dispatch(UiAction::OverlayOpened(
            OverlayKind::FileArtifactInspector {
                part_id: part_id.clone(),
            },
        ));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let first = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(first.contains("check 0"));
        assert!(!first.contains("ready for its feature adapter"));

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::PageDown,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app
            .state
            .artifacts
            .get(&part_id)
            .is_some_and(|artifact| artifact.inner_scroll > 0));
    }

    #[test]
    fn process_inspector_renders_service_rows_and_does_not_capture_plain_input() {
        let mut app = PreviewApp::preview();
        app.state.capability = unicode_capability();
        app.processes = vec![ProcessRow {
            id: "process-1".to_owned(),
            command: "cargo test -p mitsuro".to_owned(),
            status: "running".to_owned(),
            elapsed_seconds: 7,
            active: true,
        }];
        app.dispatch(UiAction::Invoke(ActionId::OpenProcesses));
        assert!(!app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('x'),
                KeyModifiers::NONE,
            )))
            .handled());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("cargo test -p mitsuro"));
        assert!(rendered.contains("running · 7s"));
    }

    #[test]
    fn agent_questions_render_options_and_submit_all_answers_to_the_exact_tool() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Choose the scope.".to_owned(), Vec::new(), false);
        app.handle_loop_event(LoopEvent::ToolCallComplete {
            id: "ask-42".to_owned(),
            name: "AskUserQuestion".to_owned(),
            arguments: json!({
                "questions": [
                    {
                        "header": "Scope",
                        "question": "How broad should this be?",
                        "options": [
                            {"label": "Focused", "description": "One surface"},
                            {"label": "Complete", "description": "All surfaces"}
                        ],
                        "multiSelect": false
                    },
                    {
                        "header": "Proof",
                        "question": "Which proof should run?",
                        "options": [
                            {"label": "Tests"},
                            {"label": "Clippy"}
                        ],
                        "multiSelect": true
                    }
                ]
            }),
        });
        // Finished(AwaitingInput) must not turn Question into an "approval" row.
        app.handle_loop_event(LoopEvent::Finished {
            session_id: "preview-session".to_owned(),
            stop_reason: LoopStopReason::AwaitingInput,
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let first = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(first.contains("How broad should this be?"));
        assert!(first.contains("Focused"));
        // Titleless dock: header label is not painted as a top strip.
        assert!(
            !first.contains("Scope  1/") && !first.contains("Scope 1/"),
            "header strip should be gone: {first}"
        );
        // Quiet tool row — no structured-arg dump.
        assert!(!first.contains("structured value omitted"));
        assert!(!first.contains("approval"));

        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.decision_dock.current_question, 1);
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char(' '),
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char(' '),
                KeyModifiers::NONE,
            )))
            .handled());
        assert_eq!(app.state.decision_dock.toggled_options, vec![0, 1]);
        let pending = app
            .conversation
            .presentation()
            .pending_interactions
            .first()
            .and_then(|pending| match pending {
                PendingInteraction::Questions(value) => Some(value),
                _ => None,
            })
            .expect("pending questions");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&serialize_question_answers(
                pending,
                &[
                    QuestionAnswer::Single("Complete".to_owned()),
                    QuestionAnswer::Multiple(vec!["Tests".to_owned(), "Clippy".to_owned()]),
                ],
            ))
            .expect("question response"),
            json!({
                "answers": {
                    "Scope": "Complete",
                    "Proof": ["Tests", "Clippy"]
                }
            })
        );
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());

        assert!(app
            .conversation
            .presentation()
            .pending_interactions
            .is_empty());
        assert!(app.state.focus.is_composer());
        let tool = app.conversation.presentation().turns[0]
            .parts
            .iter()
            .find_map(|part| match part {
                TimelinePart::Tool(tool) if tool.tool_call_id == "ask-42" => Some(tool),
                _ => None,
            })
            .expect("question tool");
        let output = match &tool.artifact.content {
            crate::tui_v2::model::artifact::ArtifactContent::Text(value) => value.text.clone(),
            crate::tui_v2::model::artifact::ArtifactContent::Fields(fields) => fields
                .iter()
                .map(|field| format!("{}={}", field.key, field.value))
                .collect::<Vec<_>>()
                .join("\n"),
            other => panic!("unexpected question artifact: {other:?}"),
        };
        assert!(output.contains("Complete"));
    }

    #[test]
    fn multi_select_enter_without_toggle_uses_focused_option() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Pick areas.".to_owned(), Vec::new(), false);
        app.handle_loop_event(LoopEvent::ToolCallComplete {
            id: "ask-multi".to_owned(),
            name: "AskUserQuestion".to_owned(),
            arguments: json!({
                "questions": [{
                    "header": "Focus",
                    "question": "Which areas?",
                    "options": [
                        {"label": "Gameplay"},
                        {"label": "Polish"},
                        {"label": "UX"}
                    ],
                    "multiSelect": true
                }]
            }),
        });
        // Composer focus must not strand answers (this is what looked broken).
        app.state.focus = crate::tui_v2::model::focus::FocusTarget::Composer;
        assert!(app
            .handle_event(Event::Key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE,)
            ))
            .handled());
        assert_eq!(app.state.decision_dock.selected_option, 1);
        assert!(app.state.decision_dock.toggled_options.is_empty());
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )))
            .handled());
        // Empty multi toggles + Enter must still submit (focused row) and clear pending.
        assert!(
            app.conversation
                .presentation()
                .pending_interactions
                .is_empty(),
            "Enter without Space should still answer multi-select"
        );
        assert!(app.state.focus.is_composer());
        let tool = app.conversation.presentation().turns[0]
            .parts
            .iter()
            .find_map(|part| match part {
                TimelinePart::Tool(tool) if tool.tool_call_id == "ask-multi" => Some(tool),
                _ => None,
            })
            .expect("question tool");
        assert!(
            matches!(
                tool.status,
                crate::tui_v2::model::conversation::ToolStatus::Succeeded
            ),
            "multi answer should mark tool succeeded"
        );
    }

    #[test]
    fn single_select_digit_commits_immediately() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Pick one.".to_owned(), Vec::new(), false);
        app.handle_loop_event(LoopEvent::ToolCallComplete {
            id: "ask-digit".to_owned(),
            name: "AskUserQuestion".to_owned(),
            arguments: json!({
                "questions": [{
                    "header": "Choice",
                    "question": "Which one?",
                    "options": [
                        {"label": "Alpha"},
                        {"label": "Beta"}
                    ],
                    "multiSelect": false
                }]
            }),
        });
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('2'),
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app
            .conversation
            .presentation()
            .pending_interactions
            .is_empty());
        let tool = app.conversation.presentation().turns[0]
            .parts
            .iter()
            .find_map(|part| match part {
                TimelinePart::Tool(tool) if tool.tool_call_id == "ask-digit" => Some(tool),
                _ => None,
            })
            .expect("question tool");
        let output = match &tool.artifact.content {
            crate::tui_v2::model::artifact::ArtifactContent::Text(value) => value.text.clone(),
            crate::tui_v2::model::artifact::ArtifactContent::Fields(fields) => fields
                .iter()
                .map(|field| format!("{}={}", field.key, field.value))
                .collect::<Vec<_>>()
                .join("\n"),
            other => panic!("unexpected question artifact: {other:?}"),
        };
        assert!(output.contains("Beta"), "digit should commit: {output}");
        assert!(matches!(
            tool.status,
            crate::tui_v2::model::conversation::ToolStatus::Succeeded
        ));
    }

    #[test]
    fn approval_shortcut_resolves_the_exact_pending_tool() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Write the file.".to_owned(), Vec::new(), false);
        app.conversation
            .apply_event(LoopEvent::ToolApprovalRequired {
                id: "write-42".to_owned(),
                name: "write".to_owned(),
                arguments: json!({"path": "src/main.rs"}),
            });
        app.state.focus = crate::tui_v2::model::focus::FocusTarget::DecisionDock;

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('a'),
                KeyModifiers::NONE,
            )))
            .handled());

        assert!(app
            .conversation
            .presentation()
            .pending_interactions
            .is_empty());
        assert!(app.conversation.presentation().turns[0]
            .parts
            .iter()
            .any(|part| matches!(
                part,
                TimelinePart::Tool(tool)
                    if tool.tool_call_id == "write-42"
                        && tool.status == crate::tui_v2::model::conversation::ToolStatus::Approved
            )));
        assert!(app.state.focus.is_composer());
    }

    #[test]
    fn approval_click_resolves_through_the_last_layout_snapshot() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Write the file.".to_owned(), Vec::new(), false);
        app.conversation
            .apply_event(LoopEvent::ToolApprovalRequired {
                id: "write-mouse".to_owned(),
                name: "write".to_owned(),
                arguments: json!({"path": "src/main.rs"}),
            });
        app.state.focus = crate::tui_v2::model::focus::FocusTarget::DecisionDock;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let approve = app
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::DecisionApprove)
            })
            .expect("approve region");

        assert!(app
            .handle_event(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: approve.x,
                row: approve.y,
                modifiers: KeyModifiers::NONE,
            }))
            .handled());
        assert!(app
            .conversation
            .presentation()
            .pending_interactions
            .is_empty());
    }

    #[test]
    fn artifact_expansion_preserves_the_triggering_screen_row() {
        let (mut app, part_id) = app_with_streaming_tool();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let before = visible_part_y(&app, &part_id);

        app.dispatch(UiAction::ArtifactActivated(part_id.clone()));
        terminal.draw(|frame| app.render(frame)).expect("render");

        assert_eq!(visible_part_y(&app, &part_id), before);
        assert!(app.state.artifacts[&part_id].expanded);
    }

    #[test]
    fn fullscreen_artifact_scrolls_and_escape_unwinds_it_first() {
        let (mut app, part_id) = app_with_streaming_tool();
        app.state.transcript.selected_part = Some(part_id.clone());
        app.state.focus = crate::tui_v2::model::focus::FocusTarget::Transcript {
            part_id: part_id.clone(),
        };
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::Char('f'),
                KeyModifiers::NONE,
            )))
            .handled());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        assert!(app
            .last_layout
            .as_ref()
            .and_then(|layout| layout
                .region(crate::tui_v2::layout::snapshot::LayoutRegionId::FullScreenArtifact))
            .is_some());

        assert!(app
            .handle_event(Event::Key(KeyEvent::new(
                KeyCode::PageDown,
                KeyModifiers::NONE,
            )))
            .handled());
        assert!(app.state.artifacts[&part_id].inner_scroll > 0);
        assert!(app
            .handle_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE,)))
            .handled());
        assert!(!app.state.artifacts[&part_id].fullscreen);
        assert!(matches!(
            app.state.focus,
            crate::tui_v2::model::focus::FocusTarget::Artifact { .. }
        ));
    }

    #[test]
    fn streaming_away_from_live_edge_accumulates_and_click_clears_indicator() {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Explain it.".to_owned(), Vec::new(), false);
        app.handle_loop_event(LoopEvent::TextDelta {
            delta: "First".to_owned(),
        });
        app.state.transcript.follow_live = false;
        app.handle_loop_event(LoopEvent::TextDelta {
            delta: " second".to_owned(),
        });
        assert_eq!(app.state.transcript.unseen_parts, 1);

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal.draw(|frame| app.render(frame)).expect("render");
        let indicator = app
            .last_layout
            .as_ref()
            .and_then(|layout| {
                layout.region(crate::tui_v2::layout::snapshot::LayoutRegionId::NewContentIndicator)
            })
            .expect("indicator");
        assert!(app
            .handle_event(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: indicator.x,
                row: indicator.y,
                modifiers: KeyModifiers::NONE,
            }))
            .handled());
        assert!(app.state.transcript.follow_live);
        assert_eq!(app.state.transcript.unseen_parts, 0);
    }

    fn app_with_streaming_tool() -> (PreviewApp, PartId) {
        let mut app = PreviewApp::preview();
        app.state.route = AppRoute::Conversation {
            session_id: SessionId::from_canonical("preview-session"),
        };
        app.conversation
            .push_user_prompt("u1", "Run the checks.".to_owned(), Vec::new(), false);
        app.conversation.apply_event(LoopEvent::ToolExecuting {
            id: "bash-live".to_owned(),
            name: "bash".to_owned(),
        });
        app.conversation.apply_event(LoopEvent::ToolOutputDelta {
            id: "bash-live".to_owned(),
            delta: (0..80)
                .map(|line| format!("check {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        });
        let part_id = app.conversation.presentation().turns[0]
            .parts
            .iter()
            .find_map(|part| match part {
                TimelinePart::Tool(tool) => Some(tool.id.clone()),
                _ => None,
            })
            .expect("tool part");
        (app, part_id)
    }

    fn visible_part_y(app: &PreviewApp, part_id: &PartId) -> u16 {
        app.last_layout
            .as_ref()
            .and_then(|layout| {
                layout
                    .transcript
                    .parts
                    .iter()
                    .find(|part| &part.part_id == part_id)
            })
            .map(|part| part.visible_rect.y)
            .expect("visible part")
    }

    fn setup_fixture() -> SetupSnapshot {
        SetupSnapshot {
            providers: vec![
                SetupProvider {
                    id: ProviderId::OpenAI,
                    label: "OpenAI".to_owned(),
                    connected: true,
                    auth_methods: ProviderId::OpenAI.auth_methods(),
                    models: vec![
                        SetupModel {
                            key: ModelKey::new(
                                ProviderId::OpenAI,
                                "gpt-alpha",
                                ApiFormat::OpenAIResponses,
                            ),
                            label: "GPT Alpha".to_owned(),
                        },
                        SetupModel {
                            key: ModelKey::new(
                                ProviderId::OpenAI,
                                "gpt-beta",
                                ApiFormat::OpenAIResponses,
                            ),
                            label: "GPT Beta".to_owned(),
                        },
                    ],
                },
                SetupProvider {
                    id: ProviderId::Anthropic,
                    label: "Anthropic".to_owned(),
                    connected: false,
                    auth_methods: ProviderId::Anthropic.auth_methods(),
                    models: vec![SetupModel {
                        key: ModelKey::new(
                            ProviderId::Anthropic,
                            "claude-alpha",
                            ApiFormat::Anthropic,
                        ),
                        label: "Claude Alpha".to_owned(),
                    }],
                },
            ],
            selected_model: None,
        }
    }
}
