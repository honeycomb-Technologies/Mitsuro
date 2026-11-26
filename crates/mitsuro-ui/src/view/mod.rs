//! Responsive Mitsuro workspace view built on Rune + `rune-kit` + WGSL Liquid Glass.
//!
//! Layout structure mirrors Mitsuro's iOS/Expo design language:
//! - Clean top bar: Project badge + Chat/Code mode island + Thread title + Settings & Inspector toggles
//! - Roomy Projects & Threads sidebar with FTS5 search, project creation, and Settings footer
//! - Floating WGSL Liquid Glass message bar owning Model selection, Thinking effort, Fast mode,
//!   Build/Plan work mode, and Supervised/YOLO permission mode
//! - Dedicated full Settings surface (`Ctrl+,`) for Appearance, Scale, Server, Providers, Skills,
//!   Memory, and MCP servers.

mod composer;
mod inspector;
mod settings;
mod sidebar;

use rune::{Color, Cx, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    Markdown, Spinner, SplitView, Toolbar,
};

use crate::brand::{
    ICON_CHAT, ICON_CODE, ICON_SETTINGS, ICON_TASKS, MITSURO_HEX_MARK,
};
use crate::liquid_glass::ambient_brand_glow;
use crate::state::{
    ActiveSurface, ChatTurn, MitsuroUiState, SessionSurfaceUi, ToolCallStatus, ToolCallView,
    TurnRole, UiCommand,
};
use crate::tokens::{MitsuroTokens, kit_scaled};

/// Breakpoint below which the desktop `SplitView` collapses to a mobile-ready
/// single-column workspace with a floating drawer.
pub const COMPACT_BREAKPOINT: f32 = 820.0;

/// Floating two-tier Liquid Glass composer clearance at bottom of transcript scroll view.
const COMPOSER_CLEARANCE: f32 = 176.0;

/// Root Mitsuro view function (`AppSpec::new(..., view)`).
pub fn view(s: &MitsuroUiState, cx: &mut Cx<MitsuroUiState>) -> El {
    let dark = s.dark_override.unwrap_or_else(|| cx.system_dark());
    let k = kit_scaled(dark, s.ui_scale);
    let m = MitsuroTokens::for_appearance(dark);
    let compact = cx
        .layout_size("mitsuro-root")
        .is_some_and(|[w, _]| w > 0.0 && w < COMPACT_BREAKPOINT);

    cx.foreground(m.foreground);
    cx.focus_ring(1.5, 1.0, m.pulse);

    let main_pane = match s.active_surface {
        ActiveSurface::Workspace => build_workspace_pane(s, k, m, compact),
        ActiveSurface::Settings => settings::build_settings_surface(s, k, m, compact),
    };

    let root_content = if compact {
        let mut stack = el()
            .key("compact-shell")
            .w_full()
            .h_full()
            .fill(m.background)
            .child(
                col()
                    .w_full()
                    .h_full()
                    .child(build_toolbar(s, k, m, true).build(k))
                    .child(el().w_full().grow(1.0).min_h(0.0).child(main_pane)),
            );

        if s.compact_drawer_open {
            let scrim = el()
                .key("drawer-scrim")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(Color::BLACK.alpha(0.45))
                .hit()
                .on_press(|s: &mut MitsuroUiState| s.compact_drawer_open = false);
            let drawer = el()
                .key("compact-drawer")
                .pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(300.0)
                .fill(m.surface)
                .border(1.0, m.border)
                .child(sidebar::build_sidebar(s, k, m));
            stack = stack.child(scrim).child(drawer);
        }
        stack
    } else {
        SplitView::new(main_pane)
            .sidebar(
                &s.sidebar,
                |s: &mut MitsuroUiState| &mut s.sidebar,
                sidebar::build_sidebar(s, k, m),
            )
            .inspector(
                &s.inspector,
                |s: &mut MitsuroUiState| &mut s.inspector,
                inspector::build_inspector(s, k, m),
            )
            .toolbar(build_toolbar(s, k, m, false))
            .titlebar_inset(cx.titlebar_inset())
            .reduced_motion(cx.is_reduced_motion())
            .build(k)
    };

    el().key("mitsuro-root")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(root_content)
}

