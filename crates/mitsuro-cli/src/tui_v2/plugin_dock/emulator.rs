//! Game Boy / Game Boy Color dock plugin powered by an isolated LibRetro worker.
//!
//! Discovers system and user LibRetro cores (`gambatte`, `sameboy`, `gearboy`,
//! `mgba`) and `.gb`/`.gbc` ROMs across canonical `~/.config/mitsuro/gameboy-color/`,
//! prior-generation compatibility directories, and `~/.mitsuro/retroarch/` paths.
//! Launches the emulator in an isolated `mitsuro __dock-retroarch` child process.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};

use super::gamepad::{GamepadButton, GamepadEvent};
use super::graphics::PluginFrame;
use super::host::{SubprocessFrame, SubprocessPlugin};
use super::protocol::{HostMessage, StyledTextLine, TextTone};

pub const GAMEBOY_PLUGIN_ID: &str = "gameboy-color";

const CORE_FILENAMES: &[&str] = &[
    "gambatte_libretro.so",
    "sameboy_libretro.so",
    "gearboy_libretro.so",
    "mgba_libretro.so",
];

const ROM_EXTENSIONS: &[&str] = &["gb", "gbc"];

#[derive(Debug, Clone)]
pub struct DiscoveredRom {
    pub name: String,
    pub path: PathBuf,
}

pub enum GameBoyOutput<'a> {
    Menu {
        lines: Vec<StyledTextLine>,
        rom_first_row: usize,
    },
    Pixels(&'a PluginFrame),
}

pub struct GameBoyDockPlugin {
    core_path: Option<PathBuf>,
    roms: Vec<DiscoveredRom>,
    selected_rom: usize,
    rom_scroll: usize,
    worker: Option<SubprocessPlugin>,
    active_rom_name: Option<String>,
    last_frame: Option<PluginFrame>,
    status: String,
    paused: bool,
    focused: bool,
}

impl GameBoyDockPlugin {
    pub fn new() -> Self {
        let mut plugin = Self {
            core_path: None,
            roms: Vec::new(),
            selected_rom: 0,
            rom_scroll: 0,
            worker: None,
            active_rom_name: None,
            last_frame: None,
            status: "Select a ROM to play".to_owned(),
            paused: false,
            focused: false,
        };
        plugin.rescan();
        plugin
    }

    pub fn rescan(&mut self) {
        self.core_path = discover_gameboy_core();
        self.roms = discover_gameboy_roms();
        if self.selected_rom >= self.roms.len() {
            self.selected_rom = 0;
        }
        self.rom_scroll = self.rom_scroll.min(self.selected_rom);
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if let Some(worker) = self.worker.as_mut() {
            worker.send(&HostMessage::Focus { focused });
        }
    }

    pub fn is_playing(&self) -> bool {
        self.worker.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.paused || !self.focused
    }

    pub fn active_title(&self) -> &str {
        self.active_rom_name.as_deref().unwrap_or("Game Boy Color")
    }

    pub fn toggle_pause(&mut self) {
        if self.worker.is_none() {
            return;
        }
        self.paused = !self.paused;
        if let Some(worker) = self.worker.as_mut() {
            worker.send(&HostMessage::Action {
                name: "toggle_pause".to_owned(),
            });
        }
        self.status = if self.paused {
            "Paused · press P or Home to resume".to_owned()
        } else {
            format!(
                "Playing {}",
                self.active_rom_name.as_deref().unwrap_or("Game Boy")
            )
        };
    }

    pub fn wants_tick(&self) -> bool {
        self.worker.is_some() && self.focused && !self.paused
    }

    pub fn status_line(&self) -> &str {
        &self.status
    }

    pub fn open_rom_path(&mut self, rom_path: PathBuf) -> anyhow::Result<String> {
        if !rom_path.is_file() {
            anyhow::bail!("ROM not found: {}", rom_path.display());
        }
        let name = rom_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Game Boy ROM")
            .to_owned();
        self.launch_rom(DiscoveredRom {
            name: name.clone(),
            path: rom_path,
        })?;
        Ok(name)
    }

