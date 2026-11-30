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

mod artifact_server;
mod browser_stream;
mod client;
mod ghostty;
mod local_cdp;
mod prefs;
mod projection;
mod server;
mod sync_client;
mod terminal_host;
mod webview_host;

use std::sync::{Arc, OnceLock};

use mitsuro_ui::{
    view, ActiveSurface, FontPreset, InspectorTab, MitsuroCompositor, MitsuroUiState,
    SettingsSection, UiCommand,
};
use rune::{App, AppSpec, Key, KeyEvent, Tx};
use tokio::sync::mpsc::UnboundedSender;

static CMD_TX: OnceLock<UnboundedSender<UiCommand>> = OnceLock::new();

fn init_desktop_state() -> MitsuroUiState {
    let mut state = MitsuroUiState::new();
    if !is_static_scene_run() {
        let loaded = prefs::load_ui_prefs();
        prefs::apply_ui_prefs(&mut state, &loaded);
    }
    state
}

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
            s.select_context(None);
            s.emit(UiCommand::NewThreadInDirectory { directory });
            return true;
        }
        Key::Command('=') | Key::Command('+') => {
            s.adjust_zoom(1);
            return true;
        }
        Key::Command('-') => {
            s.adjust_zoom(-1);
            return true;
        }
        Key::Command('0') => {
            s.reset_zoom();
            return true;
        }
        Key::Escape => {
            if s.lightbox_image.is_some() {
                s.lightbox_image = None;
                return true;
            }
            if s.active_subagent.is_some() {
                s.close_subagent();
                return true;
            }
            if s.thread_context_menu.is_some() {
                s.thread_context_menu = None;
                return true;
            }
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
                s.cancel_active_stream();
                return true;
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
    if std::env::args().any(|arg| arg == "--webview-host") {
        webview_host::run_webview_host_process();
        return;
    }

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
                s.toggle_tool("call-1");
            }),
            ("rich-tools", |s| {
                *s = MitsuroUiState::demo(false);
                s.toggle_activity("t2");
                s.toggle_tool("call-1");
                s.toggle_tool("call-2");
            }),
            ("empty", |s| {
                *s = MitsuroUiState::demo(false);
                s.active_thread_id = None;
                s.turns.clear();
                s.tasks.clear();
                s.token_count = 0;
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
            ("ask-user", |s| *s = MitsuroUiState::demo_ask_user()),
            ("plan-confirm", |s| *s = MitsuroUiState::demo_plan_confirm()),
            ("recovery", |s| *s = MitsuroUiState::demo_recovery()),
            ("workbench-artifacts", |s| {
                *s = MitsuroUiState::demo(false);
                s.inspector_tab = InspectorTab::Artifacts;
            }),
            ("workbench-artifact-open", |s| {
                *s = MitsuroUiState::demo(false);
                if let Some(first) = s.all_artifacts().into_iter().next() {
                    s.open_artifact(first);
                }
                seed_demo_artifact_frame(s);
            }),
            ("workbench-artifact-report", |s| {
                *s = MitsuroUiState::demo(false);
                if let Some(rep) = s
                    .all_artifacts()
                    .into_iter()
                    .find(|a| a.id == "report-rep-1")
                {
                    s.open_artifact(rep);
                }
            }),
            ("workbench-terminal", |s| {
                *s = MitsuroUiState::demo(false);
                s.inspector_tab = InspectorTab::Terminal;
            }),
            ("workbench-preview", |s| {
                *s = MitsuroUiState::demo(false);
                s.inspector_tab = InspectorTab::Preview;
                seed_demo_browser_frame(s);
            }),
            ("workbench-tasks", |s| {
                *s = MitsuroUiState::demo(false);
                s.inspector_tab = InspectorTab::Tasks;
            }),
            ("light", |s| {
                *s = MitsuroUiState::demo(false);
                s.dark_override = Some(false);
            }),
            ("compact", |s| {
                *s = MitsuroUiState::demo(false);
                s.inspector.set_open(false);
            }),
            ("subagents", |s| {
                *s = MitsuroUiState::demo_subagents();
            }),
            ("subagents-expanded", |s| {
                *s = MitsuroUiState::demo_subagents();
                s.subagent_dock_expanded = true;
                s.subagent_archive_expanded = true;
                s.toggle_activity("t-curr");
            }),
        ],
        families: if static_scene {
            FontPreset::InterMono.families()
        } else {
            let loaded = prefs::load_ui_prefs();
            FontPreset::from_wire(&loaded.font_preset)
                .unwrap_or(FontPreset::InterMono)
                .families()
        },
        setup: Some(|s, waker| {
            s.init_image_cache(waker);
        }),
        on_key: Some(dispatch_global_key),
        poll: Some(|s, t, _| {
            if s.is_streaming {
                s.t = t;
                true
            } else {
                false
            }
        }),
        ..AppSpec::new("Mitsuro", (1400.0, 900.0), init_desktop_state, view)
    })
    .compositor(MitsuroCompositor::default());

    let handle = app.handle();
    let app = if static_scene {
        app
    } else {
        app.on_ready(move |_| {
            let h_init = handle.clone();
            handle.update(move |s, _| {
                let browser_surface = s.browser_surface.clone();
                let artifact_surface = s.artifact_preview_surface.clone();
                let image_cache = s.image_cache.clone();
                let loaded_prefs = prefs::load_ui_prefs();
                let tx =
                    client::spawn_worker(h_init, browser_surface.clone(), artifact_surface.clone());
                let _ = CMD_TX.set(tx.clone());
                let sink = Arc::new(move |cmd: UiCommand| {
                    let _ = tx.send(cmd);
                });
                let mut fresh = std::mem::take(s).with_command_sink(sink);
                prefs::apply_ui_prefs(&mut fresh, &loaded_prefs);
                fresh.browser_surface = browser_surface;
                fresh.artifact_preview_surface = artifact_surface;
                fresh.image_cache = image_cache;
                *s = fresh;
                s.emit(UiCommand::RefreshWorkspace);
            });
        })
    };

    app.run();
}