fn build_toolbar(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens, compact: bool) -> Toolbar {
    let active_title = if s.active_surface == ActiveSurface::Settings {
        "Settings".to_string()
    } else {
        s.active_thread_id
            .as_deref()
            .and_then(|id| s.threads.iter().find(|t| t.id == id))
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "New Thread".to_string())
    };

    let project_name = s
        .selected_project_id
        .as_deref()
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "All Projects".to_string());

    let mut tb = Toolbar::new();
    if compact {
        tb = tb
            .leading(
                IconButton::new(&rune_kit::shell::SIDEBAR)
                    .label("Toggle navigation")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Large)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.compact_drawer_open = !s.compact_drawer_open
                    })
                    .build(k)
                    .key("toolbar-nav-toggle"),
            )
            .leading(icon(&MITSURO_HEX_MARK, 18.0).color(m.brass))
            .title(active_title);
    } else {
        let mode_island = build_mode_island(s.session_surface, k, m);
        tb = tb
            .leading(
                row()
                    .key("toolbar-project")
                    .gap(8.0)
                    .center_y()
                    .child(icon(&MITSURO_HEX_MARK, 18.0).color(m.brass))
                    .child(
                        Badge::new(project_name)
                            .variant(BadgeVariant::Neutral)
                            .build(k),
                    )
                    .child(mode_island),
            )
            .title(active_title);
    }

    let settings_open = s.active_surface == ActiveSurface::Settings;
    tb = tb.trailing(
        IconButton::new(&ICON_SETTINGS)
            .label("Settings")
            .variant(if settings_open {
                IconButtonVariant::Neutral
            } else {
                IconButtonVariant::Ghost
            })
            .control_size(ControlSize::Large)
            .on_press(|s: &mut MitsuroUiState| {
                if s.active_surface == ActiveSurface::Settings {
                    s.active_surface = ActiveSurface::Workspace;
                } else {
                    s.open_settings(None);
                }
            })
            .build(k)
            .key("toolbar-settings-btn"),
    );

    if !compact {
        tb = tb.trailing(
            IconButton::new(&ICON_TASKS)
                .label("Toggle tasks, schedules, and git inspector")
                .variant(if s.inspector.is_open() {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::Ghost
                })
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| s.inspector.toggle())
                .build(k)
                .key("toolbar-inspector-toggle"),
        );
    }

    tb
}

