//! Responsive Mitsuro workspace view built on Rune + `rune-kit` + WGSL Liquid Glass.
//!
//! Design language blends T3 Code's clean, calm desktop discipline with Mitsuro's
//! Graphite Brass + Violet Motion identity and WGSL Liquid Glass optics:
//! - Full-window dedicated Settings surface (`Ctrl+,` or sidebar footer — single entry point)
//! - Clean workspace toolbar (project badge + Chat/Code island, thread title, inspector toggle)
//! - Cardless editorial assistant replies rendered directly on the dark canvas
//! - Antigravity / Amp / T3-style compact expandable tool & thinking accordions
//! - Floating two-tier WGSL Liquid Glass message bar owning Model, Thinking, Fast, Build/Plan,
//!   and Supervised/YOLO controls.

mod composer;
mod inspector;
mod settings;
mod sidebar;

use rune::{Color, Cx, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Markdown, Spinner,
    SplitView, Toolbar,
};

use crate::brand::{ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_FOLDER, ICON_TASKS};
use crate::state::{
    ActiveSurface, ChatTurn, MitsuroUiState, ToolCallStatus, ToolCallView, ToolVisibilityMode,
    TurnRole,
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

    // Settings takes over the full window in a clean 2-column T3/Linear layout
    // (no double sidebars, no squeezed middle column, no right inspector clutter).
    let root_content = if s.active_surface == ActiveSurface::Settings {
        settings::build_settings_surface(s, k, m, compact)
    } else {
        let workspace_pane = build_workspace_pane(s, k, m, compact);
        if compact {
            let mut stack = el()
                .key("compact-shell")
                .w_full()
                .h_full()
                .fill(m.background)
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .child(build_toolbar(s, k, true).build(k))
                        .child(el().w_full().grow(1.0).min_h(0.0).child(workspace_pane)),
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
            SplitView::new(workspace_pane)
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
                .toolbar(build_toolbar(s, k, false))
                .titlebar_inset(cx.titlebar_inset())
                .reduced_motion(cx.is_reduced_motion())
                .build(k)
        }
    };

    el().key("mitsuro-root")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(root_content)
}

fn build_toolbar(s: &MitsuroUiState, k: &Kit, compact: bool) -> Toolbar {
    let active_title = s
        .active_thread_id
        .as_deref()
        .and_then(|id| s.threads.iter().find(|t| t.id == id))
        .map(|t| t.title.clone())
        .unwrap_or_else(|| "New Thread".to_string());

    let folder_name = s.active_folder_label();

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
            .title(active_title);
    } else {
        tb = tb
            .leading(
                row()
                    .key("toolbar-folder-btn")
                    .role("button")
                    .label(format!("Working folder: {folder_name}"))
                    .h(28.0)
                    .px(10.0)
                    .radius(9.0)
                    .gap(6.0)
                    .center_y()
                    .fill(k.c.layer_02)
                    .border(1.0, k.c.border_base)
                    .hover(k.c.hover)
                    .hit()
                    .on_press(|s: &mut MitsuroUiState| {
                        s.folder_picker_open = !s.folder_picker_open;
                        if !s.sidebar.is_open() {
                            s.sidebar.set_open(true);
                        }
                        if s.folder_picker_open {
                            let start = s.active_directory.clone();
                            s.emit(crate::state::UiCommand::BrowseDirectory { path: start });
                        }
                    })
                    .child(icon(&ICON_FOLDER, 13.0).color(k.c.icon_muted))
                    .child(
                        text(folder_name)
                            .font(k.ty.text_small_medium)
                            .color(k.c.text_base),
                    )
                    .child(icon(&ICON_CHEVRON_DOWN, 11.0).color(k.c.icon_muted)),
            )
            .title(active_title);
    }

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