/// Deterministic BGRA frame for `--scene workbench-preview` demonstrating the embedded
/// in-pane Atlas Chromium `NativeSurface` without requiring a live Chromium process in CI.
fn seed_demo_browser_frame(s: &mut MitsuroUiState) {
    let w = 820u32;
    let h = 1120u32;
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    fill_rect(&mut bgra, w, h, 0, 0, w, h, [17, 14, 14, 255]); // #0e0e11
                                                               // Hero banner card with violet accent strip
    fill_rounded(&mut bgra, w, h, 36, 36, w - 72, 220, 20, [29, 23, 24, 255]);
    stroke_rect(&mut bgra, w, h, 36, 36, w - 72, 220, [52, 46, 54, 255]);
    fill_rounded(&mut bgra, w, h, 64, 68, 128, 28, 14, [82, 54, 62, 255]);
    fill_rounded(&mut bgra, w, h, 64, 114, 420, 32, 8, [230, 234, 237, 255]);
    fill_rounded(&mut bgra, w, h, 64, 160, 560, 16, 6, [156, 152, 160, 255]);
    fill_rounded(&mut bgra, w, h, 64, 188, 380, 16, 6, [130, 126, 134, 255]);
    // 2x2 interactive dashboard cards
    for (idx, accent) in [
        [255, 115, 157, 255],
        [97, 154, 184, 255],
        [134, 186, 106, 255],
        [255, 115, 157, 255],
    ]
    .iter()
    .enumerate()
    {
        let col = (idx % 2) as u32;
        let row = (idx / 2) as u32;
        let x = 36 + col * 384;
        let y = 286 + row * 194;
        fill_rounded(&mut bgra, w, h, x, y, 364, 174, 18, [29, 23, 24, 255]);
        stroke_rect(&mut bgra, w, h, x, y, 364, 174, [48, 44, 52, 255]);
        fill_rounded(
            &mut bgra,
            w,
            h,
            x + 22,
            y + 22,
            116,
            14,
            5,
            [140, 136, 144, 255],
        );
        fill_rounded(&mut bgra, w, h, x + 22, y + 54, 170, 36, 8, *accent);
        fill_rounded(
            &mut bgra,
            w,
            h,
            x + 22,
            y + 114,
            320,
            34,
            8,
            [38, 32, 34, 255],
        );
    }
    // Bottom live metrics bar chart card
    fill_rounded(&mut bgra, w, h, 36, 686, w - 72, 360, 18, [29, 23, 24, 255]);
    stroke_rect(&mut bgra, w, h, 36, 686, w - 72, 360, [48, 44, 52, 255]);
    fill_rounded(&mut bgra, w, h, 64, 714, 220, 20, 6, [224, 226, 230, 255]);
    let heights = [96u32, 148, 122, 198, 174, 226, 212, 184, 244, 206, 232, 168];
    for (i, bh) in heights.iter().enumerate() {
        let bx = 64 + (i as u32) * 58;
        let by = 1012 - bh;
        let col = if i % 3 == 0 {
            [97, 154, 184, 255]
        } else {
            [255, 115, 157, 255]
        };
        fill_rounded(&mut bgra, w, h, bx, by, 38, *bh, 8, col);
    }

    let _ = s.browser_surface.push_bytes(
        rune::native_surface::ByteFrame {
            width: w,
            height: h,
            format: rune::native_surface::Format::Bgra,
            color: rune::native_surface::ColorInfo::default(),
            planes: [bgra, Vec::new()],
        },
        1,
    );
    s.browser_has_frame = true;
    s.browser_connected = true;
    s.browser_has_control = true;
    s.browser_busy = false;
    s.browser_backend_label = "Atlas".to_string();
    s.browser_device_size = (w as f32, h as f32);
}