fn build_mode_island(active: SessionSurfaceUi, k: &Kit, m: MitsuroTokens) -> El {
    let pill = |surface: SessionSurfaceUi, glyph: &'static rune::Icon| {
        let selected = active == surface;
        row()
            .key(format!("mode-island-{}", surface.label()))
            .role("button")
            .label(format!("Switch to {}", surface.label()))
            .h(28.0)
            .px(10.0)
            .radius(9.0)
            .gap(5.0)
            .center_y()
            .fill(if selected {
                m.accent_surface
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.0,
                if selected {
                    m.pulse.alpha(0.40)
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover(k.c.hover)
            .hit()
            .on_press(move |s: &mut MitsuroUiState| {
                s.active_surface = ActiveSurface::Workspace;
                s.session_surface = surface;
                s.emit(UiCommand::SetSessionSurface { surface });
            })
            .child(icon(glyph, 14.0).color(if selected {
                m.pulse
            } else {
                m.muted_foreground
            }))
            .child(
                text(surface.label())
                    .font(k.ty.text_small_medium)
                    .color(if selected {
                        m.foreground
                    } else {
                        m.muted_foreground
                    }),
            )
    };

    row()
        .key("toolbar-mode-island")
        .p_xy(3.0, 3.0)
        .radius(12.0)
        .fill(m.surface_elevated)
        .border(1.0, m.border)
        .gap(2.0)
        .center_y()
        .child(pill(SessionSurfaceUi::Chat, &ICON_CHAT))
        .child(pill(SessionSurfaceUi::Code, &ICON_CODE))
}

trait PadExt {
    fn p_xy(self, x: f32, y: f32) -> Self;
}

impl PadExt for El {
    fn p_xy(self, x: f32, y: f32) -> Self {
        self.px(x).py(y)
    }
}

fn build_workspace_pane(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    compact: bool,
) -> El {
    let side_pad = if compact { 16.0 } else { 32.0 };

    let transcript_body = if s.turns.is_empty() {
        build_empty_hero(k, m)
    } else {
        let mut list = col()
            .key("transcript-turns")
            .w_full()
            .max_w(860.0)
            .pt(24.0)
            .pb(COMPOSER_CLEARANCE)
            .px(side_pad)
            .gap(18.0);

        for turn in &s.turns {
            list = list.child(build_turn_card(turn, k, m));
        }

        if !s.queued_inputs.is_empty() {
            let mut queue_row = col().key("queued-inputs").w_full().gap(8.0);
            queue_row = queue_row.child(
                text(format!("Queued follow-ups ({})", s.queued_inputs.len()))
                    .font(k.ty.text_small_medium)
                    .color(m.thinking),
            );
            for item in &s.queued_inputs {
                let preview = item
                    .content
                    .as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| item.content.to_string());
                queue_row = queue_row.child(
                    row()
                        .key(format!("queue-{}", item.id))
                        .w_full()
                        .px(14.0)
                        .py(10.0)
                        .radius(14.0)
                        .fill(m.thinking_bg)
                        .border(1.0, m.glass_border)
                        .child(text(preview).font(k.ty.ui).color(m.foreground).wrap()),
                );
            }
            list = list.child(queue_row);
        }

        col()
            .key("transcript-scroll")
            .w_full()
            .h_full()
            .items_center()
            .scroll(ScrollSpec { stick_bottom: true })
            .child(list)
    };

    let floating_dock = composer::build_composer_dock(s, k, m, compact, side_pad);

    el().key("main-workspace")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(transcript_body)
        .child(floating_dock)
}

fn build_empty_hero(k: &Kit, m: MitsuroTokens) -> El {
    let starters = [
        ("Review git diff", "Review my current git diff and flag risks"),
        ("Check build health", "Run workspace diagnostics and summarize issues"),
        ("Search memory", "Recall recent architecture notes across threads"),
    ];

    let mut chips = row().key("starter-chips").gap(10.0).flex_wrap().center();
    for (label, prompt) in starters {
        let prompt_str = prompt.to_string();
        chips = chips.child(
            Button::new(label)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Large)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.composer.text = prompt_str.clone();
                    s.submit_composer();
                })
                .build(k)
                .key(format!("chip-{label}")),
        );
    }

    let badge = el()
        .key("hero-mark-wrap")
        .size(76.0, 76.0)
        .center()
        .child(ambient_brand_glow("hero-glow", 0.55))
        .child(
            el().size(66.0, 66.0)
                .radius(20.0)
                .fill(m.surface_elevated)
                .border(1.0, m.glass_border_light)
                .center()
                .child(icon(&MITSURO_HEX_MARK, 36.0).color(m.pulse)),
        );

    col()
        .key("empty-hero")
        .w_full()
        .h_full()
        .pb(COMPOSER_CLEARANCE)
        .px(28.0)
        .center()
        .gap(16.0)
        .child(badge)
        .child(
            text("Mitsuro")
                .font(TextStyle::new(26.0, 640.0))
                .color(m.foreground),
        )
        .child(
            text("Personal system-wide coding agent — server-backed projects, threads, memory, and skills.")
                .font(k.ty.body)
                .color(m.muted_foreground)
                .wrap(),
        )
        .child(chips)
}

