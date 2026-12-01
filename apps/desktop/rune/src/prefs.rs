//! Local desktop UI preference persistence (`~/.mitsuro/desktop-prefs.json`).
//!
//! Keeps theme, screen-adaptive scale, keyboard zoom offset, typography preset,
//! Liquid Glass material, and tool visibility consistent across restarts.

use std::path::PathBuf;

use mitsuro_ui::{
    FollowUpMode, FontPreset, MitsuroUiState, ThinkingLevelUi, ToolVisibilityMode, UiScale,
};
use serde::{Deserialize, Serialize};

pub fn parse_thinking_level(raw: &str) -> Option<ThinkingLevelUi> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => Some(ThinkingLevelUi::Off),
        "low" => Some(ThinkingLevelUi::Low),
        "medium" | "med" => Some(ThinkingLevelUi::Medium),
        "high" => Some(ThinkingLevelUi::High),
        "xhigh" | "extra_high" => Some(ThinkingLevelUi::XHigh),
        "max" | "ultra" => Some(ThinkingLevelUi::Max),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopUiPrefs {
    pub dark_override: Option<bool>,
    pub ui_scale: String,
    pub font_preset: String,
    pub zoom_steps: i8,
    pub liquid_glass_enabled: bool,
    pub tool_visibility: String,
    pub follow_up_mode: String,
    pub thinking_level: Option<String>,
}

impl Default for DesktopUiPrefs {
    fn default() -> Self {
        Self {
            dark_override: None,
            ui_scale: UiScale::Auto.as_wire_str().to_string(),
            font_preset: FontPreset::InterMono.as_wire_str().to_string(),
            zoom_steps: 0,
            liquid_glass_enabled: false,
            tool_visibility: "compact".to_string(),
            follow_up_mode: "queue".to_string(),
            thinking_level: None,
        }
    }
}

fn prefs_path() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    Some(home.join(".mitsuro").join("desktop-prefs.json"))
}

pub fn load_ui_prefs() -> DesktopUiPrefs {
    let Some(path) = prefs_path() else {
        return DesktopUiPrefs::default();
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return DesktopUiPrefs::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn apply_ui_prefs(state: &mut MitsuroUiState, prefs: &DesktopUiPrefs) {
    state.dark_override = prefs.dark_override;
    state.ui_scale = UiScale::from_wire(&prefs.ui_scale).unwrap_or(UiScale::Auto);
    state.font_preset = FontPreset::from_wire(&prefs.font_preset).unwrap_or(FontPreset::InterMono);
    state.zoom_steps = prefs.zoom_steps.clamp(-4, 6);
    state.liquid_glass_enabled = prefs.liquid_glass_enabled;
    state.tool_visibility = match prefs.tool_visibility.trim().to_ascii_lowercase().as_str() {
        "expanded" => ToolVisibilityMode::Expanded,
        "zen" => ToolVisibilityMode::Zen,
        _ => ToolVisibilityMode::Compact,
    };
    state.follow_up_mode = match prefs.follow_up_mode.trim().to_ascii_lowercase().as_str() {
        "steer" => FollowUpMode::Steer,
        _ => FollowUpMode::Queue,
    };
    if let Some(level) = prefs.thinking_level.as_deref().and_then(parse_thinking_level) {
        state.thinking_level = level;
    }
}

pub fn snapshot_ui_prefs(state: &MitsuroUiState) -> DesktopUiPrefs {
    DesktopUiPrefs {
        dark_override: state.dark_override,
        ui_scale: state.ui_scale.as_wire_str().to_string(),
        font_preset: state.font_preset.as_wire_str().to_string(),
        zoom_steps: state.zoom_steps.clamp(-4, 6),
        liquid_glass_enabled: state.liquid_glass_enabled,
        tool_visibility: match state.tool_visibility {
            ToolVisibilityMode::Compact => "compact".to_string(),
            ToolVisibilityMode::Expanded => "expanded".to_string(),
            ToolVisibilityMode::Zen => "zen".to_string(),
        },
        follow_up_mode: match state.follow_up_mode {
            FollowUpMode::Queue => "queue".to_string(),
            FollowUpMode::Steer => "steer".to_string(),
        },
        thinking_level: Some(state.thinking_level.as_wire_str().to_string()),
    }
}

pub fn save_ui_prefs(prefs: &DesktopUiPrefs) {
    let Some(path) = prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(payload) = serde_json::to_string_pretty(prefs) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, payload).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}
