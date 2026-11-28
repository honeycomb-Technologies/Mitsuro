//! Mitsuro Plugin Dock — bottom right sidebar runtime with clickable launcher,
//! header control pills, isolated LibRetro emulators, and zero-redundant-transmit
//! Kitty Graphics / Unicode half-block rendering.

pub mod builtin_snake;
pub mod emulator;
pub mod gamepad;
pub mod graphics;
pub mod host;
pub mod protocol;
pub mod retroarch_worker;

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use crate::tui_v2::{
    model::capability::{CapabilityProfile, GlyphMode},
    presentation::theme::SemanticTheme,
};

use self::{
    builtin_snake::RetroSnake,
    emulator::{GameBoyDockPlugin, GameBoyOutput, GAMEBOY_PLUGIN_ID},
    gamepad::{
        ConnectedGamepadInfo, ControllerLayout, GamepadButton, GamepadEvent, GamepadManager,
    },
    graphics::{render_half_block, GraphicsMode, KittyFlushAction, KittyGraphics, PluginFrame},
    host::{SubprocessFrame, SubprocessPlugin},
    protocol::{
        discover_external_plugins, DockPluginManifest, HostMessage, StyledTextLine, TextTone,
    },
};

pub const RETRO_SNAKE_PLUGIN_ID: &str = "retro-snake";