    pub fn scroll_roms(&mut self, delta: i32) -> bool {
        if self.worker.is_some() || self.roms.is_empty() {
            return false;
        }
        let next = if delta < 0 {
            self.selected_rom
                .saturating_sub(delta.unsigned_abs() as usize)
        } else {
            (self.selected_rom + delta as usize).min(self.roms.len().saturating_sub(1))
        };
        if next != self.selected_rom {
            self.selected_rom = next;
            true
        } else {
            false
        }
    }

    pub fn click_menu_row(&mut self, relative_row: usize, rom_first_row: usize) -> bool {
        if self.worker.is_some() || relative_row < rom_first_row {
            return false;
        }
        let rom_idx = self.rom_scroll + (relative_row - rom_first_row);
        if rom_idx < self.roms.len() {
            self.selected_rom = rom_idx;
            self.launch_selected_rom();
            true
        } else {
            false
        }
    }

    pub fn poll_and_tick(&mut self) -> bool {
        let mut changed = false;

        if let Some(worker) = self.worker.as_mut() {
            if worker.poll_update() {
                changed = true;
                let (frame, status, exited) = worker.snapshot();
                if let SubprocessFrame::Pixels(px) = frame {
                    self.last_frame = Some(px);
                }
                if let Some(s) = status {
                    self.status = s;
                }
                if let Some(exit_msg) = exited {
                    self.status = format!("{exit_msg} · Enter/A to relaunch");
                    self.worker = None;
                    self.last_frame = None;
                }
            }
        }
        changed
    }

    pub fn handle_gamepad(&mut self, event: GamepadEvent) -> bool {
        if self.worker.is_none() {
            if !event.pressed {
                return false;
            }
            return match event.button {
                GamepadButton::Up => {
                    if !self.roms.is_empty() {
                        self.selected_rom = self
                            .selected_rom
                            .checked_sub(1)
                            .unwrap_or(self.roms.len() - 1);
                    }
                    true
                }
                GamepadButton::Down => {
                    if !self.roms.is_empty() {
                        self.selected_rom = (self.selected_rom + 1) % self.roms.len();
                    }
                    true
                }
                GamepadButton::A | GamepadButton::Start => {
                    self.launch_selected_rom();
                    true
                }
                _ => false,
            };
        }

        if event.button == GamepadButton::Pause {
            if event.pressed {
                self.toggle_pause();
                return true;
            }
            return false;
        }
        if let Some(name) = event.button.protocol_name() {
            if let Some(worker) = self.worker.as_mut() {
                worker.send(&HostMessage::Gamepad {
                    button: name.to_owned(),
                    pressed: event.pressed,
                });
                return true;
            }
        }
        false
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.worker.is_none() {
            if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
                return false;
            }
            return match key.code {
                KeyCode::Up | KeyCode::Char('k' | 'K' | 'w' | 'W') => {
                    if !self.roms.is_empty() {
                        self.selected_rom = self
                            .selected_rom
                            .checked_sub(1)
                            .unwrap_or(self.roms.len() - 1);
                    }
                    true
                }
                KeyCode::Down | KeyCode::Char('j' | 'J' | 's' | 'S') => {
                    if !self.roms.is_empty() {
                        self.selected_rom = (self.selected_rom + 1) % self.roms.len();
                    }
                    true
                }
                KeyCode::Char('r' | 'R') => {
                    self.rescan();
                    self.status = format!("Scanned {} ROM(s)", self.roms.len());
                    true
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    self.launch_selected_rom();
                    true
                }
                _ => false,
            };
        }

        // Playing mode: forward controls to the isolated LibRetro child process.
        // Avoid accidental game-killing bare letter keys next to WASD (use F4 or ≡ pill for ROM list).
        let pressed = key.kind != KeyEventKind::Release;
        if pressed {
            match key.code {
                KeyCode::Char('p' | 'P') => {
                    self.toggle_pause();
                    return true;
                }
                KeyCode::F(5) => {
                    if let Some(worker) = self.worker.as_mut() {
                        worker.send(&HostMessage::Action {
                            name: "save_state".to_owned(),
                        });
                    }
                    return true;
                }
                KeyCode::F(8) => {
                    if let Some(worker) = self.worker.as_mut() {
                        worker.send(&HostMessage::Action {
                            name: "load_state".to_owned(),
                        });
                    }
                    return true;
                }
                KeyCode::F(4) => {
                    self.stop_worker();
                    self.status = "ROM menu · Click, Enter, or A to play".to_owned();
                    return true;
                }
                _ => {}
            }
        }