fn build_turn_card(turn: &ChatTurn, k: &Kit, m: MitsuroTokens) -> El {
    match turn.role {
        TurnRole::User => row()
            .key(format!("turn-{}", turn.id))
            .w_full()
            .justify_end()
            .child(
                col()
                    .max_w(660.0)
                    .shrink()
                    .min_w(0.0)
                    .px(18.0)
                    .py(13.0)
                    .radius(18.0)
                    .fill(m.user_bubble_bg)
                    .border(1.0, m.glass_border)
                    .child(
                        text(turn.markdown.clone())
                            .font(k.ty.body)
                            .color(m.foreground)
                            .wrap()
                            .selectable(true),
                    ),
            ),
        TurnRole::Assistant => {
            let mut body = col()
                .key(format!("turn-{}", turn.id))
                .w_full()
                .px(20.0)
                .py(16.0)
                .radius(18.0)
                .fill(m.assistant_card_bg)
                .border(1.0, m.border)
                .gap(12.0);

            if let Some(ref thinking) = turn.thinking {
                if !thinking.trim().is_empty() {
                    body = body.child(
                        col()
                            .key(format!("thinking-{}", turn.id))
                            .w_full()
                            .px(14.0)
                            .py(10.0)
                            .radius(12.0)
                            .fill(m.thinking_bg)
                            .gap(5.0)
                            .child(
                                text("Thinking")
                                    .font(k.ty.text_small_medium)
                                    .color(m.thinking),
                            )
                            .child(
                                text(thinking.clone())
                                    .font(k.ty.ui)
                                    .color(m.muted_foreground)
                                    .wrap(),
                            ),
                    );
                }
            }

            if !turn.tools.is_empty() {
                let mut tool_list = col().key(format!("tools-{}", turn.id)).w_full().gap(8.0);
                for tool in &turn.tools {
                    tool_list = tool_list.child(build_tool_pill(tool, k, m));
                }
                body = body.child(tool_list);
            }

            if !turn.markdown.is_empty() {
                let md = Markdown::new(turn.markdown.clone())
                    .streaming(turn.is_streaming)
                    .selectable(true)
                    .build(k)
                    .key(format!("md-{}", turn.id));
                body = body.child(md);
            } else if turn.is_streaming {
                body = body.child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(Spinner::new().size(16.0).color(m.pulse).build(k))
                        .child(
                            text("Thinking…")
                                .font(k.ty.ui)
                                .color(m.muted_foreground),
                        ),
                );
            }

            body
        }
    }
}

fn build_tool_pill(tool: &ToolCallView, k: &Kit, m: MitsuroTokens) -> El {
    let (status_badge, accent_color) = match tool.status {
        ToolCallStatus::Running => (BadgeVariant::Accent, m.pulse),
        ToolCallStatus::Completed => (BadgeVariant::Subtle, m.success),
        ToolCallStatus::Failed => (BadgeVariant::Neutral, m.error),
    };
    let status_label = match tool.status {
        ToolCallStatus::Running => "running",
        ToolCallStatus::Completed => "done",
        ToolCallStatus::Failed => "failed",
    };

    row()
        .key(format!("tool-{}", tool.id))
        .w_full()
        .px(13.0)
        .py(9.0)
        .radius(12.0)
        .fill(m.surface)
        .border(1.0, m.border)
        .gap(10.0)
        .center_y()
        .child(el().size(7.0, 7.0).radius(4.0).fill(accent_color))
        .child(text(tool.name.clone()).font(k.ty.mono).color(m.foreground))
        .child(
            text(tool.summary.clone())
                .font(k.ty.text_small)
                .color(m.muted_foreground)
                .truncate()
                .grow(1.0),
        )
        .child(Badge::new(status_label).variant(status_badge).build(k))
}

#[cfg(test)]
mod tests {
    use rune::render::{KIND_BACKDROP_BLUR, KIND_EFFECT};
    use rune::{Env, Runtime};