/// Deterministic BGRA frame for `--scene workbench-artifact-open` showing the live
/// rendered `Mitsuro Telemetry HUD` HTML artifact inside Rune's interactive `NativeSurface`.
fn seed_demo_artifact_frame(s: &mut MitsuroUiState) {
    let w = 960u32;
    let h = 1120u32;
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    fill_rect(&mut bgra, w, h, 0, 0, w, h, [17, 14, 14, 255]); // #0e0e11
                                                               // Title & status strip
    fill_rounded(&mut bgra, w, h, 42, 42, 340, 28, 7, [230, 234, 237, 255]);
    fill_rounded(&mut bgra, w, h, w - 168, 42, 126, 28, 14, [66, 48, 56, 255]);
    // Two primary KPI cards matching Mitsuro Telemetry HUD (120 Hz + libghostty-vt)
    for (idx, accent) in [[255, 115, 157, 255], [97, 154, 184, 255]]
        .iter()
        .enumerate()
    {
        let x = 42 + (idx as u32) * 448;
        fill_rounded(&mut bgra, w, h, x, 100, 428, 196, 18, [29, 23, 24, 255]);
        stroke_rect(&mut bgra, w, h, x, 100, 428, 196, [54, 48, 58, 255]);
        fill_rounded(
            &mut bgra,
            w,
            h,
            x + 28,
            130,
            160,
            16,
            5,
            [156, 152, 160, 255],
        );
        fill_rounded(&mut bgra, w, h, x + 28, 168, 210, 48, 10, *accent);
        fill_rounded(&mut bgra, w, h, x + 28, 238, 372, 28, 7, [40, 34, 36, 255]);
    }
    // Live Frame Pacing Waveform panel
    fill_rounded(&mut bgra, w, h, 42, 326, w - 84, 340, 18, [29, 23, 24, 255]);
    stroke_rect(&mut bgra, w, h, 42, 326, w - 84, 340, [54, 48, 58, 255]);
    fill_rounded(&mut bgra, w, h, 70, 356, 240, 18, 6, [215, 218, 222, 255]);
    let samples = [
        88u32, 92, 94, 90, 96, 104, 118, 112, 100, 96, 108, 128, 140, 134, 116, 104, 110, 122, 118,
        102, 98, 112, 126, 120,
    ];
    for (i, sh) in samples.iter().enumerate() {
        let bx = 70 + (i as u32) * 34;
        let by = 628 - sh;
        let bar_col = if *sh > 124 {
            [134, 186, 106, 255]
        } else {
            [255, 115, 157, 255]
        };
        fill_rounded(&mut bgra, w, h, bx, by, 22, *sh, 6, bar_col);
    }
    // Subsystem rows
    for row_idx in 0..3u32 {
        let y = 696 + row_idx * 116;
        fill_rounded(&mut bgra, w, h, 42, y, w - 84, 96, 16, [29, 23, 24, 255]);
        stroke_rect(&mut bgra, w, h, 42, y, w - 84, 96, [48, 44, 52, 255]);
        fill_rounded(
            &mut bgra,
            w,
            h,
            70,
            y + 36,
            24,
            24,
            12,
            [134, 186, 106, 255],
        );
        fill_rounded(
            &mut bgra,
            w,
            h,
            114,
            y + 26,
            260,
            18,
            5,
            [226, 228, 232, 255],
        );
        fill_rounded(
            &mut bgra,
            w,
            h,
            114,
            y + 54,
            420,
            14,
            4,
            [132, 128, 138, 255],
        );
        fill_rounded(
            &mut bgra,
            w,
            h,
            w - 166,
            y + 32,
            96,
            32,
            8,
            [46, 39, 44, 255],
        );
    }

    let _ = s.artifact_preview_surface.push_bytes(
        rune::native_surface::ByteFrame {
            width: w,
            height: h,
            format: rune::native_surface::Format::Bgra,
            color: rune::native_surface::ColorInfo::default(),
            planes: [bgra, Vec::new()],
        },
        1,
    );
    s.artifact_preview_has_frame = true;
    s.artifact_preview_loading = false;
    s.artifact_preview_device_size = (w as f32, h as f32);
}