fn build_workspace_pane(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    compact: bool,
) -> El {
    let side_pad = if compact { 16.0 } else { 36.0 };

    let transcript_body = if s.turns.is_empty() {
        build_empty_hero(s, k, m)
    } else {
        let mut list = col()
            .key("transcript-turns")
            .w_full()
            .max_w(840.0)
            .pt(28.0)
            .pb(COMPOSER_CLEARANCE)
            .px(side_pad)
            .gap(26.0);

        for turn in &s.turns {
            list = list.child(build_turn_row(turn, s, k, m));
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
                        .radius(12.0)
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

/// Quiet, understated T3 Code / Amp empty-thread surface — no giant boxed logo.
fn build_empty_hero(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let starters = [
        ("Review git diff", "Review my current git diff and flag risks"),
        ("Check build health", "Run workspace diagnostics and summarize issues"),
        ("Search memory", "Recall recent architecture notes across threads"),
    ];

    let mut chips = row().key("starter-chips").gap(8.0).flex_wrap().center();
    for (label, prompt) in starters {
        let prompt_str = prompt.to_string();
        chips = chips.child(
            Button::new(label)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.composer.text = prompt_str.clone();
                    s.submit_composer();
                })
                .build(k)
                .key(format!("chip-{label}")),
        );
    }

    let context_line = match (
        s.active_directory
            .as_deref()
            .map(crate::state::folder_basename),
        s.git.branch.as_deref(),
    ) {
        (Some(proj), Some(branch)) => format!("{proj}  ·  {branch}"),
        (Some(proj), None) => proj,
        (None, Some(branch)) => format!("Workspace  ·  {branch}"),
        (None, None) => "Ready for your next prompt".to_string(),
    };

    col()
        .key("empty-hero")
        .w_full()
        .h_full()
        .pb(COMPOSER_CLEARANCE)
        .px(28.0)
        .center()
        .gap(14.0)
        .child(
            text("What are we building?")
                .font(TextStyle::new(26.0, 600.0))
                .color(m.foreground),
        )
        .child(
            text(context_line)
                .font(k.ty.ui)
                .color(m.muted_foreground),
        )
        .child(el().h(6.0))
        .child(chips)
}

/// Editorial transcript row:
/// - User turns render as compact right-aligned mineral-violet pills.
/// - Assistant turns render cardless directly on the canvas with an Antigravity/Amp/T3
///   expandable tool & thinking accordion above the Markdown prose.
fn build_turn_row(turn: &ChatTurn, s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    match turn.role {
        TurnRole::User => row()
            .key(format!("turn-{}", turn.id))
            .w_full()
            .justify_end()
            .child(
                col()
                    .max_w(640.0)
                    .shrink()
                    .min_w(0.0)
                    .px(16.0)
                    .py(11.0)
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
                .gap(10.0);

            if let Some(accordion) = build_activity_accordion(turn, s, k, m) {
                body = body.child(accordion);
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
                        .gap(8.0)
                        .center_y()
                        .child(Spinner::new().size(15.0).color(m.pulse).build(k))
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

/// Compact Antigravity / Amp / T3-style expandable disclosure for thinking + tool calls.
fn build_activity_accordion(
    turn: &ChatTurn,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
) -> Option<El> {
    let zen = s.tool_visibility == ToolVisibilityMode::Zen;
    let thinking_text = turn
        .thinking
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty() && !zen);

    let visible_tools: Vec<&ToolCallView> = turn
        .tools
        .iter()
        .filter(|t| !zen || t.status != ToolCallStatus::Completed)
        .collect();

    if thinking_text.is_none() && visible_tools.is_empty() {
        return None;
    }

    let expanded = s.is_activity_expanded(&turn.id);
    let running_tools: Vec<&ToolCallView> = visible_tools
        .iter()
        .copied()
        .filter(|t| t.status == ToolCallStatus::Running)
        .collect();
    let has_failed = visible_tools
        .iter()
        .any(|t| t.status == ToolCallStatus::Failed);

    let summary_text = if let Some(first_running) = running_tools.first() {
        if running_tools.len() == 1 {
            format!("Running {}…", first_running.name)
        } else {
            format!(
                "Running {} (+{} more)…",
                first_running.name,
                running_tools.len() - 1
            )
        }
    } else {
        let mut parts: Vec<String> = Vec::new();
        if thinking_text.is_some() {
            parts.push("Thought".to_string());
        }
        if !visible_tools.is_empty() {
            let names: Vec<&str> = visible_tools.iter().take(3).map(|t| t.name.as_str()).collect();
            let more = visible_tools.len().saturating_sub(3);
            let name_list = if more > 0 {
                format!("{}, +{more}", names.join(", "))
            } else {
                names.join(", ")
            };
            let noun = if visible_tools.len() == 1 {
                "tool"
            } else {
                "tools"
            };
            parts.push(format!("Used {} {noun} ({name_list})", visible_tools.len()));
        }
        parts.join(" · ")
    };

    let turn_id = turn.id.clone();
    let mut header = row()
        .key(format!("activity-toggle-{}", turn.id))
        .role("button")
        .label(format!("Toggle tool activity: {summary_text}"))
        .h(28.0)
        .px(8.0)
        .radius(8.0)
        .gap(7.0)
        .center_y()
        .hover(k.c.hover)
        .hit()
        .on_press(move |s: &mut MitsuroUiState| {
            s.toggle_activity(&turn_id);
        })
        .child(
            icon(
                if expanded {
                    &ICON_CHEVRON_DOWN
                } else {
                    &ICON_CHEVRON_RIGHT
                },
                13.0,
            )
            .color(m.muted_foreground),
        );

    if !running_tools.is_empty() {
        header = header.child(Spinner::new().size(13.0).color(m.pulse).build(k));
    } else {
        let dot_color = if has_failed { m.error } else { m.success };
        header = header.child(el().size(6.0, 6.0).radius(3.0).fill(dot_color));
    }

    header = header.child(
        text(summary_text)
            .font(k.ty.text_small_medium)
            .color(if !running_tools.is_empty() {
                m.foreground
            } else {
                m.muted_foreground
            }),
    );

    let mut wrap = col()
        .key(format!("activity-accordion-{}", turn.id))
        .w_full()
        .items_start()
        .gap(6.0)
        .child(header);

    if expanded {
        let mut steps = col().grow(1.0).min_w(0.0).gap(8.0).py(2.0);

        if let Some(thought) = thinking_text {
            steps = steps.child(
                col()
                    .key(format!("thinking-{}", turn.id))
                    .w_full()
                    .gap(3.0)
                    .child(
                        text("Thinking")
                            .font(k.ty.small_medium)
                            .color(m.thinking),
                    )
                    .child(
                        text(thought.to_string())
                            .font(k.ty.text_small)
                            .color(m.muted_foreground)
                            .wrap(),
                    ),
            );
        }

        for tool in visible_tools {
            steps = steps.child(build_timeline_tool_row(tool, k, m));
        }

        let timeline = el()
            .key(format!("activity-timeline-{}", turn.id))
            .w_full()
            .child(
                el().pin(Some(13.0), Some(3.0), None, Some(3.0))
                    .w(1.5)
                    .radius(1.0)
                    .fill(m.glass_border_light),
            )
            .child(steps.w_full().pl(26.0));

        wrap = wrap.child(timeline);
    }

    Some(wrap)
}

fn build_timeline_tool_row(tool: &ToolCallView, k: &Kit, m: MitsuroTokens) -> El {
    let (dot_color, status_label, status_color) = match tool.status {
        ToolCallStatus::Running => (m.pulse, "running", m.pulse),
        ToolCallStatus::Completed => (m.success, "done", m.muted_foreground),
        ToolCallStatus::Failed => (m.error, "failed", m.error),
    };

    row()
        .key(format!("tool-{}", tool.id))
        .w_full()
        .py(2.0)
        .gap(9.0)
        .center_y()
        .child(el().size(6.0, 6.0).radius(3.0).fill(dot_color))
        .child(text(tool.name.clone()).font(k.ty.mono).color(m.foreground))
        .child(
            text(tool.summary.clone())
                .font(k.ty.text_small)
                .color(m.muted_foreground)
                .truncate()
                .grow(1.0),
        )
        .child(text(status_label).font(k.ty.small).color(status_color))
}

#[cfg(test)]
mod tests {
    use rune::render::{KIND_BACKDROP_BLUR, KIND_EFFECT};
    use rune::{Env, Runtime};

    use super::*;
    use crate::state::{PermissionModeUi, SettingsSection, ThinkingLevelUi, UiCommand, WorkModeUi};
    use crate::tokens::UiScale;

    #[test]
    fn message_bar_hosts_model_picker_thinking_work_and_permission_controls() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // No duplicate Settings gear button or Chat/Code toggle in the top toolbar.
        assert!(
            rt.find("toolbar-settings-btn").is_none(),
            "Settings must live in one place (sidebar footer), not duplicated in toolbar"
        );
        assert!(
            rt.find("toolbar-mode-island").is_none(),
            "Chat/Code toggle removed — workspace runs strictly in unified Code mode"
        );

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
        let (mx, my) = rt
            .find("composer-model-btn")
            .expect("model picker in message bar");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        // Advance past entrance spring so the Liquid Glass popover settles in-viewport.
        rt.frame(0.016);
        rt.frame(0.6);
        assert!(rt.state.model_picker_open);
        assert!(rt.find("model-picker-popover").is_some());
        // Unconfigured providers (Z.ai in demo) must not appear in model selection.
        assert!(rt.find("provider-filter-Z.ai").is_none());
        assert!(rt.find("model-opt-z_ai-glm-5.4").is_none());
        assert!(rt.find("provider-filter-Anthropic").is_some());
        assert!(rt.find("provider-filter-OpenAI").is_some());

        // Select GPT-6.2 Sol from the Liquid Glass popover.
        let (ox, oy) = rt
            .find("model-opt-openai-gpt-6.2-sol")
            .expect("gpt-6.2-sol option");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.62);
        assert_eq!(rt.state.active_model.as_deref(), Some("gpt-6.2-sol"));
        assert!(!rt.state.model_picker_open);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::SelectModel { model_id, .. }) if model_id == "gpt-6.2-sol"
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

        // Open Thinking Effort menu inside the message bar and pick XHigh.
        let prev_think = rt.state.thinking_level;
        let (tx, ty) = rt
            .find("composer-thinking-btn")
            .expect("thinking control in message bar");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.68);
        assert!(rt.state.thinking_picker_open);
        assert!(rt.find("thinking-picker-popover").is_some());

        let (xh_x, xh_y) = rt
            .find("thinking-opt-xhigh")
            .expect("xhigh option in thinking menu");
        rt.pointer_down(xh_x, xh_y);
        rt.pointer_up(xh_x, xh_y);
        rt.frame(0.70);
        assert!(!rt.state.thinking_picker_open);
        assert_ne!(rt.state.thinking_level, prev_think);
        assert_eq!(rt.state.thinking_level, ThinkingLevelUi::XHigh);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::SetThinkingLevel {
                level: ThinkingLevelUi::XHigh
            })
        ));
    }

    #[test]
    fn tool_activity_accordion_expands_and_collapses_on_click() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Compact by default: accordion toggle visible, expanded timeline hidden.
        let (ax, ay) = rt
            .find("activity-toggle-t2")
            .expect("compact activity accordion row on assistant turn");
        assert!(rt.find("activity-timeline-t2").is_none());

        // Click to expand accordion timeline.
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.is_activity_expanded("t2"));
        assert!(rt.find("activity-timeline-t2").is_some());
        assert!(rt.find("tool-call-1").is_some());

        // Click again to collapse.
        let (ax2, ay2) = rt.find("activity-toggle-t2").expect("accordion toggle");
        rt.pointer_down(ax2, ay2);
        rt.pointer_up(ax2, ay2);
        rt.frame(2.0 / 60.0);
        assert!(!rt.state.is_activity_expanded("t2"));
        assert!(rt.find("activity-timeline-t2").is_none());
    }

    #[test]
    fn settings_opens_full_window_without_double_sidebar_and_updates_preferences() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt.frame(0.0);

        let (sx, sy) = rt
            .find("sidebar-settings-btn")
            .expect("single Settings entry point in sidebar footer");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.active_surface, ActiveSurface::Settings);
        assert!(rt.find("settings-surface").is_some());
        // Full-window Settings replaces the workspace split view cleanly.
        assert!(rt.find("sidebar-brand").is_none());
        assert!(rt.find("inspector-rail").is_none());

        // Switch UI scale to Large inside Appearance settings.
        let (lx, ly) = rt.find("settings-scale-Large").expect("Large scale segment");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(2.0 / 60.0);
        assert_eq!(rt.state.ui_scale, UiScale::Large);

        // Navigate to Chat & Tools tab and switch ToolVisibilityMode to Expanded.
        let (cx, cy) = rt.find("settings-tab-Chat & Tools").expect("Chat & Tools tab");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(3.0 / 60.0);
        assert_eq!(rt.state.settings_section, SettingsSection::Chat);

        let (ex, ey) = rt.find("settings-tools-Expanded").expect("Expanded tool mode");
        rt.pointer_down(ex, ey);
        rt.pointer_up(ex, ey);
        rt.frame(4.0 / 60.0);
        assert_eq!(rt.state.tool_visibility, ToolVisibilityMode::Expanded);

        // Navigate to Providers tab.
        let (px, py) = rt.find("settings-tab-Providers").expect("Providers tab");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(5.0 / 60.0);
        assert_eq!(rt.state.settings_section, SettingsSection::Providers);
        assert!(rt.find("provider-row-anthropic").is_some());

        // Return cleanly to workspace.
        let (bx, by) = rt.find("settings-back-btn").expect("Back to workspace button");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(6.0 / 60.0);
        assert_eq!(rt.state.active_surface, ActiveSurface::Workspace);
        assert!(rt.find("sidebar-brand").is_some());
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

        // Stop stream button must cancel cleanly even when active_thread_id is None (brand-new turn).
        rt_stream.state.active_thread_id = None;
        rt_stream.frame(1.0 / 60.0);
        let (sx, sy) = rt_stream
            .find("composer-stop-btn")
            .expect("stop stream button during streaming");
        rt_stream.pointer_down(sx, sy);
        rt_stream.pointer_up(sx, sy);
        rt_stream.frame(2.0 / 60.0);
        assert!(!rt_stream.state.is_streaming);
        assert!(matches!(
            rt_stream.state.pending_commands.last(),
            Some(UiCommand::CancelStream { session_id: None })
        ));
    }

    #[test]
    fn sidebar_folder_expand_and_independent_thread_delete_work() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Mitsuro is expanded by default, Atom-Wallet is collapsed.
        assert!(rt.find("thread-thread-liquid-glass").is_some());
        assert!(rt.find("thread-thread-atom-audit").is_none());

        // Clicking Atom-Wallet expands it cleanly.
        let (fx, fy) = rt.find("folder-toggle-Atom-Wallet").expect("Atom-Wallet folder");
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("thread-thread-atom-audit").is_some());

        // Clicking delete button on a thread fires DeleteThread cleanly without being swallowed.
        let (dx, dy) = rt
            .find("delete-thread-thread-hermes-mem")
            .expect("delete thread button");
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(2.0 / 60.0);
        assert!(rt.state.threads.iter().all(|t| t.id != "thread-hermes-mem"));
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::DeleteThread { session_id }) if session_id == "thread-hermes-mem"
        ));

        // Clicking folder picker opens the live directory browser panel.
        let (bx, by) = rt.find("sidebar-open-folder-btn").expect("open folder btn");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(3.0 / 60.0);
        assert!(rt.state.folder_picker_open);
        assert!(rt.find("folder-picker-panel").is_some());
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