    use super::*;
    use crate::state::{PermissionModeUi, SettingsSection, ThinkingLevelUi, WorkModeUi};
    use crate::tokens::UiScale;

    #[test]
    fn message_bar_hosts_model_picker_thinking_work_and_permission_controls() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt.frame(0.0);

        let effect_count = rt
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_EFFECT)
            .count();
        let blur_count = rt
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_BACKDROP_BLUR)
            .count();
        assert!(effect_count >= 1);
        assert!(blur_count >= 1);

        // Open Model Picker right from the Liquid Glass message bar.
        let (mx, my) = rt.find("composer-model-btn").expect("model picker in message bar");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        // Advance past entrance spring so the Liquid Glass popover settles in-viewport.
        rt.frame(0.016);
        rt.frame(0.6);
        assert!(rt.state.model_picker_open);
        assert!(rt.find("model-picker-popover").is_some());

        // Select GPT-5.4 from the Liquid Glass popover.
        let (ox, oy) = rt.find("model-opt-openai-gpt-5.4").expect("gpt-5.4 option");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.62);
        assert_eq!(rt.state.active_model.as_deref(), Some("gpt-5.4"));
        assert!(!rt.state.model_picker_open);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::SelectModel { model_id, .. }) if model_id == "gpt-5.4"
        ));

        // Toggle Permission mode right inside the message bar.
        let (px, py) = rt
            .find("composer-permission-btn")
            .expect("permission control in message bar");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(0.64);
        assert_eq!(rt.state.permission_mode, PermissionModeUi::Autonomous);

        // Toggle Work Mode right inside the message bar.
        let (wx, wy) = rt
            .find("composer-work-mode-btn")
            .expect("work mode control in message bar");
        rt.pointer_down(wx, wy);
        rt.pointer_up(wx, wy);
        rt.frame(0.66);
        assert_eq!(rt.state.work_mode, WorkModeUi::Plan);

        // Cycle Thinking level inside the message bar.
        let prev_think = rt.state.thinking_level;
        let (tx, ty) = rt
            .find("composer-thinking-btn")
            .expect("thinking control in message bar");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.68);
        assert_ne!(rt.state.thinking_level, prev_think);
        assert_eq!(rt.state.thinking_level, ThinkingLevelUi::Off);
    }

    #[test]
    fn settings_opens_and_switches_scale_and_providers() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt.frame(0.0);

        let (sx, sy) = rt
            .find("toolbar-settings-btn")
            .expect("settings button in toolbar");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.active_surface, ActiveSurface::Settings);
        assert!(rt.find("settings-surface").is_some());

        // Switch UI scale to Large inside Appearance settings.
        let (lx, ly) = rt.find("settings-scale-Large").expect("Large scale button");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(2.0 / 60.0);
        assert_eq!(rt.state.ui_scale, UiScale::Large);

        // Navigate to Providers tab.
        let (px, py) = rt.find("settings-tab-Providers").expect("Providers tab");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(3.0 / 60.0);
        assert_eq!(rt.state.settings_section, SettingsSection::Providers);
        assert!(rt.find("provider-card-anthropic").is_some());
    }

    #[test]
    fn streaming_state_mounts_violet_pulse_beam_effect() {
        let idle = MitsuroUiState::demo(false);
        let mut rt_idle = Runtime::new(idle, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt_idle.frame(0.0);
        let idle_fx = rt_idle
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_EFFECT)
            .count();

        let streaming = MitsuroUiState::demo(true);
        let mut rt_stream = Runtime::new(streaming, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt_stream.frame(0.0);
        let stream_fx = rt_stream
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_EFFECT)
            .count();

        assert!(
            stream_fx > idle_fx,
            "streaming must mount the animated Violet Pulse beam effect slot"
        );
    }

    #[test]
    fn compact_viewport_switches_to_mobile_drawer_layout() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (420.0, 840.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        assert!(
            rt.find("toolbar-nav-toggle").is_some(),
            "compact viewport (< 820 pt) must show mobile navigation drawer button"
        );
    }
}
