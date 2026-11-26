//! Mitsuro Native Rune Desktop Workspace (`mitsuro-desktop`).
//!
//! Launches instantly with Graphite Brass styling and WGSL Liquid Glass, then connects
//! to (or auto-starts) the local `mitsuro serve` daemon after the first paint (`on_ready`).
//!
//! Built-in headless & screenshot scenes (for visual inspection with `--snap out.png`):
//! - `mitsuro-desktop --scene demo --snap mitsuro-dark.png --scale 2`
//! - `mitsuro-desktop --scene models --snap mitsuro-models.png --scale 2`
//! - `mitsuro-desktop --scene settings --snap mitsuro-settings.png --scale 2`
//! - `mitsuro-desktop --scene streaming --snap mitsuro-pulse.png --scale 2`
//! - `mitsuro-desktop --scene light --snap mitsuro-light.png --scale 2 --theme light`

mod client;
mod server;

use std::sync::{Arc, OnceLock};

use mitsuro_ui::{
    ActiveSurface, MitsuroCompositor, MitsuroUiState, SettingsSection, UiCommand, view,
};
use rune::{App, AppSpec, Key, KeyEvent, Tx};
use tokio::sync::mpsc::UnboundedSender;

static CMD_TX: OnceLock<UnboundedSender<UiCommand>> = OnceLock::new();

fn dispatch_global_key(s: &mut MitsuroUiState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    match ev.key {
        Key::Command('b') => {
            s.sidebar.toggle();
            return true;
        }
        Key::Command('i') => {
            s.inspector.toggle();
            return true;
        }
        Key::Command(',') => {
            if s.active_surface == ActiveSurface::Settings {
                s.active_surface = ActiveSurface::Workspace;
            } else {
                s.open_settings(None);
            }
            return true;
        }
        Key::Command('m') => {
            s.active_surface = ActiveSurface::Workspace;
            s.thinking_picker_open = false;
            s.model_picker_open = !s.model_picker_open;
            return true;
        }
        Key::Command('n') => {
            let directory = s.active_directory.clone();
            s.active_surface = ActiveSurface::Workspace;
            s.active_thread_id = None;
            s.turns.clear();
            s.tasks.clear();
            s.queued_inputs.clear();
            s.pending_approval = None;
            s.emit(UiCommand::NewThreadInDirectory { directory });
            return true;
        }
        Key::Escape => {
            if s.folder_picker_open {
                s.folder_picker_open = false;
                return true;
            }
            if s.thinking_picker_open {
                s.thinking_picker_open = false;
                return true;
            }
            if s.model_picker_open {
                s.model_picker_open = false;
                return true;
            }
            if s.active_surface == ActiveSurface::Settings {
                s.active_surface = ActiveSurface::Workspace;
                return true;
            }
            if s.is_streaming {
                if let Some(sid) = s.active_thread_id.clone() {
                    s.emit(UiCommand::CancelStream { session_id: sid });
                    return true;
                }
            }
        }
        _ => {}
    }
    false
}

fn is_static_scene_run() -> bool {
    std::env::args().any(|arg| arg == "--scene" || arg == "--snap" || arg == "--video")
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let static_scene = is_static_scene_run();

    let app = App::new(AppSpec::<MitsuroUiState> {
        scenes: &[
            ("demo", |s| *s = MitsuroUiState::demo(false)),
            ("expanded", |s| {
                *s = MitsuroUiState::demo(false);
                s.toggle_activity("t2");
            }),
            ("empty", |s| {
                *s = MitsuroUiState::demo(false);
                s.active_thread_id = None;
                s.turns.clear();
            }),
            ("models", |s| {
                *s = MitsuroUiState::demo(false);
                s.model_picker_open = true;
            }),
            ("thinking", |s| {
                *s = MitsuroUiState::demo(false);
                s.thinking_picker_open = true;
            }),
            ("folder-picker", |s| {
                *s = MitsuroUiState::demo(false);
                s.folder_picker_open = true;
            }),
            ("settings", |s| {
                *s = MitsuroUiState::demo(false);
                s.active_surface = ActiveSurface::Settings;
                s.settings_section = SettingsSection::Appearance;
            }),
            ("settings-chat", |s| {
                *s = MitsuroUiState::demo(false);
                s.active_surface = ActiveSurface::Settings;
                s.settings_section = SettingsSection::Chat;
            }),
            ("settings-providers", |s| {
                *s = MitsuroUiState::demo(false);
                s.active_surface = ActiveSurface::Settings;
                s.settings_section = SettingsSection::Providers;
            }),
            ("streaming", |s| *s = MitsuroUiState::demo(true)),
            ("light", |s| {
                *s = MitsuroUiState::demo(false);
                s.dark_override = Some(false);
            }),
            ("compact", |s| {
                *s = MitsuroUiState::demo(false);
                s.inspector.set_open(false);
            }),
        ],
        on_key: Some(dispatch_global_key),
        poll: Some(|s, t, _| {
            if s.is_streaming {
                s.t = t;
                true
            } else {
                false
            }
        }),
        ..AppSpec::new("Mitsuro", (1400.0, 900.0), MitsuroUiState::new, view)
    })
    .compositor(MitsuroCompositor::default());

    let handle = app.handle();
    let app = if static_scene {
        app
    } else {
        app.on_ready(move |_| {
            let tx = client::spawn_worker(handle.clone());
            let _ = CMD_TX.set(tx.clone());
            let sink = Arc::new(move |cmd: UiCommand| {
                let _ = tx.send(cmd);
            });
            handle.update(move |s, _| {
                let fresh = std::mem::take(s).with_command_sink(sink);
                *s = fresh;
                s.emit(UiCommand::RefreshWorkspace);
            });
        })
    };

    app.run();
}