fn fill_rect(buf: &mut [u8], fw: u32, fh: u32, x: u32, y: u32, w: u32, h: u32, bgra: [u8; 4]) {
    let x1 = (x + w).min(fw);
    let y1 = (y + h).min(fh);
    for py in y..y1 {
        let row_off = (py * fw) as usize;
        for px in x..x1 {
            let idx = (row_off + px as usize) * 4;
            buf[idx..idx + 4].copy_from_slice(&bgra);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded(
    buf: &mut [u8],
    fw: u32,
    fh: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    r: u32,
    bgra: [u8; 4],
) {
    let r = r.min(w / 2).min(h / 2) as i32;
    let x1 = (x + w).min(fw);
    let y1 = (y + h).min(fh);
    for py in y..y1 {
        let dy = if (py - y) < r as u32 {
            r - (py - y) as i32
        } else if (y + h - 1 - py) < r as u32 {
            r - (y + h - 1 - py) as i32
        } else {
            0
        };
        let row_off = (py * fw) as usize;
        for px in x..x1 {
            let dx = if (px - x) < r as u32 {
                r - (px - x) as i32
            } else if (x + w - 1 - px) < r as u32 {
                r - (x + w - 1 - px) as i32
            } else {
                0
            };
            if dx * dx + dy * dy <= r * r {
                let idx = (row_off + px as usize) * 4;
                buf[idx..idx + 4].copy_from_slice(&bgra);
            }
        }
    }
}

fn stroke_rect(buf: &mut [u8], fw: u32, fh: u32, x: u32, y: u32, w: u32, h: u32, bgra: [u8; 4]) {
    fill_rect(buf, fw, fh, x, y, w, 1, bgra);
    fill_rect(buf, fw, fh, x, y + h.saturating_sub(1), w, 1, bgra);
    fill_rect(buf, fw, fh, x, y, 1, h, bgra);
    fill_rect(buf, fw, fh, x + w.saturating_sub(1), y, 1, h, bgra);
}