        if let Some(code) = key_code_label(key.code) {
            if let Some(worker) = self.worker.as_mut() {
                worker.send(&HostMessage::Key {
                    code,
                    modifiers: Vec::new(),
                    pressed,
                });
            }
            return true;
        }
        false
    }

    pub fn render_output(&mut self, max_rows: usize) -> GameBoyOutput<'_> {
        if let Some(frame) = self.last_frame.as_ref() {
            if self.worker.is_some() {
                return GameBoyOutput::Pixels(frame);
            }
        }

        let mut lines = Vec::new();
        match self.core_path.as_ref() {
            Some(core) => {
                let name = core
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("libretro core")
                    .trim_end_matches("_libretro.so");
                lines.push(StyledTextLine {
                    text: format!("Core: {name} (ready)"),
                    tone: TextTone::Success,
                });
            }
            None => {
                lines.push(StyledTextLine {
                    text: "Core: none found (gambatte/sameboy/mgba)".to_owned(),
                    tone: TextTone::Warning,
                });
                lines.push(StyledTextLine {
                    text: "Install: pacman -S libretro-gambatte".to_owned(),
                    tone: TextTone::Muted,
                });
            }
        }

        let rom_first_row;
        if self.roms.is_empty() {
            rom_first_row = usize::MAX;
            lines.push(StyledTextLine {
                text: String::new(),
                tone: TextTone::Normal,
            });
            lines.push(StyledTextLine {
                text: "No .gb / .gbc ROMs found.".to_owned(),
                tone: TextTone::Muted,
            });
            lines.push(StyledTextLine {
                text: "Drop ROMs in:".to_owned(),
                tone: TextTone::Muted,
            });
            lines.push(StyledTextLine {
                text: "  ~/.config/mitsuro/gameboy-color/roms/".to_owned(),
                tone: TextTone::Accent,
            });
            lines.push(StyledTextLine {
                text: "Or run /dock load <path> · R rescan".to_owned(),
                tone: TextTone::Muted,
            });
        } else {
            lines.push(StyledTextLine {
                text: format!("ROMS ({}) — click or Enter to play:", self.roms.len()),
                tone: TextTone::Muted,
            });
            rom_first_row = lines.len();
            let list_cap = max_rows.saturating_sub(rom_first_row).max(1);
            if self.selected_rom < self.rom_scroll {
                self.rom_scroll = self.selected_rom;
            } else if self.selected_rom >= self.rom_scroll + list_cap {
                self.rom_scroll = self.selected_rom + 1 - list_cap;
            }
            for (idx, rom) in self
                .roms
                .iter()
                .enumerate()
                .skip(self.rom_scroll)
                .take(list_cap)
            {
                let marker = if idx == self.selected_rom {
                    "▸ "
                } else {
                    "  "
                };
                lines.push(StyledTextLine {
                    text: format!("{marker}{}", rom.name),
                    tone: if idx == self.selected_rom {
                        TextTone::Accent
                    } else {
                        TextTone::Normal
                    },
                });
            }
        }
        GameBoyOutput::Menu {
            lines,
            rom_first_row,
        }
    }

    fn launch_selected_rom(&mut self) {
        let Some(rom) = self.roms.get(self.selected_rom).cloned() else {
            self.status = "No ROM selected".to_owned();
            return;
        };
        if let Err(err) = self.launch_rom(rom) {
            self.status = err.to_string();
        }
    }

    fn launch_rom(&mut self, rom: DiscoveredRom) -> anyhow::Result<()> {
        let Some(core) = self.core_path.clone() else {
            anyhow::bail!("Install gambatte_libretro.so first");
        };
        let exe = std::env::current_exe()
            .map_err(|err| anyhow::anyhow!("Unable to locate mitsuro binary: {err}"))?;
        let save_dir = canonical_gameboy_root().join("saves");
        let args = vec![
            "__dock-retroarch".to_owned(),
            "--core".to_owned(),
            core.to_string_lossy().into_owned(),
            "--rom".to_owned(),
            rom.path.to_string_lossy().into_owned(),
            "--save-dir".to_owned(),
            save_dir.to_string_lossy().into_owned(),
        ];
        let mut worker =
            SubprocessPlugin::spawn(&exe.to_string_lossy(), &args, None, 40, 18, 160, 144)?;
        worker.send(&HostMessage::Focus {
            focused: self.focused,
        });
        self.worker = Some(worker);
        self.active_rom_name = Some(rom.name.clone());
        self.paused = false;
        self.status = format!("Playing {} · saves auto-sync to .srm", rom.name);
        Ok(())
    }

    fn stop_worker(&mut self) {
        self.worker = None;
        self.last_frame = None;
        self.active_rom_name = None;
        self.paused = false;
    }
}