#[derive(Debug, Clone)]
pub struct DockPluginSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub badge: String,
    pub builtin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockClickOutcome {
    KeepFocus,
    ReturnToComposer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderAction {
    PrevPlugin,
    NextPlugin,
    TogglePause,
    ToggleGraphics,
    OpenMenu,
    Close,
}

#[derive(Debug, Clone, Copy)]
struct HeaderButtonHit {
    x_start: u16,
    x_end: u16,
    y: u16,
    action: HeaderAction,
}

enum ActiveDockPlugin {
    RetroSnake(RetroSnake),
    GameBoy(GameBoyDockPlugin),
    External {
        manifest: DockPluginManifest,
        host: SubprocessPlugin,
    },
}

pub struct PluginDockManager {
    external_manifests: Vec<DockPluginManifest>,
    gb_summary_cache: String,
    launcher_selected: usize,
    launcher_scroll: usize,
    launcher_first_row_y: Option<u16>,
    active_id: Option<String>,
    active: Option<ActiveDockPlugin>,
    focused: bool,
    graphics: KittyGraphics,
    pending_kitty: Option<KittyFlushAction>,
    had_kitty_image: bool,
    /// `(frame_id, fit_rect)` of the last Kitty image written to the terminal.
    /// Avoids re-compressing and re-transmitting identical frames on composer/spinner redraws.
    last_flushed_kitty: Option<(u64, Rect)>,
    last_inner_area: Option<Rect>,
    header_hits: Vec<HeaderButtonHit>,
    gb_menu_origin_y: Option<u16>,
    gb_rom_first_row: usize,
    status_override: Option<String>,
    gamepad: GamepadManager,
}

impl Default for PluginDockManager {
    fn default() -> Self {
        Self::new(None)
    }
}

impl PluginDockManager {
    pub fn new(working_dir: Option<&Path>) -> Self {
        Self {
            external_manifests: discover_external_plugins(working_dir),
            gb_summary_cache: emulator::launcher_summary(),
            launcher_selected: 0,
            launcher_scroll: 0,
            launcher_first_row_y: None,
            active_id: None,
            active: None,
            focused: false,
            graphics: KittyGraphics::detect(),
            pending_kitty: None,
            had_kitty_image: false,
            last_flushed_kitty: None,
            last_inner_area: None,
            header_hits: Vec::new(),
            gb_menu_origin_y: None,
            gb_rom_first_row: usize::MAX,
            status_override: None,
            gamepad: GamepadManager::new_lazy(),
        }
    }

    /// Lightweight constructor for startup (defers filesystem scan until dock opens or background warmup).
    pub fn lazy() -> Self {
        Self {
            external_manifests: Vec::new(),
            gb_summary_cache: "gb/gbc".to_owned(),
            launcher_selected: 0,
            launcher_scroll: 0,
            launcher_first_row_y: None,
            active_id: None,
            active: None,
            focused: false,
            graphics: KittyGraphics::detect(),
            pending_kitty: None,
            had_kitty_image: false,
            last_flushed_kitty: None,
            last_inner_area: None,
            header_hits: Vec::new(),
            gb_menu_origin_y: None,
            gb_rom_first_row: usize::MAX,
            status_override: None,
            gamepad: GamepadManager::new_lazy(),
        }
    }

    pub fn refresh_catalog(&mut self, working_dir: Option<&Path>) {
        self.external_manifests = discover_external_plugins(working_dir);
        self.gb_summary_cache = emulator::launcher_summary();
    }

    pub fn apply_discovered_catalog(
        &mut self,
        manifests: Vec<DockPluginManifest>,
        gb_summary: String,
    ) {
        self.external_manifests = manifests;
        self.gb_summary_cache = gb_summary;
    }

    pub fn list_plugins(&self) -> Vec<DockPluginSummary> {
        let mut list = vec![
            DockPluginSummary {
                id: GAMEBOY_PLUGIN_ID.to_owned(),
                name: "Game Boy Color".to_owned(),
                description: "Isolated LibRetro emulator (.gb/.gbc ROMs)".to_owned(),
                badge: self.gb_summary_cache.clone(),
                builtin: true,
            },
            DockPluginSummary {
                id: RETRO_SNAKE_PLUGIN_ID.to_owned(),
                name: "Retro Snake".to_owned(),
                description: "Built-in pixel arcade game (Kitty / half-block)".to_owned(),
                badge: "arcade".to_owned(),
                builtin: true,
            },
        ];
        for manifest in &self.external_manifests {
            list.push(DockPluginSummary {
                id: manifest.id.clone(),
                name: manifest.name.clone(),
                description: manifest.description.clone(),
                badge: "plugin".to_owned(),
                builtin: false,
            });
        }
        list
    }

    pub fn active_id(&self) -> Option<&str> {
        self.active_id.as_deref()
    }

    pub fn toggle_graphics_mode(&mut self) -> GraphicsMode {
        let mode = self.graphics.toggle_mode();
        self.last_flushed_kitty = None;
        if mode == GraphicsMode::HalfBlock && self.had_kitty_image {
            self.pending_kitty = Some(KittyFlushAction::Clear);
        }
        self.status_override = Some(format!(
            "Renderer: {}",
            match mode {
                GraphicsMode::Kitty => "Kitty GPU",
                GraphicsMode::HalfBlock => "Half-block",
            }
        ));
        mode
    }

    pub fn open(&mut self, id_or_alias: &str) -> anyhow::Result<String> {
        let query = id_or_alias.trim().to_ascii_lowercase();
        let resolved = match query.as_str() {
            "" | "gb" | "gbc" | "gameboy" | "gameboy-color" | "retroarch" | "pokemon" => {
                GAMEBOY_PLUGIN_ID.to_owned()
            }
            "snake" | "retro-snake" => RETRO_SNAKE_PLUGIN_ID.to_owned(),
            other => other.to_owned(),
        };

        self.close();
        self.status_override = None;

        if resolved == RETRO_SNAKE_PLUGIN_ID {
            let mut game = RetroSnake::new();
            game.set_focused(self.focused);
            self.active = Some(ActiveDockPlugin::RetroSnake(game));
            self.active_id = Some(RETRO_SNAKE_PLUGIN_ID.to_owned());
            return Ok("Retro Snake".to_owned());
        }

        if resolved == GAMEBOY_PLUGIN_ID {
            let mut gb = GameBoyDockPlugin::new();
            gb.set_focused(self.focused);
            self.gb_summary_cache = emulator::launcher_summary();
            self.active = Some(ActiveDockPlugin::GameBoy(gb));
            self.active_id = Some(GAMEBOY_PLUGIN_ID.to_owned());
            return Ok("Game Boy Color".to_owned());
        }

        let Some(manifest) = self
            .external_manifests
            .iter()
            .find(|m| m.id == resolved || m.name.eq_ignore_ascii_case(&resolved))
            .cloned()
        else {
            anyhow::bail!(
                "Unknown dock plugin '{id_or_alias}'. Try `/dock gameboy`, `/dock snake`, or `/dock list`."
            );
        };

        let area = self.last_inner_area.unwrap_or(Rect::new(0, 0, 40, 14));
        let (pw, ph) = self.graphics.pixels_for_cells(area.width, area.height);
        let mut host = SubprocessPlugin::spawn(
            &manifest.command,
            &manifest.args,
            Some(&manifest.root_dir),
            area.width,
            area.height,
            pw,
            ph,
        )?;
        host.send(&HostMessage::Focus {
            focused: self.focused,
        });
        let name = manifest.name.clone();
        self.active_id = Some(manifest.id.clone());
        self.active = Some(ActiveDockPlugin::External { manifest, host });
        Ok(name)
    }

    pub fn open_rom(&mut self, raw_path: &str) -> anyhow::Result<String> {
        let expanded = expand_tilde(raw_path.trim());
        self.close();
        self.status_override = None;
        let mut gb = GameBoyDockPlugin::new();
        gb.set_focused(self.focused);
        let title = gb.open_rom_path(expanded)?;
        self.active = Some(ActiveDockPlugin::GameBoy(gb));
        self.active_id = Some(GAMEBOY_PLUGIN_ID.to_owned());
        Ok(title)
    }

    pub fn close(&mut self) {
        self.active = None;
        self.active_id = None;
        self.status_override = None;
        self.last_flushed_kitty = None;
        if self.had_kitty_image {
            self.pending_kitty = Some(KittyFlushAction::Clear);
        }
    }

    pub fn cycle(&mut self, forward: bool) {
        let catalog = self.list_plugins();
        if catalog.is_empty() {
            return;
        }
        let next_idx = match self
            .active_id
            .as_deref()
            .and_then(|id| catalog.iter().position(|item| item.id == id))
        {
            Some(idx) if forward => (idx + 1) % catalog.len(),
            Some(idx) => idx.checked_sub(1).unwrap_or(catalog.len() - 1),
            None => 0,
        };
        let target = catalog[next_idx].id.clone();
        if let Err(err) = self.open(&target) {
            self.status_override = Some(err.to_string());
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        if focused {
            self.gamepad.probe_if_needed();
        } else {
            let releases = self.gamepad.release_all();
            for ev in releases {
                self.dispatch_gamepad_event(ev);
            }
        }
        match self.active.as_mut() {
            Some(ActiveDockPlugin::RetroSnake(game)) => game.set_focused(focused),
            Some(ActiveDockPlugin::GameBoy(gb)) => gb.set_focused(focused),
            Some(ActiveDockPlugin::External { host, .. }) => {
                host.send(&HostMessage::Focus { focused });
            }
            None => {}
        }
    }

    /// Adaptive tick cadence: `None` when idle/paused/unfocused (zero idle CPU),
    /// `Some(50)` for Retro Snake or menu/controller navigation, `Some(16)` (~60fps)
    /// for live Game Boy / external plugins.
    pub fn tick_interval_ms(&self) -> Option<u64> {
        if !self.focused {
            return None;
        }
        let active_ms = match self.active.as_ref() {
            Some(ActiveDockPlugin::RetroSnake(game)) => game.is_active_ticking().then_some(50),
            Some(ActiveDockPlugin::GameBoy(gb)) => gb.wants_tick().then_some(16),
            Some(ActiveDockPlugin::External { manifest, .. }) => {
                let ms = (1000 / u64::from(manifest.fps.max(1))).clamp(16, 250);
                Some(ms)
            }
            None => None,
        };
        if active_ms.is_some() {
            return active_ms;
        }
        // Keep a light 20Hz poll while focused if a controller is connected so D-pad/A/Home
        // can navigate menus, launch Pokémon, or unpause without touching the keyboard.
        self.gamepad.connected().is_some().then_some(50)
    }

    #[cfg(test)]
    pub fn wants_tick(&self) -> bool {
        self.tick_interval_ms().is_some()
    }

    pub fn tick(&mut self, dt_ms: u32) -> bool {
        let mut changed = false;
        if self.focused {
            let prev_pad = self.gamepad.connected().cloned();
            let events = self.gamepad.poll();
            if self.gamepad.connected() != prev_pad.as_ref() {
                changed = true;
            }
            for ev in events {
                if self.dispatch_gamepad_event(ev) {
                    changed = true;
                }
            }
        }
        let plugin_changed = match self.active.as_mut() {
            Some(ActiveDockPlugin::RetroSnake(game)) => game.tick(dt_ms),
            Some(ActiveDockPlugin::GameBoy(gb)) => gb.poll_and_tick(),
            Some(ActiveDockPlugin::External { host, .. }) => {
                if self.focused {
                    host.send(&HostMessage::Tick { dt_ms });
                }
                host.poll_update()
            }
            None => false,
        };
        changed || plugin_changed
    }

    fn dispatch_gamepad_event(&mut self, event: GamepadEvent) -> bool {
        if self.active.is_none() {
            if !event.pressed {
                return false;
            }
            let catalog = self.list_plugins();
            if catalog.is_empty() {
                return false;
            }
            return match event.button {
                GamepadButton::Up => {
                    self.launcher_selected = self
                        .launcher_selected
                        .checked_sub(1)
                        .unwrap_or(catalog.len() - 1);
                    true
                }
                GamepadButton::Down => {
                    self.launcher_selected = (self.launcher_selected + 1) % catalog.len();
                    true
                }
                GamepadButton::A | GamepadButton::Start => {
                    let target = catalog
                        .get(self.launcher_selected)
                        .map(|p| p.id.clone())
                        .unwrap_or_else(|| GAMEBOY_PLUGIN_ID.to_owned());
                    if let Err(err) = self.open(&target) {
                        self.status_override = Some(err.to_string());
                    }
                    true
                }
                _ => false,
            };
        }
        match self.active.as_mut() {
            Some(ActiveDockPlugin::RetroSnake(game)) => game.handle_gamepad(event),
            Some(ActiveDockPlugin::GameBoy(gb)) => gb.handle_gamepad(event),
            Some(ActiveDockPlugin::External { host, .. }) => {
                if let Some(button) = event.button.protocol_name() {
                    host.send(&HostMessage::Gamepad {
                        button: button.to_owned(),
                        pressed: event.pressed,
                    });
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    /// Handle a left-click inside the PluginDock region.
    pub fn handle_click(&mut self, col: u16, row: u16) -> DockClickOutcome {
        // 1. Check clickable header control pills first.
        if let Some(hit) = self
            .header_hits
            .iter()
            .find(|h| h.y == row && col >= h.x_start && col < h.x_end)
            .copied()
        {
            match hit.action {
                HeaderAction::PrevPlugin => self.cycle(false),
                HeaderAction::NextPlugin => self.cycle(true),
                HeaderAction::TogglePause => self.toggle_active_pause(),
                HeaderAction::ToggleGraphics => {
                    self.toggle_graphics_mode();
                }
                HeaderAction::OpenMenu => {
                    self.close();
                }
                HeaderAction::Close => {
                    self.close();
                    return DockClickOutcome::ReturnToComposer;
                }
            }
            return DockClickOutcome::KeepFocus;
        }

        // 2. If launcher is showing, click directly launches the clicked plugin row.
        if self.active.is_none() {
            if let Some(first_y) = self.launcher_first_row_y {
                if row >= first_y {
                    let idx = self.launcher_scroll + usize::from(row - first_y);
                    let catalog = self.list_plugins();
                    if let Some(item) = catalog.get(idx) {
                        self.launcher_selected = idx;
                        let id = item.id.clone();
                        if let Err(err) = self.open(&id) {
                            self.status_override = Some(err.to_string());
                        }
                    }
                }
            }
            return DockClickOutcome::KeepFocus;
        }

        // 3. If Game Boy Color ROM menu is showing, click directly launches the ROM row.
        if let Some(ActiveDockPlugin::GameBoy(gb)) = self.active.as_mut() {
            if !gb.is_playing() {
                if let Some(origin_y) = self.gb_menu_origin_y {
                    if row >= origin_y {
                        let rel = usize::from(row - origin_y);
                        gb.click_menu_row(rel, self.gb_rom_first_row);
                    }
                }
            }
        }

        DockClickOutcome::KeepFocus
    }

    pub fn handle_scroll(&mut self, rows: i32) -> bool {
        if self.active.is_none() {
            let catalog = self.list_plugins();
            if catalog.is_empty() {
                return false;
            }
            let next = if rows < 0 {
                self.launcher_selected
                    .saturating_sub(rows.unsigned_abs() as usize)
            } else {
                (self.launcher_selected + rows as usize).min(catalog.len().saturating_sub(1))
            };
            if next != self.launcher_selected {
                self.launcher_selected = next;
                return true;
            }
            return false;
        }
        if let Some(ActiveDockPlugin::GameBoy(gb)) = self.active.as_mut() {
            return gb.scroll_roms(rows);
        }
        false
    }

    fn toggle_active_pause(&mut self) {
        match self.active.as_mut() {
            Some(ActiveDockPlugin::RetroSnake(game)) => game.toggle_pause(),
            Some(ActiveDockPlugin::GameBoy(gb)) => gb.toggle_pause(),
            Some(ActiveDockPlugin::External { host, .. }) => {
                host.send(&HostMessage::Action {
                    name: "toggle_pause".to_owned(),
                });
            }
            None => {}
        }
    }

    /// Handle a key event while `FocusTarget::PluginDock` is focused.
    /// Does NOT consume `Esc` (caller unfocuses back to Composer).
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            return false;
        }

        // Launcher keyboard navigation when no plugin is active.
        if self.active.is_none() {
            if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
                return false;
            }
            let catalog = self.list_plugins();
            if catalog.is_empty() {
                return false;
            }
            return match key.code {
                KeyCode::Up | KeyCode::Char('k' | 'K') => {
                    self.launcher_selected = self
                        .launcher_selected
                        .checked_sub(1)
                        .unwrap_or(catalog.len() - 1);
                    true
                }
                KeyCode::Down | KeyCode::Char('j' | 'J') => {
                    self.launcher_selected = (self.launcher_selected + 1) % catalog.len();
                    true
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let target = catalog
                        .get(self.launcher_selected)
                        .map(|p| p.id.clone())
                        .unwrap_or_else(|| GAMEBOY_PLUGIN_ID.to_owned());
                    if let Err(err) = self.open(&target) {
                        self.status_override = Some(err.to_string());
                    }
                    true
                }
                _ => false,
            };
        }

        let gb_playing = matches!(
            self.active.as_ref(),
            Some(ActiveDockPlugin::GameBoy(gb)) if gb.is_playing()
        );
        if key.kind == KeyEventKind::Press {
            match key.code {
                KeyCode::Char('[') => {
                    self.cycle(false);
                    return true;
                }
                KeyCode::Char(']') => {
                    self.cycle(true);
                    return true;
                }
                KeyCode::F(2) => {
                    self.toggle_graphics_mode();
                    return true;
                }
                // Avoid bare letter shortcuts (`G`, `M`) closing/flashing an active Game Boy game;
                // use F2 / F4 or the clickable header bar pills while in-game.
                KeyCode::Char('g' | 'G') if !gb_playing => {
                    self.toggle_graphics_mode();
                    return true;
                }
                KeyCode::Char('m' | 'M') if !gb_playing => {
                    self.close();
                    return true;
                }
                _ => {}
            }
        }
        self.status_override = None;
        match self.active.as_mut() {
            Some(ActiveDockPlugin::RetroSnake(game)) => {
                if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat {
                    game.handle_key(key)
                } else {
                    false
                }
            }
            Some(ActiveDockPlugin::GameBoy(gb)) => gb.handle_key(key),
            Some(ActiveDockPlugin::External { host, .. }) => {
                if let Some(code) = format_key_code(key.code) {
                    host.send(&HostMessage::Key {
                        code,
                        modifiers: Vec::new(),
                        pressed: key.kind != KeyEventKind::Release,
                    });
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    /// Clear any active Kitty overlay image (e.g., when sidebar hides or an overlay opens).
    pub fn suppress_kitty_overlay(&mut self) {
        if self.had_kitty_image {
            self.pending_kitty = Some(KittyFlushAction::Clear);
            self.last_flushed_kitty = None;
        }
    }

    /// Consume the pending Kitty write/clear action to execute inside `TerminalSession::draw`.
    pub fn flush_kitty<W: std::io::Write>(&mut self, writer: &mut W) -> std::io::Result<()> {
        let Some(action) = self.pending_kitty.take() else {
            return Ok(());
        };
        match action {
            KittyFlushAction::Draw {
                frame,
                col,
                row,
                cols,
                rows,
            } => {
                let rect = Rect::new(col, row, cols, rows);
                if self.last_flushed_kitty == Some((frame.frame_id, rect)) {
                    return Ok(());
                }
                self.graphics
                    .write_frame(writer, &frame, col, row, cols, rows)?;
                self.had_kitty_image = true;
                self.last_flushed_kitty = Some((frame.frame_id, rect));
            }
            KittyFlushAction::Clear => {
                self.graphics.write_clear(writer)?;
                self.had_kitty_image = false;
                self.last_flushed_kitty = None;
            }
        }
        Ok(())
    }

    /// Render the inner area of the bottom PluginDock panel.
    pub fn render_inner(
        &mut self,
        frame: &mut Frame,
        inner: Rect,
        focused: bool,
        overlay_open: bool,
        capability: CapabilityProfile,
        theme: SemanticTheme,
    ) {
        self.header_hits.clear();
        self.launcher_first_row_y = None;
        self.gb_menu_origin_y = None;

        if self.last_inner_area != Some(inner) {
            self.graphics.refresh_cell_size();
            self.last_inner_area = Some(inner);
            self.last_flushed_kitty = None;
        }
        if inner.is_empty() {
            self.suppress_kitty_overlay();
            return;
        }
        if overlay_open {
            self.suppress_kitty_overlay();
        }

        if self.active.is_none() {
            self.suppress_kitty_overlay();
            self.render_launcher(frame, inner, focused, capability, theme);
            return;
        }

        // Reserve top 1-row clickable control bar (height >= 5) and a clean,
        // height-adaptive controls panel underneath the game screen.
        let (header_area, body_start_y, body_h) = if inner.height >= 5 {
            (
                Some(Rect::new(inner.x, inner.y, inner.width, 1)),
                inner.y + 1,
                inner.height - 1,
            )
        } else {
            (None, inner.y, inner.height)
        };
        let controls_rows: u16 = if body_h >= 14 {
            4 // 1-row subtle divider + status/controller + 2 structured control lines
        } else if body_h >= 11 {
            3 // status/controller + 2 structured control lines
        } else if body_h >= 7 {
            2 // status/controller + primary controls
        } else if body_h >= 3 {
            1 // compact status
        } else {
            0
        };
        let (canvas, footer) = if controls_rows > 0 {
            (
                Rect::new(inner.x, body_start_y, inner.width, body_h - controls_rows),
                Some(Rect::new(
                    inner.x,
                    body_start_y + body_h - controls_rows,
                    inner.width,
                    controls_rows,
                )),
            )
        } else {
            (Rect::new(inner.x, body_start_y, inner.width, body_h), None)
        };

        let (title, paused, is_pixel_capable, controls_ctx) =
            match self.active.as_ref().expect("checked above") {
                ActiveDockPlugin::RetroSnake(game) => (
                    "Retro Snake".to_owned(),
                    game.is_paused(),
                    true,
                    ControlsContext::RetroSnake,
                ),
                ActiveDockPlugin::GameBoy(gb) => (
                    gb.active_title().to_owned(),
                    gb.is_paused(),
                    gb.is_playing(),
                    if gb.is_playing() {
                        ControlsContext::GameBoyPlaying
                    } else {
                        ControlsContext::GameBoyMenu
                    },
                ),
                ActiveDockPlugin::External { manifest, .. } => (
                    manifest.name.clone(),
                    !focused,
                    true,
                    ControlsContext::External,
                ),
            };

        if let Some(header) = header_area {
            self.render_header_bar(
                frame,
                header,
                &title,
                paused,
                is_pixel_capable,
                focused,
                capability.glyph_mode,
                theme,
            );
        }

        let mut footer_text;
        let mut pixel_frame: Option<PluginFrame> = None;
        let mut text_lines: Option<Vec<StyledTextLine>> = None;

        match self.active.as_mut().expect("checked above") {
            ActiveDockPlugin::RetroSnake(game) => {
                pixel_frame = Some(game.frame().clone());
                footer_text = game.score_summary();
            }
            ActiveDockPlugin::GameBoy(gb) => {
                footer_text = gb.status_line().to_owned();
                match gb.render_output(usize::from(canvas.height)) {
                    GameBoyOutput::Pixels(px) => pixel_frame = Some(px.clone()),
                    GameBoyOutput::Menu {
                        lines,
                        rom_first_row,
                    } => {
                        self.gb_menu_origin_y = Some(canvas.y);
                        self.gb_rom_first_row = rom_first_row;
                        text_lines = Some(lines);
                    }
                }
            }
            ActiveDockPlugin::External { manifest, host } => {
                let (snap_frame, status, exited) = host.snapshot();
                footer_text = exited
                    .clone()
                    .or(status)
                    .unwrap_or_else(|| manifest.name.clone());
                match snap_frame {
                    SubprocessFrame::Pixels(px) => pixel_frame = Some(px),
                    SubprocessFrame::Text(lines) => text_lines = Some(lines),
                    SubprocessFrame::None => {
                        let msg = exited.unwrap_or_else(|| format!("Starting {}…", manifest.name));
                        text_lines = Some(vec![StyledTextLine {
                            text: msg,
                            tone: TextTone::Muted,
                        }]);
                    }
                }
            }
        }

        if let Some(override_status) = self.status_override.as_deref() {
            footer_text = override_status.to_owned();
        }

        if let Some(px) = pixel_frame {
            if self.graphics.mode() == GraphicsMode::Kitty && !overlay_open {
                let fit = self.graphics.fit_rect(canvas, px.width, px.height);
                frame.render_widget(
                    Paragraph::new("").style(Style::default().bg(theme.surface)),
                    canvas,
                );
                if self.last_flushed_kitty != Some((px.frame_id, fit)) {
                    self.pending_kitty = Some(KittyFlushAction::Draw {
                        frame: px,
                        col: fit.x,
                        row: fit.y,
                        cols: fit.width,
                        rows: fit.height,
                    });
                }
            } else {
                if self.had_kitty_image {
                    self.pending_kitty = Some(KittyFlushAction::Clear);
                }
                render_half_block(&px, canvas, frame.buffer_mut(), theme.surface);
            }
        } else if let Some(lines) = text_lines {
            if self.had_kitty_image {
                self.pending_kitty = Some(KittyFlushAction::Clear);
            }
            let styled: Vec<Line<'static>> = lines
                .into_iter()
                .map(|item| {
                    let style = match item.tone {
                        TextTone::Normal => Style::default().fg(theme.foreground),
                        TextTone::Muted => Style::default().fg(theme.foreground_muted),
                        TextTone::Accent => Style::default()
                            .fg(theme.identity)
                            .add_modifier(Modifier::BOLD),
                        TextTone::Success => Style::default().fg(theme.success),
                        TextTone::Warning => Style::default().fg(theme.warning),
                        TextTone::Error => Style::default().fg(theme.error),
                    };
                    Line::styled(item.text, style)
                })
                .collect();
            frame.render_widget(
                Paragraph::new(styled)
                    .style(Style::default().fg(theme.foreground).bg(theme.surface)),
                canvas,
            );
        }

        if let Some(footer_area) = footer {
            render_controls_footer(
                frame,
                footer_area,
                controls_ctx,
                &footer_text,
                self.gamepad.connected(),
                focused,
                capability.glyph_mode,
                theme,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_header_bar(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        paused: bool,
        is_pixel_capable: bool,
        focused: bool,
        glyph_mode: GlyphMode,
        theme: SemanticTheme,
    ) {
        let ascii = glyph_mode == GlyphMode::Ascii;
        let state_glyph = if paused {
            if ascii {
                "||"
            } else {
                "⏸"
            }
        } else if ascii {
            ">"
        } else {
            "▶"
        };
        let mut candidates: Vec<(u8, &'static str, HeaderAction)> = Vec::with_capacity(6);
        // Priority order (lower = keep first when narrow): Close, Menu, Pause, Graphics, Prev/Next.
        candidates.push((4, if ascii { "<" } else { "‹" }, HeaderAction::PrevPlugin));
        candidates.push((5, if ascii { ">" } else { "›" }, HeaderAction::NextPlugin));
        candidates.push((
            2,
            if paused {
                if ascii {
                    "P"
                } else {
                    "▶"
                }
            } else if ascii {
                "||"
            } else {
                "⏸"
            },
            HeaderAction::TogglePause,
        ));
        if is_pixel_capable {
            candidates.push((
                3,
                match self.graphics.mode() {
                    GraphicsMode::Kitty => "GPU",
                    GraphicsMode::HalfBlock => "2x",
                },
                HeaderAction::ToggleGraphics,
            ));
        }
        candidates.push((1, if ascii { "M" } else { "≡" }, HeaderAction::OpenMenu));
        candidates.push((0, if ascii { "x" } else { "×" }, HeaderAction::Close));

        // Reserve enough room for the title (at least 13 cols when width allows so names like
        // "Retro Snake" stay untruncated on 36-40 col sidebars), dropping lowest-priority pills first.
        let min_title = usize::from(area.width).min(15);
        let max_right = usize::from(area.width).saturating_sub(min_title);
        let mut keep = vec![false; candidates.len()];
        let mut order: Vec<usize> = (0..candidates.len()).collect();
        order.sort_by_key(|&i| candidates[i].0);
        let mut right_width: usize = 0;
        for idx in order {
            let w = unicode_width::UnicodeWidthStr::width(candidates[idx].1) + 1;
            if right_width + w <= max_right {
                right_width += w;
                keep[idx] = true;
            }
        }
        let right_spans: Vec<(&'static str, HeaderAction)> = candidates
            .into_iter()
            .enumerate()
            .filter_map(|(i, (_, label, action))| keep[i].then_some((label, action)))
            .collect();

        let title_budget = usize::from(area.width).saturating_sub(right_width + 2);
        let title_trimmed: String = title.chars().take(title_budget).collect();
        let left_text = format!("{state_glyph} {title_trimmed}");
        let left_width = unicode_width::UnicodeWidthStr::width(left_text.as_str());
        let pad = usize::from(area.width).saturating_sub(left_width + right_width);

        let mut spans = vec![
            Span::styled(
                left_text,
                if focused {
                    Style::default()
                        .fg(theme.identity)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.foreground)
                },
            ),
            Span::raw(" ".repeat(pad)),
        ];

        let mut cursor_x = area.x.saturating_add((left_width + pad) as u16);
        let btn_style = Style::default().fg(theme.foreground_muted);
        let close_style = Style::default().fg(theme.foreground);
        for (label, action) in right_spans {
            let start = cursor_x;
            spans.push(Span::raw(" "));
            cursor_x = cursor_x.saturating_add(1);
            let w = unicode_width::UnicodeWidthStr::width(label) as u16;
            spans.push(Span::styled(
                label,
                if action == HeaderAction::Close {
                    close_style
                } else {
                    btn_style
                },
            ));
            cursor_x = cursor_x.saturating_add(w);
            // Include the leading separator cell in the pill's click target so 1-char glyphs
            // like `×` or `⏸` have a comfortable 2-cell hitbox without overlapping neighbors.
            self.header_hits.push(HeaderButtonHit {
                x_start: start,
                x_end: cursor_x,
                y: area.y,
                action,
            });
        }

        frame.render_widget(
            Paragraph::new(Line::from(spans))
                .style(Style::default().fg(theme.foreground).bg(theme.surface)),
            area,
        );
    }

    fn render_launcher(
        &mut self,
        frame: &mut Frame,
        inner: Rect,
        focused: bool,
        capability: CapabilityProfile,
        theme: SemanticTheme,
    ) {
        let catalog = self.list_plugins();
        let ascii = capability.glyph_mode == GlyphMode::Ascii;
        let muted = Style::default().fg(theme.foreground_muted);
        let accent = Style::default()
            .fg(theme.identity)
            .add_modifier(Modifier::BOLD);

        let mut lines: Vec<Line<'static>> = Vec::new();
        if let Some(pad) = self.gamepad.connected() {
            let pad_badge = if ascii {
                format!("[PAD] {}", pad.label)
            } else {
                format!("◉ {}", pad.label)
            };
            let left = "No plugin loaded";
            let width = usize::from(inner.width);
            let badge_w = unicode_width::UnicodeWidthStr::width(pad_badge.as_str());
            if left.len() + badge_w < width {
                let gap = width.saturating_sub(left.len() + badge_w);
                lines.push(Line::from(vec![
                    Span::styled(
                        left,
                        if focused {
                            Style::default().fg(theme.foreground)
                        } else {
                            muted
                        },
                    ),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(
                        pad_badge,
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
            } else {
                lines.push(Line::styled(
                    left,
                    if focused {
                        Style::default().fg(theme.foreground)
                    } else {
                        muted
                    },
                ));
            }
        } else {
            lines.push(Line::styled(
                "No plugin loaded",
                if focused {
                    Style::default().fg(theme.foreground)
                } else {
                    muted
                },
            ));
        }

        let footer_rows = usize::from(inner.height >= 4);
        let list_cap = usize::from(inner.height)
            .saturating_sub(1 + footer_rows)
            .max(1);

        if !catalog.is_empty() && inner.height >= 3 {
            self.launcher_first_row_y = Some(inner.y + 1);
            let selected = self.launcher_selected.min(catalog.len() - 1);
            if selected < self.launcher_scroll {
                self.launcher_scroll = selected;
            } else if selected >= self.launcher_scroll + list_cap {
                self.launcher_scroll = selected + 1 - list_cap;
            }

            let width = usize::from(inner.width);
            for (idx, item) in catalog
                .iter()
                .enumerate()
                .skip(self.launcher_scroll)
                .take(list_cap)
            {
                let is_sel = idx == selected && focused;
                let marker = if is_sel {
                    if ascii {
                        "> "
                    } else {
                        "▸ "
                    }
                } else {
                    "  "
                };
                let badge_w = item.badge.chars().count();
                let name_budget = width.saturating_sub(marker.len() + badge_w + 2).max(6);
                let name: String = item.name.chars().take(name_budget).collect();
                let gap = width
                    .saturating_sub(marker.len() + name.chars().count() + badge_w)
                    .max(1);
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{marker}{name}"),
                        if is_sel {
                            accent
                        } else {
                            Style::default().fg(theme.foreground)
                        },
                    ),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(item.badge.clone(), muted),
                ]));
            }
        }

        if footer_rows > 0 {
            while lines.len() + 1 < usize::from(inner.height) {
                lines.push(Line::default());
            }
            let hint = self.status_override.as_deref().unwrap_or(if focused {
                if self.gamepad.connected().is_some() {
                    "Click/D-Pad pick · Enter/A launch · Esc chat"
                } else {
                    "Click/↑↓ pick · Enter launch · Esc chat"
                }
            } else {
                "Click a plugin to launch · /dock"
            });
            lines.push(Line::styled(hint.to_owned(), muted));
        }

        frame.render_widget(
            Paragraph::new(lines).style(Style::default().fg(theme.foreground).bg(theme.surface)),
            inner,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlsContext {
    GameBoyPlaying,
    GameBoyMenu,
    RetroSnake,
    External,
}

#[allow(clippy::too_many_arguments)]
fn render_controls_footer(
    frame: &mut Frame,
    area: Rect,
    ctx: ControlsContext,
    status_text: &str,
    gamepad: Option<&ConnectedGamepadInfo>,
    focused: bool,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
) {
    let ascii = glyph_mode == GlyphMode::Ascii;
    let width = usize::from(area.width);
    let height = usize::from(area.height);
    if width == 0 || height == 0 {
        return;
    }

    let key_style = Style::default()
        .fg(if focused {
            theme.identity
        } else {
            theme.foreground
        })
        .add_modifier(Modifier::BOLD);
    let desc_style = Style::default().fg(theme.foreground_muted);
    let status_is_save = status_text.starts_with("Saved");
    let status_style = if status_is_save {
        Style::default()
            .fg(theme.success)
            .add_modifier(Modifier::BOLD)
    } else if focused {
        Style::default().fg(theme.foreground)
    } else {
        desc_style
    };

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(height);

    // Subtle hairline separator above controls when height >= 4.
    if height >= 4 {
        let rule = if ascii { "-" } else { "─" }.repeat(width);
        lines.push(Line::styled(rule, Style::default().fg(theme.border)));
    }

    // Row 1: live status on the left + active controller / keyboard badge on the right.
    let left_status = if focused || status_is_save {
        status_text.to_owned()
    } else {
        format!("Click to play · {status_text}")
    };
    let (badge, badge_style) = match gamepad {
        Some(pad) => (
            if ascii {
                format!("[PAD] {}", pad.label)
            } else {
                format!("◉ {}", pad.label)
            },
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD),
        ),
        None => ("Keyboard".to_owned(), desc_style),
    };
    let badge_w = unicode_width::UnicodeWidthStr::width(badge.as_str());
    if width > badge_w + 6 {
        let left_budget = width.saturating_sub(badge_w + 1);
        let left_trim: String = left_status.chars().take(left_budget).collect();
        let left_w = unicode_width::UnicodeWidthStr::width(left_trim.as_str());
        let gap = width.saturating_sub(left_w + badge_w);
        lines.push(Line::from(vec![
            Span::styled(left_trim, status_style),
            Span::raw(" ".repeat(gap)),
            Span::styled(badge, badge_style),
        ]));
    } else {
        let left_trim: String = left_status.chars().take(width).collect();
        lines.push(Line::styled(left_trim, status_style));
    }

    let wide = width >= 48;
    let medium = width >= 40;
    if lines.len() < height {
        let row1: &[(&str, &str)] = match (ctx, gamepad.map(|g| g.layout)) {
            (ControlsContext::GameBoyPlaying, Some(ControllerLayout::Nintendo)) => {
                if wide {
                    &[
                        ("D-Pad/Stick", "Move"),
                        ("A/B", "Action"),
                        ("+/-", "Start/Sel"),
                    ]
                } else {
                    &[("D-Pad", "Move"), ("A/B", "Act"), ("+/-", "Start/Sel")]
                }
            }
            (ControlsContext::GameBoyPlaying, Some(ControllerLayout::Standard)) => {
                if wide {
                    &[
                        ("D-Pad/Stick", "Move"),
                        ("A/B", "Action"),
                        ("Start/Sel", "Menu"),
                    ]
                } else {
                    &[("D-Pad", "Move"), ("A/B", "Act"), ("Start/Sel", "Menu")]
                }
            }
            (ControlsContext::GameBoyPlaying, None) => {
                if medium {
                    if ascii {
                        &[
                            ("WASD/Arrows", "Move"),
                            ("Z/Spc", "A"),
                            ("X", "B"),
                            ("Ent", "Start"),
                        ]
                    } else {
                        &[
                            ("WASD/↑↓←→", "Move"),
                            ("Z/Spc", "A"),
                            ("X", "B"),
                            ("⏎", "Start"),
                        ]
                    }
                } else if ascii {
                    &[
                        ("WASD", "Move"),
                        ("Z/Spc", "A"),
                        ("X", "B"),
                        ("Ent", "Start"),
                    ]
                } else {
                    &[("WASD", "Move"), ("Z/Spc", "A"), ("X", "B"), ("⏎", "Start")]
                }
            }
            (ControlsContext::GameBoyMenu, Some(_)) => {
                if ascii {
                    &[("D-Pad", "Pick"), ("A/Ent", "Play"), ("R", "Rescan")]
                } else {
                    &[("↑↓/Pad", "Pick"), ("A/⏎", "Play"), ("R", "Rescan")]
                }
            }
            (ControlsContext::GameBoyMenu, None) => {
                if ascii {
                    &[("Up/Dn", "Pick"), ("Enter", "Play"), ("R", "Rescan")]
                } else {
                    &[("↑↓/Click", "Pick"), ("⏎", "Play"), ("R", "Rescan")]
                }
            }
            (ControlsContext::RetroSnake, Some(_)) => {
                &[("D-Pad/WASD", "Steer"), ("Start", "Pause"), ("R", "Reset")]
            }
            (ControlsContext::RetroSnake, None) => {
                if ascii {
                    &[("WASD/Arr", "Steer"), ("Space", "Pause"), ("R", "Reset")]
                } else {
                    &[("WASD/↑↓←→", "Steer"), ("Space", "Pause"), ("R", "Reset")]
                }
            }
            (ControlsContext::External, _) => &[("[/]", "Switch"), ("M", "Menu"), ("Esc", "Chat")],
        };
        lines.push(build_key_legend_line(row1, key_style, desc_style));
    }

    if lines.len() < height {
        let row2: &[(&str, &str)] = match (ctx, gamepad.is_some()) {
            (ControlsContext::GameBoyPlaying, true) => {
                if wide {
                    &[
                        ("WASD/Z/X", "Keys"),
                        ("F5/F8", "State"),
                        ("Home/P", "Pause"),
                        ("Esc", "Chat"),
                    ]
                } else if medium {
                    &[
                        ("F5", "Save"),
                        ("F8", "Load"),
                        ("Home", "Pause"),
                        ("Esc", "Chat"),
                    ]
                } else {
                    &[("F5/F8", "State"), ("P", "Pause"), ("Esc", "Chat")]
                }
            }
            (ControlsContext::GameBoyPlaying, false) => {
                if wide {
                    &[
                        ("Tab", "Select"),
                        ("F5", "Save"),
                        ("F8", "Load"),
                        ("P", "Pause"),
                        ("Esc", "Chat"),
                    ]
                } else if medium {
                    &[
                        ("Tab", "Sel"),
                        ("F5/F8", "Sav/Ld"),
                        ("P", "Pause"),
                        ("Esc", "Chat"),
                    ]
                } else {
                    &[("Tab", "Sel"), ("F5/F8", "State"), ("Esc", "Chat")]
                }
            }
            (ControlsContext::GameBoyMenu, _) => {
                &[("[/]", "Switch"), ("M", "Menu"), ("Esc", "Chat")]
            }
            (ControlsContext::RetroSnake, _) => &[
                ("[/]", "Switch"),
                ("G", "GPU/2x"),
                ("M", "Menu"),
                ("Esc", "Chat"),
            ],
            (ControlsContext::External, _) => &[("G", "GPU/2x"), ("Esc", "Chat")],
        };
        lines.push(build_key_legend_line(row2, key_style, desc_style));
    }

    frame.render_widget(
        Paragraph::new(lines).style(Style::default().fg(theme.foreground).bg(theme.surface)),
        area,
    );
}

fn build_key_legend_line(
    items: &[(&str, &str)],
    key_style: Style,
    desc_style: Style,
) -> Line<'static> {
    let mut spans = Vec::with_capacity(items.len() * 4);
    for (idx, (key, desc)) in items.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled((*key).to_owned(), key_style));
        spans.push(Span::raw(" "));
        spans.push(Span::styled((*desc).to_owned(), desc_style));
    }
    Line::from(spans)
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

fn format_key_code(code: KeyCode) -> Option<String> {
    match code {
        KeyCode::Up => Some("Up".to_owned()),
        KeyCode::Down => Some("Down".to_owned()),
        KeyCode::Left => Some("Left".to_owned()),
        KeyCode::Right => Some("Right".to_owned()),
        KeyCode::Enter => Some("Enter".to_owned()),
        KeyCode::Backspace => Some("Backspace".to_owned()),
        KeyCode::Tab => Some("Tab".to_owned()),
        KeyCode::Char(c) => Some(c.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn plugin_dock_opens_snake_cycles_and_renders_half_block_cleanly() {
        let mut mgr = PluginDockManager::new(None);
        mgr.graphics.set_mode(GraphicsMode::HalfBlock);
        assert!(mgr.active_id().is_none());

        let opened = mgr.open("snake").expect("open snake");
        assert_eq!(opened, "Retro Snake");
        mgr.set_focused(true);
        assert!(mgr.wants_tick());

        let mut terminal = Terminal::new(TestBackend::new(40, 16)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                mgr.render_inner(
                    frame,
                    area,
                    true,
                    false,
                    CapabilityProfile::detect(),
                    SemanticTheme::resolve(
                        crate::tui_v2::presentation::theme::ThemeKind::MitsuroDark,
                        crate::tui_v2::model::capability::ColorDepth::TrueColor,
                    ),
                );
            })
            .unwrap();
        let symbols: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            symbols.contains("▀"),
            "half-block pixels should render for snake framebuffer"
        );
        assert!(symbols.contains("Retro Snake"));

        // Cycle to Game Boy Color via ']' key.
        assert!(mgr.handle_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE)));
        assert_eq!(mgr.active_id(), Some(GAMEBOY_PLUGIN_ID));

        // 'm' returns cleanly to the interactive launcher menu.
        assert!(mgr.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)));
        assert!(mgr.active_id().is_none());

        // Esc must NOT be consumed by plugin dock (caller returns focus to composer).
        assert!(!mgr.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    }

    #[test]
    fn kitty_flush_skips_unchanged_frames_to_avoid_recompression_storm() {
        let mut mgr = PluginDockManager::new(None);
        mgr.graphics.set_mode(GraphicsMode::Kitty);
        mgr.open("snake").unwrap();
        mgr.set_focused(true);

        let mut terminal = Terminal::new(TestBackend::new(40, 16)).unwrap();
        let draw_once = |mgr: &mut PluginDockManager, terminal: &mut Terminal<TestBackend>| {
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    mgr.render_inner(
                        frame,
                        area,
                        true,
                        false,
                        CapabilityProfile::detect(),
                        SemanticTheme::resolve(
                            crate::tui_v2::presentation::theme::ThemeKind::MitsuroDark,
                            crate::tui_v2::model::capability::ColorDepth::TrueColor,
                        ),
                    );
                })
                .unwrap();
            let mut out = Vec::new();
            mgr.flush_kitty(&mut out).unwrap();
            out
        };

        let first = draw_once(&mut mgr, &mut terminal);
        assert!(!first.is_empty(), "first frame must transmit Kitty APC");

        let second = draw_once(&mut mgr, &mut terminal);
        assert!(
            second.is_empty(),
            "unchanged frame must emit zero Kitty bytes"
        );
    }

    #[test]
    fn controls_footer_renders_structured_nintendo_and_keyboard_legends() {
        let mut terminal = Terminal::new(TestBackend::new(40, 4)).unwrap();
        let theme = SemanticTheme::resolve(
            crate::tui_v2::presentation::theme::ThemeKind::MitsuroDark,
            crate::tui_v2::model::capability::ColorDepth::TrueColor,
        );
        let pro_pad = ConnectedGamepadInfo {
            label: "Pro Controller".to_owned(),
            layout: ControllerLayout::Nintendo,
        };
        terminal
            .draw(|frame| {
                render_controls_footer(
                    frame,
                    frame.area(),
                    ControlsContext::GameBoyPlaying,
                    "Saved (Pokemon Yellow.srm)",
                    Some(&pro_pad),
                    true,
                    GlyphMode::Unicode,
                    theme,
                );
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Pro Controller"));
        assert!(text.contains("D-Pad"));
        assert!(text.contains("F5"));
        assert!(text.contains("Esc Chat"));

        // Narrow 34-col dock must also keep Esc Chat and F5/F8 unclipped.
        let mut narrow = Terminal::new(TestBackend::new(34, 4)).unwrap();
        narrow
            .draw(|frame| {
                render_controls_footer(
                    frame,
                    frame.area(),
                    ControlsContext::GameBoyPlaying,
                    "Playing",
                    None,
                    true,
                    GlyphMode::Unicode,
                    theme,
                );
            })
            .unwrap();
        let narrow_text: String = narrow
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(narrow_text.contains("WASD"));
        assert!(narrow_text.contains("F5/F8"));
        assert!(narrow_text.contains("Esc Chat"));
    }
}