fn key_code_label(code: KeyCode) -> Option<String> {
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

pub fn canonical_gameboy_root() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join(".config/mitsuro/gameboy-color"))
        .unwrap_or_else(|| mitsuro_core::paths::config_dir().join("gameboy-color"))
}

/// Fast summary for the Plugin Launcher row (`gambatte · 1 ROM`).
pub fn launcher_summary() -> String {
    let core = discover_gameboy_core()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .map(|name| name.trim_end_matches("_libretro.so").to_owned())
        .unwrap_or_else(|| "no core".to_owned());
    let roms = discover_gameboy_roms().len();
    let rom_word = if roms == 1 { "ROM" } else { "ROMs" };
    format!("{core} · {roms} {rom_word}")
}

/// Search canonical Mitsuro, legacy compatibility, and system RetroArch/LibRetro core directories.
pub fn discover_gameboy_core() -> Option<PathBuf> {
    let mut dirs = vec![
        canonical_gameboy_root().join("cores"),
        mitsuro_core::paths::config_dir().join("retroarch/cores"),
    ];
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".config/krusty/gameboy-color/cores"));
        dirs.push(home.join(".krusty/retroarch/cores"));
        dirs.push(home.join(".config/retroarch/cores"));
        dirs.push(home.join(".local/share/retroarch/cores"));
    }
    dirs.push(PathBuf::from("/usr/lib/libretro"));
    dirs.push(PathBuf::from("/usr/lib64/libretro"));
    dirs.push(PathBuf::from("/usr/local/lib/libretro"));

    discover_gameboy_core_in(&dirs)
}

pub fn discover_gameboy_core_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        for filename in CORE_FILENAMES {
            let candidate = dir.join(filename);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Search canonical `~/.config/mitsuro/gameboy-color/roms`, legacy compatibility, and retroarch ROM dirs.
pub fn discover_gameboy_roms() -> Vec<DiscoveredRom> {
    let mut dirs = vec![
        canonical_gameboy_root().join("roms"),
        mitsuro_core::paths::config_dir().join("retroarch/roms"),
    ];
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".config/krusty/gameboy-color/roms"));
        dirs.push(home.join(".krusty/retroarch/roms"));
    }
    discover_gameboy_roms_in(&dirs)
}

pub fn discover_gameboy_roms_in(dirs: &[PathBuf]) -> Vec<DiscoveredRom> {
    let mut seen = std::collections::HashSet::new();
    let mut roms = Vec::new();
    for dir in dirs {
        collect_roms_from_dir(dir, &mut seen, &mut roms);
    }
    roms.sort_by_key(|rom| rom.name.to_ascii_lowercase());
    roms
}

fn collect_roms_from_dir(
    dir: &Path,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<DiscoveredRom>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let Some(ext) = ext else {
            continue;
        };
        if !ROM_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("ROM")
            .to_owned();
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(DiscoveredRom { name, path });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_gameboy_cores_and_roms_in_priority_order() {
        let dir = tempfile::tempdir().unwrap();
        let cores = dir.path().join("cores");
        let roms = dir.path().join("roms");
        std::fs::create_dir_all(&cores).unwrap();
        std::fs::create_dir_all(&roms).unwrap();

        std::fs::write(cores.join("gambatte_libretro.so"), b"fake").unwrap();
        std::fs::write(roms.join("Pokemon Yellow.gbc"), b"rom").unwrap();
        std::fs::write(roms.join("Tetris.gb"), b"rom").unwrap();
        std::fs::write(roms.join("README.txt"), b"ignore").unwrap();

        let core = discover_gameboy_core_in(&[cores]).expect("core");
        assert!(core.ends_with("gambatte_libretro.so"));

        let found_roms = discover_gameboy_roms_in(&[roms]);
        let names: Vec<&str> = found_roms.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["Pokemon Yellow", "Tetris"]);
    }
}
