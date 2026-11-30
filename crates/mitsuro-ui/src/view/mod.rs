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

use rune::{
    col, el, icon, memo, row, spacer, text, Color, Cursor, Cx, Drag, El, GrowthSpec, Phase,
    ScrollSpec, TextStyle, Tx,
};
use rune_kit::{
    root, scrim, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Markdown,
    MarkdownStyle, Spinner,
};

use crate::artifacts::{extract_turn_artifacts, strip_xml_artifact_blocks, ArtifactKind};
use crate::brand::{
    ICON_AGENT, ICON_ARTIFACT, ICON_BACK, ICON_CHECK, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT,
    ICON_CLOSE, ICON_COMPRESS, ICON_COPY, ICON_DIFF, ICON_EDIT, ICON_EXTERNAL, ICON_EYE,
    ICON_FILE, ICON_GIT, ICON_GLOBE, ICON_LINK, ICON_PANEL_RIGHT, ICON_REFRESH, ICON_SEARCH,
    ICON_STOP, ICON_TERMINAL, ICON_TOOL,
};
use crate::liquid_glass::running_line_beam;
use crate::state::{
    ActiveSurface, ChatTurn, InspectorTab, LightboxImageView, MitsuroUiState, NoticeTone,
    PendingInteractionUi, SubagentInspectView, ToolCallStatus, ToolCallView, ToolFamily,
    ToolVisibilityMode, TurnRole, UiCommand,
};
use crate::tokens::{kit_for_factor, quantize_scale_bucket, LayoutMetrics, MitsuroTokens};
use crate::work_phase::{
    build_subagent_dock_model, build_work_phases, format_amp_tool_step, format_compact_tokens,
    strip_leading_thinking_heading, summarize_work_phase, ChildAgentStatus, WorkPhase,
    WorkPhaseStep,
};

/// Breakpoint below which the desktop `SplitView` collapses to a mobile-ready
/// single-column workspace with a floating drawer.
pub const COMPACT_BREAKPOINT: f32 = 820.0;

/// Floating two-tier Liquid Glass composer clearance at bottom of transcript scroll view.
const COMPOSER_CLEARANCE: f32 = 176.0;

/// Root Mitsuro view function (`AppSpec::new(..., view)`).
pub fn view(s: &MitsuroUiState, cx: &mut Cx<MitsuroUiState>) -> El {
    let dark = s.dark_override.unwrap_or_else(|| cx.system_dark());
    let viewport_w = cx
        .layout_size("mitsuro-root")
        .map(|[w, _]| w)
        .filter(|&w| w > 0.0)
        .unwrap_or(1400.0);
    let effective_scale = s.ui_scale.effective_factor(viewport_w, s.zoom_steps);
    let k = kit_for_factor(dark, effective_scale);
    let m = MitsuroTokens::for_appearance(dark);
    let metrics = LayoutMetrics::for_viewport(viewport_w, effective_scale, k);
    let compact = metrics.compact;

    cx.foreground(m.foreground);
    cx.focus_ring(1.5, 1.0, m.pulse);

    let mut overlays: Vec<El> = Vec::new();
    let side_pad = metrics.side_pad;

    // Settings takes over the full window in a clean 2-column T3/Linear layout
    // (no double sidebars, no squeezed middle column, no right workbench clutter).
    let root_content = if s.active_surface == ActiveSurface::Settings {
        settings::build_settings_surface(s, k, m, metrics)
    } else {
        let workspace_pane = if let Some(ref subagent) = s.active_subagent {
            build_subagent_workspace(subagent, s, k, m, metrics)
        } else {
            build_workspace_pane(s, k, m, metrics)
        };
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
                        .child(build_top_strip(s, k, m, metrics))
                        .child(el().w_full().h(1.0).fill(m.border))
                        .child(el().w_full().grow(1.0).min_h(0.0).child(workspace_pane)),
                );

            if s.compact_drawer_open {
                let drawer_scrim = el()
                    .key("drawer-scrim")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(Color::BLACK.alpha(0.45))
                    .hit()
                    .on_press(|s: &mut MitsuroUiState| s.compact_drawer_open = false);
                let drawer = el()
                    .key("compact-drawer")
                    .pin(Some(0.0), Some(0.0), None, Some(0.0))
                    .w(284.0)
                    .fill(m.surface)
                    .border(1.0, m.border)
                    .child(sidebar::build_sidebar(s, k, m, metrics, &mut overlays));
                stack = stack.child(drawer_scrim).child(drawer);
            }
            stack
        } else {
            let mut shell = row().key("desktop-shell").w_full().h_full();
            if s.sidebar.is_open() {
                shell = shell
                    .child(
                        el().key("sidebar-pane")
                            .w(s.sidebar.width())
                            .h_full()
                            .child(sidebar::build_sidebar(s, k, m, metrics, &mut overlays)),
                    )
                    .child(build_pane_resize_divider(
                        "sidebar-resize-handle",
                        1.0,
                        m,
                        |s| &mut s.sidebar,
                        |_| {},
                    ));
            }
            let center = col()
                .key("center-column")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .fill(m.background)
                .child(build_top_strip(s, k, m, metrics))
                .child(el().w_full().h(1.0).fill(m.border))
                .child(workspace_pane.grow(1.0).min_h(0.0));
            shell = shell.child(center);

            if s.inspector.is_open() {
                shell = shell
                    .child(build_pane_resize_divider(
                        "inspector-resize-handle",
                        -1.0,
                        m,
                        |s| &mut s.inspector,
                        |s| s.inspector_wide = s.inspector.width() >= 520.0,
                    ))
                    .child(
                        el().key("inspector-pane")
                            .w(s.inspector.width())
                            .h_full()
                            .child(inspector::build_inspector(s, k, m, metrics)),
                    );
            }
            shell
        }
    };

    // Mobile-faithful bottom-edge violet running line while an agent turn is active.
    // Drawn non-interactively flush along the bottom edge of the desktop window.
    let mut base_root = el()
        .key("mitsuro-root")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(root_content);

    if s.is_streaming {
        base_root = base_root.child(running_line_beam("agent-running-line", m.dark));
    }

    // Root-level popovers with click-outside scrim so Model / Thinking menus
    // dismiss cleanly on any outside click and never get clipped by pane bounds.
    if s.active_surface == ActiveSurface::Workspace
        && s.active_subagent.is_none()
        && (s.model_picker_open || s.thinking_picker_open)
    {
        overlays.push(scrim("composer-popover-scrim", |s: &mut MitsuroUiState| {
            s.model_picker_open = false;
            s.thinking_picker_open = false;
        }));
        let left_inset = if !compact && s.sidebar.is_open() {
            s.sidebar.width() + side_pad
        } else {
            side_pad
        };
        let right_inset = if !compact && s.inspector.is_open() {
            s.inspector.width() + side_pad
        } else {
            side_pad
        };
        let bottom_offset = (146.0 * metrics.scale).round();
        let popover = if s.model_picker_open {
            composer::build_model_picker_popover(s, k, m)
        } else {
            composer::build_thinking_picker_popover(s, k, m)
        };
        overlays.push(
            col()
                .key("composer-popover-anchor")
                .pin(
                    Some(left_inset),
                    None,
                    Some(right_inset),
                    Some(bottom_offset),
                )
                .items_center()
                .child(popover),
        );
    }

    // Fullscreen lightbox overlay for clicked inline workspace visualizations / images.
    if let Some(ref lb) = s.lightbox_image {
        overlays.push(scrim("lightbox-scrim", |s: &mut MitsuroUiState| {
            s.lightbox_image = None;
        }));
        let caption = if lb.alt.trim().is_empty() {
            lb.src.clone()
        } else {
            lb.alt.clone()
        };
        let mut frame = el()
            .key("lightbox-image-frame")
            .max_w((viewport_w * 0.86).clamp(360.0, 1320.0))
            .radius(12.0)
            .pixels(lb.image.pixels());
        if let Some([iw, ih]) = lb.image.size() {
            if iw > 0 && ih > 0 {
                frame = frame.w(iw as f32);
            }
        }
        overlays.push(
            col()
                .key("lightbox-overlay")
                .pin(Some(32.0), Some(32.0), Some(32.0), Some(32.0))
                .center()
                .gap(12.0)
                .child(
                    col()
                        .padding(14.0)
                        .radius(16.0)
                        .gap(10.0)
                        .fill(m.surface_elevated)
                        .border(1.0, m.glass_border_light)
                        .shadow(14.0, 38.0, Color::BLACK.alpha(0.55))
                        .child(
                            row()
                                .w_full()
                                .gap(12.0)
                                .center_y()
                                .child(
                                    text(caption)
                                        .font(k.ty.ui_medium)
                                        .color(m.foreground)
                                        .truncate()
                                        .grow(1.0),
                                )
                                .child(
                                    IconButton::new(&ICON_CLOSE)
                                        .label("Close image preview")
                                        .variant(IconButtonVariant::Ghost)
                                        .control_size(ControlSize::Regular)
                                        .on_press(|s: &mut MitsuroUiState| s.lightbox_image = None)
                                        .build(k)
                                        .key("lightbox-close-btn"),
                                ),
                        )
                        .child(frame),
                ),
        );
    }

    root(base_root, overlays)
}

/// Crisp 1px vertical pane hairline with an 8px invisible drag-resize grip (`Cursor::ResizeColumn`).
/// Dragging resizes continuously, dragging past half the minimum collapses the pane, and
/// double-clicking snaps back to the pane's default width.
fn build_pane_resize_divider(
    handle_key: &'static str,
    sign: f32,
    m: MitsuroTokens,
    access: fn(&mut MitsuroUiState) -> &mut rune_kit::PaneState,
    on_change: fn(&mut MitsuroUiState),
) -> El {
    el().w(1.0).h_full().fill(m.border).child(
        el().key(handle_key)
            .pin(Some(-3.5), Some(0.0), Some(-3.5), Some(0.0))
            .w(8.0)
            .h_full()
            .cursor(Cursor::ResizeColumn)
            .hover(m.pulse.alpha(0.32))
            .hit()
            .on_drag(move |s: &mut MitsuroUiState, d: &mut Drag, tx: &mut Tx| {
                let pane = access(s);
                match d.phase {
                    Phase::Down => {
                        d.data = if pane.is_open() {
                            pane.width()
                        } else {
                            -pane.width()
                        };
                    }
                    Phase::Move => {
                        tx.instant();
                        pane.drag_to(d.data.abs() + sign * d.dx);
                        on_change(s);
                    }
                    Phase::Up => {
                        if d.cancelled() {
                            pane.set_width(d.data.abs());
                            pane.set_open(d.data > 0.0);
                        }
                        on_change(s);
                    }
                }
            })
            .on_double_press(move |s: &mut MitsuroUiState| {
                access(s).reset_width();
                on_change(s);
            }),
    )
}

/// Minimal 46px workspace top strip aligned with the full-height sidebar and right workbench.
/// Carries only the git branch pill (clicking opens Diffs) and quick workbench launch controls —
/// no redundant folder dropdown or centered title bar chrome.
fn build_top_strip(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens, metrics: LayoutMetrics) -> El {
    let compact = metrics.compact;
    let mut strip = row()
        .key("workspace-top-strip")
        .w_full()
        .h(metrics.top_strip_h)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .window_drag();

    if compact {
        strip = strip.child(
            IconButton::new(&rune_kit::shell::SIDEBAR)
                .label("Toggle navigation")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.compact_drawer_open = !s.compact_drawer_open;
                })
                .build(k)
                .key("toolbar-nav-toggle"),
        );
    } else if !s.sidebar.is_open() {
        strip = strip.child(
            IconButton::new(&rune_kit::shell::SIDEBAR)
                .label("Show sidebar")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| s.sidebar.set_open(true))
                .build(k)
                .key("sidebar-show-btn"),
        );
    }

    if s.git.in_repo {
        let branch_label = s.git.branch.as_deref().unwrap_or("Detached HEAD");
        let dirty_count = s.git.total_changes.max(s.git.files.len());
        let mut branch_pill = row()
            .key("toolbar-branch-pill")
            .role("button")
            .label(format!("Git branch: {branch_label}"))
            .h(28.0)
            .px(11.0)
            .radius(999.0)
            .gap(6.0)
            .center_y()
            .fill(m.surface)
            .hover(k.c.hover)
            .hit()
            .on_press(|s: &mut MitsuroUiState| {
                s.open_workbench_tab(InspectorTab::Changes);
            })
            .child(icon(&ICON_GIT, 13.0).color(if s.git.is_linked_worktree {
                m.pulse
            } else {
                m.brass
            }))
            .child(
                text(branch_label.to_string())
                    .font(k.ty.text_small_medium)
                    .color(m.foreground)
                    .max_w(200.0)
                    .truncate(),
            );
        if dirty_count > 0 {
            branch_pill = branch_pill.child(
                text(format!("· {dirty_count}"))
                    .font(TextStyle::new(k.ty.small.size, 600.0).mono())
                    .color(m.brass),
            );
        }
        if s.git.ahead > 0 {
            branch_pill = branch_pill.child(
                text(format!("↑{}", s.git.ahead))
                    .font(TextStyle::new(k.ty.small.size, 600.0).mono())
                    .color(m.pulse),
            );
        }
        strip = strip.child(branch_pill);
    }

    strip = strip.child(spacer());

    if !compact && !s.inspector.is_open() {
        // Quick-open workbench buttons when the right pane is collapsed.
        strip = strip
            .child(
                IconButton::new(&ICON_DIFF)
                    .label("Open Changes & Diff Viewer")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.open_workbench_tab(InspectorTab::Changes))
                    .build(k)
                    .key("toolbar-open-diff"),
            )
            .child(
                IconButton::new(&ICON_ARTIFACT)
                    .label("Open Artifacts")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.open_workbench_tab(InspectorTab::Artifacts);
                    })
                    .build(k)
                    .key("toolbar-open-artifacts"),
            )
            .child(
                IconButton::new(&ICON_TERMINAL)
                    .label("Open Terminal")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.open_workbench_tab(InspectorTab::Terminal);
                    })
                    .build(k)
                    .key("toolbar-open-terminal"),
            )
            .child(
                IconButton::new(&ICON_GLOBE)
                    .label("Open Preview & Browser")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.open_workbench_tab(InspectorTab::Preview);
                    })
                    .build(k)
                    .key("toolbar-open-preview"),
            );
    }

    if !compact {
        strip = strip.child(
            IconButton::new(&ICON_PANEL_RIGHT)
                .label("Toggle right workbench")
                .variant(if s.inspector.is_open() {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::Ghost
                })
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| s.inspector.toggle())
                .build(k)
                .key("toolbar-inspector-toggle"),
        );
    }

    strip
}

fn composer_clearance(s: &MitsuroUiState, metrics: LayoutMetrics) -> f32 {
    let mut pad = (COMPOSER_CLEARANCE * metrics.scale).round();
    if build_subagent_dock_model(&s.child_agents, &s.turns, s.active_thread_id.as_deref()).is_some()
    {
        pad += if s.subagent_dock_expanded {
            240.0
        } else {
            78.0
        };
    }
    if s.recovery_notice.is_some() {
        pad += 76.0;
    }
    if let Some(ref inter) = s.pending_interaction {
        pad += match inter {
            PendingInteractionUi::ToolApproval(_) => 110.0,
            PendingInteractionUi::PlanConfirm { .. } => 210.0,
            PendingInteractionUi::AskUserQuestion { .. } => 260.0,
        };
    }
    pad
}

fn build_subagent_workspace(
    sub: &SubagentInspectView,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let status_color = match sub.status {
        ChildAgentStatus::Running => m.pulse,
        ChildAgentStatus::Completed => m.success,
        ChildAgentStatus::Failed | ChildAgentStatus::Cancelled => m.error,
    };
    let mut meta_parts = vec![sub.mode.clone()];
    if !sub.model.is_empty() && sub.model != "inherit" {
        meta_parts.push(sub.model.clone());
    }
    if sub.tool_calls > 0 {
        meta_parts.push(if sub.tool_calls == 1 {
            "1 tool".to_string()
        } else {
            format!("{} tools", sub.tool_calls)
        });
    }
    if let Some(tok) = format_compact_tokens(sub.tokens_used) {
        meta_parts.push(tok);
    }

    let refresh_cid = sub.child_session_id.clone();
    let refresh_title = sub.title.clone();
    let stop_cid = sub.child_session_id.clone();

    let mut header = row()
        .key("subagent-view-header")
        .w_full()
        .px(metrics.side_pad)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .fill(m.surface)
        .child(
            row()
                .key("subagent-back-btn")
                .role("button")
                .label("Back to main thread")
                .h(metrics.control_h)
                .px(10.0)
                .radius(9.0)
                .gap(6.0)
                .center_y()
                .fill(m.surface_elevated)
                .hover(k.c.hover)
                .hit()
                .on_press(|s: &mut MitsuroUiState| s.close_subagent())
                .child(icon(&ICON_BACK, 14.0).color(m.foreground))
                .child(text("Back").font(k.ty.small_medium).color(m.foreground)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(if sub.status == ChildAgentStatus::Running {
                            Spinner::new().size(13.0).color(m.pulse).build(k)
                        } else {
                            el().size(7.0, 7.0).radius(4.0).fill(status_color)
                        })
                        .child(
                            text(sub.title.clone())
                                .font(k.ty.body_medium)
                                .color(m.foreground)
                                .truncate()
                                .grow(1.0),
                        ),
                )
                .child(
                    text(format!("Subagent · {}", meta_parts.join(" · ")))
                        .font(k.ty.small)
                        .color(m.muted_foreground)
                        .truncate(),
                ),
        )
        .child(
            IconButton::new(&ICON_REFRESH)
                .label("Refresh subagent transcript")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.open_subagent(refresh_cid.clone(), refresh_title.clone());
                })
                .build(k)
                .key("subagent-refresh-btn"),
        );

    if sub.status == ChildAgentStatus::Running {
        header = header.child(
            Button::new("Stop")
                .icon(&ICON_STOP)
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.emit(UiCommand::CancelStream {
                        session_id: Some(stop_cid.clone()),
                    });
                })
                .build(k)
                .key("subagent-stop-btn"),
        );
    }

    let body = if sub.loading && sub.turns.is_empty() {
        col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(10.0)
            .child(Spinner::new().size(18.0).color(m.pulse).build(k))
            .child(
                text("Loading subagent conversation…")
                    .font(k.ty.ui)
                    .color(m.muted_foreground),
            )
    } else if sub.turns.is_empty() {
        col().w_full().grow(1.0).center().child(
            text("Waiting for subagent activity…")
                .font(k.ty.ui)
                .color(m.muted_foreground),
        )
    } else {
        let mut list = col()
            .key("subagent-transcript-turns")
            .w_full()
            .max_w(metrics.transcript_max_w)
            .pt(24.0)
            .pb(40.0)
            .px(metrics.side_pad)
            .gap(24.0);
        for turn in &sub.turns {
            list = list.child(build_turn_row(turn, s, k, m, metrics));
        }
        col()
            .key("subagent-transcript-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .items_center()
            .scroll(ScrollSpec {
                stick_bottom: sub.status == ChildAgentStatus::Running,
            })
            .scroll_edge_fade(16.0)
            .child(list)
    };

    col()
        .key("subagent-workspace")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(header)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(body)
}

fn build_workspace_pane(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let side_pad = metrics.side_pad;
    let clearance = composer_clearance(s, metrics);
    let scale_bucket = quantize_scale_bucket(metrics.scale);
    let img_count = s.markdown_images.len();

    let transcript_body = if s.turns.is_empty() {
        build_empty_hero(s, k, m, metrics)
    } else {
        let mut list = col()
            .key("transcript-turns")
            .w_full()
            .max_w(metrics.transcript_max_w)
            .pt(28.0)
            .pb(clearance)
            .px(side_pad)
            .gap(26.0)
            .growth(GrowthSpec::default())
            .virtualize(140.0);

        for turn in &s.turns {
            let zen = s.tool_visibility == ToolVisibilityMode::Zen;
            let phases = build_work_phases(turn, zen);
            let mut phase_mask: u64 = 0;
            let mut thought_mask: u64 = 0;
            let mut thought_bit = 0usize;
            for (pidx, phase) in phases.iter().take(64).enumerate() {
                if s.is_activity_expanded(&phase.id) {
                    phase_mask |= 1u64 << pidx;
                }
                for step in &phase.steps {
                    if let WorkPhaseStep::Thought { id, .. } = step {
                        if thought_bit < 64 && s.is_thought_expanded(id) {
                            thought_mask |= 1u64 << thought_bit;
                        }
                        thought_bit += 1;
                    }
                }
            }
            let mut tool_mask: u64 = 0;
            for (idx, tool) in turn.tools.iter().take(64).enumerate() {
                if s.is_tool_expanded(&tool.id) {
                    tool_mask |= 1u64 << idx;
                }
            }
            let copied = s.copied_turn_id.as_deref() == Some(turn.id.as_str());
            let active_art = s.active_artifact_record.as_ref().map(|a| a.id.as_str());
            let version = (
                turn,
                phase_mask,
                thought_mask,
                s.tool_visibility,
                tool_mask,
                copied,
                active_art,
                scale_bucket,
                img_count,
                m.dark,
            );
            list = list.child(memo(format!("turn-memo-{}", turn.id), version, || {
                build_turn_row(turn, s, k, m, metrics)
            }));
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
                let cancel_id = item.id.clone();
                queue_row = queue_row.child(
                    row()
                        .key(format!("queue-{}", item.id))
                        .w_full()
                        .px(14.0)
                        .py(9.0)
                        .radius(12.0)
                        .gap(10.0)
                        .center_y()
                        .fill(m.thinking_bg)
                        .child(
                            text(preview)
                                .font(k.ty.ui)
                                .color(m.foreground)
                                .wrap()
                                .grow(1.0),
                        )
                        .child(
                            row()
                                .key(format!("cancel-queue-{}", item.id))
                                .role("button")
                                .label("Cancel queued follow-up")
                                .size(26.0, 26.0)
                                .radius(7.0)
                                .center()
                                .hover(k.c.danger.bg)
                                .hit()
                                .on_press(move |s: &mut MitsuroUiState| {
                                    s.cancel_queued_input(&cancel_id);
                                })
                                .child(icon(&ICON_CLOSE, 13.0).color(m.muted_foreground)),
                        ),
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
            .scroll_edge_fade(20.0)
            .on_at_bottom(|s: &mut MitsuroUiState, at| s.transcript_at_bottom = at)
            .child(list)
    };

    let floating_dock = composer::build_composer_dock(s, k, m, metrics);

    el().key("main-workspace")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(transcript_body)
        .child(floating_dock)
}

/// Quiet, understated T3 Code / Amp empty-thread surface — no giant boxed logo.
fn build_empty_hero(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens, metrics: LayoutMetrics) -> El {
    let starters = [
        (
            "Review git diff",
            "Review my current git diff and flag risks",
        ),
        (
            "Check build health",
            "Run workspace diagnostics and summarize issues",
        ),
        (
            "Search memory",
            "Recall recent architecture notes across threads",
        ),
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
                .font(metrics.hero_title)
                .color(m.foreground),
        )
        .child(text(context_line).font(k.ty.ui).color(m.muted_foreground))
        .child(el().h(6.0))
        .child(chips)
}

/// Editorial Markdown styling scaled proportionally off `k.ty.body.size` so headings
/// read with clear hierarchy across Standard / Comfortable / Large UI scales.
pub(crate) fn mitsuro_markdown_style(k: &Kit, m: MitsuroTokens) -> MarkdownStyle {
    let base = k.ty.body.size;
    let body = TextStyle {
        line_height: (base * 1.52).round(),
        ..k.ty.body
    };
    let h1 = TextStyle {
        size: (base * 1.42).round(),
        weight: 660.0,
        line_height: (base * 1.85).round(),
        ..body
    };
    let h2 = TextStyle {
        size: (base * 1.24).round(),
        weight: 640.0,
        line_height: (base * 1.62).round(),
        ..body
    };
    let h3 = TextStyle {
        size: (base * 1.10).round(),
        weight: 620.0,
        line_height: (base * 1.48).round(),
        ..body
    };
    MarkdownStyle::from_kit(k)
        .body_font(body)
        .heading_font(1, h1)
        .heading_font(2, h2)
        .heading_font(3, h3)
        .code_block(m.code_surface, m.border)
        .inline_code_pad(2.5)
        .diff_text_tint(0.50)
}

/// Editorial transcript row:
/// - User turns render as compact right-aligned mineral-violet pills.
/// - Assistant turns render cardless directly on the canvas with an Antigravity/Amp/T3
///   expandable tool & thinking accordion above the Markdown prose.
/// - Notice turns render as quiet hairline dividers (compaction, mode switch, milestones).
fn build_turn_row(
    turn: &ChatTurn,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    match turn.role {
        TurnRole::Notice => build_notice_divider(turn, k, m),
        TurnRole::User => row()
            .key(format!("turn-{}", turn.id))
            .w_full()
            .justify_end()
            .child(
                col()
                    .max_w((metrics.transcript_max_w * 0.78).round())
                    .shrink()
                    .min_w(0.0)
                    .px(16.0)
                    .py(11.0)
                    .radius(20.0)
                    .fill(m.user_bubble_bg)
                    .child(
                        text(turn.markdown.clone())
                            .font(k.ty.body)
                            .color(m.foreground)
                            .wrap()
                            .selectable(true),
                    ),
            ),
        TurnRole::Assistant => {
            let mut body = col().key(format!("turn-{}", turn.id)).w_full().gap(10.0);

            let zen = s.tool_visibility == ToolVisibilityMode::Zen;
            let phases = build_work_phases(turn, zen);
            if !phases.is_empty() {
                let mut phase_col = col()
                    .key(format!("work-phases-{}", turn.id))
                    .w_full()
                    .gap(4.0);
                for phase in &phases {
                    phase_col = phase_col.child(build_work_phase_accordion(
                        phase,
                        turn.is_streaming,
                        s,
                        k,
                        m,
                    ));
                }
                body = body.child(phase_col);
            }

            if !turn.markdown.is_empty() {
                let display_md = strip_xml_artifact_blocks(&turn.markdown);
                if !display_md.is_empty() {
                    let img_map = s.markdown_images.clone();
                    let border_col = m.border;
                    let surface_col = m.surface;
                    let md = Markdown::new(display_md)
                        .style(mitsuro_markdown_style(k, m))
                        .streaming(turn.is_streaming)
                        .selectable(true)
                        .scroll_wide(true)
                        .on_link(|s: &mut MitsuroUiState, url: &str| {
                            s.open_markdown_link(url);
                        })
                        .images(move |src| img_map.get(src).cloned())
                        .image_frame(move |img_el, frame| {
                            let src = frame.src.to_string();
                            let alt = frame.alt.to_string();
                            let picture = frame.image.clone();
                            col()
                                .radius(10.0)
                                .fill(surface_col)
                                .border(1.0, border_col)
                                .hit()
                                .on_press(move |s: &mut MitsuroUiState| {
                                    s.lightbox_image = Some(LightboxImageView {
                                        src: src.clone(),
                                        alt: alt.clone(),
                                        image: picture.clone(),
                                    });
                                })
                                .child(img_el.radius(10.0))
                        })
                        .build(k)
                        .key(format!("md-{}", turn.id));
                    body = body.child(md);
                }
            } else if turn.is_streaming {
                body = body.child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(Spinner::new().size(15.0).color(m.pulse).build(k))
                        .child(text("Thinking…").font(k.ty.ui).color(m.muted_foreground)),
                );
            }

            // Inline clickable Claude-Code-style Artifact Cards extracted from this turn
            let turn_artifacts = extract_turn_artifacts(turn);
            if !turn_artifacts.is_empty() {
                let mut cards = col()
                    .key(format!("turn-artifacts-{}", turn.id))
                    .w_full()
                    .gap(7.0);
                for art in turn_artifacts {
                    let is_active = s
                        .active_artifact_record
                        .as_ref()
                        .is_some_and(|a| a.id == art.id);
                    let art_click = art.clone();
                    let art_webview = art.clone();
                    let glyph = match art.kind {
                        ArtifactKind::Html | ArtifactKind::React => &ICON_GLOBE,
                        ArtifactKind::Mermaid => &ICON_DIFF,
                        ArtifactKind::Svg | ArtifactKind::Markdown | ArtifactKind::Pdf => {
                            &ICON_ARTIFACT
                        }
                        ArtifactKind::Image | ArtifactKind::Video => &ICON_EYE,
                        ArtifactKind::Code | ArtifactKind::Binary => &ICON_FILE,
                    };
                    let mut card_row = row()
                        .key(format!("inline-artifact-{}", art.id))
                        .role("button")
                        .label(format!("Open artifact {}", art.title))
                        .w_full()
                        .max_w(520.0)
                        .px(12.0)
                        .py(9.0)
                        .radius(12.0)
                        .gap(10.0)
                        .center_y()
                        .fill(if is_active {
                            m.accent_surface
                        } else {
                            m.surface_elevated
                        })
                        .border(
                            1.0,
                            if is_active {
                                m.pulse.alpha(0.50)
                            } else {
                                m.border
                            },
                        )
                        .hover(k.c.hover)
                        .hit()
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.open_artifact(art_click.clone());
                        })
                        .child(
                            row()
                                .size(30.0, 30.0)
                                .radius(8.0)
                                .center()
                                .fill(m.surface)
                                .border(1.0, m.border)
                                .child(icon(glyph, 14.0).color(m.pulse)),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(art.title.clone())
                                        .font(k.ty.ui_medium)
                                        .color(m.foreground)
                                        .truncate(),
                                )
                                .child(
                                    text(format!("{} · Click to open", art.kind.badge()))
                                        .font(k.ty.small)
                                        .color(m.muted_foreground)
                                        .truncate(),
                                ),
                        );
                    if art.kind.supports_webview() && art.content.is_some() {
                        let art_open = art.clone();
                        card_row = card_row
                            .child(
                                row()
                                    .key(format!("inline-art-open-{}", art.id))
                                    .role("button")
                                    .label("Preview artifact inline")
                                    .h(26.0)
                                    .px(9.0)
                                    .radius(7.0)
                                    .gap(4.0)
                                    .center_y()
                                    .fill(m.surface)
                                    .border(1.0, m.border)
                                    .hover(k.c.hover)
                                    .hit()
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        s.open_artifact(art_open.clone());
                                    })
                                    .child(
                                        text("Open").font(k.ty.small_medium).color(m.foreground),
                                    ),
                            )
                            .child(
                                row()
                                    .key(format!("inline-art-wv-{}", art.id))
                                    .role("button")
                                    .label("Pop out in separate window")
                                    .size(26.0, 26.0)
                                    .radius(7.0)
                                    .center()
                                    .hover(k.c.hover)
                                    .hit()
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        s.open_artifact_in_webview(&art_webview);
                                    })
                                    .child(icon(&ICON_EXTERNAL, 12.0).color(m.muted_foreground)),
                            );
                    }
                    cards = cards.child(card_row);
                }
                body = body.child(cards);
            }

            if !turn.citations.is_empty() {
                let mut strip = row()
                    .key(format!("citations-{}", turn.id))
                    .w_full()
                    .gap(6.0)
                    .flex_wrap()
                    .pt(2.0);
                for (cidx, cit) in turn.citations.iter().take(6).enumerate() {
                    let cit_url = cit.url.clone();
                    strip = strip.child(
                        row()
                            .key(format!("cit-{}-{cidx}", turn.id))
                            .role("button")
                            .label(format!("Open source {}", cit.title))
                            .h(24.0)
                            .px(8.0)
                            .radius(8.0)
                            .gap(5.0)
                            .center_y()
                            .fill(m.surface)
                            .border(1.0, m.border)
                            .hover(k.c.hover)
                            .hit()
                            .on_press_tx(move |_s: &mut MitsuroUiState, tx: &mut Tx| {
                                let _ = tx.open_url(&cit_url);
                            })
                            .child(icon(&ICON_LINK, 11.0).color(m.thinking))
                            .child(
                                text(cit.title.clone())
                                    .font(k.ty.small)
                                    .color(m.muted_foreground)
                                    .max_w(200.0)
                                    .truncate(),
                            ),
                    );
                }
                body = body.child(strip);
            }

            if !turn.is_streaming && !turn.markdown.trim().is_empty() {
                let is_copied = s.copied_turn_id.as_deref() == Some(turn.id.as_str());
                let md_copy = turn.markdown.clone();
                let tid_copy = turn.id.clone();
                body = body.child(
                    row()
                        .key(format!("turn-actions-{}", turn.id))
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            row()
                                .key(format!("copy-turn-{}", turn.id))
                                .role("button")
                                .label("Copy response")
                                .h(24.0)
                                .px(7.0)
                                .radius(7.0)
                                .gap(5.0)
                                .center_y()
                                .hover(k.c.hover)
                                .hit()
                                .on_press_tx(move |s: &mut MitsuroUiState, tx: &mut Tx| {
                                    tx.copy(md_copy.clone());
                                    s.copied_turn_id = Some(tid_copy.clone());
                                })
                                .child(
                                    icon(if is_copied { &ICON_CHECK } else { &ICON_COPY }, 12.0)
                                        .color(if is_copied {
                                            m.success
                                        } else {
                                            m.muted_foreground.alpha(0.75)
                                        }),
                                )
                                .child(
                                    text(if is_copied { "Copied" } else { "Copy" })
                                        .font(k.ty.small)
                                        .color(if is_copied {
                                            m.success
                                        } else {
                                            m.muted_foreground.alpha(0.75)
                                        }),
                                ),
                        ),
                );
            }

            body
        }
    }
}

fn build_notice_divider(turn: &ChatTurn, k: &Kit, m: MitsuroTokens) -> El {
    let (accent, glyph) = match turn.notice_tone {
        NoticeTone::Compaction => (m.thinking, Some(&ICON_COMPRESS)),
        NoticeTone::Warning => (m.brass, None),
        NoticeTone::Success => (m.success, None),
        NoticeTone::Info | NoticeTone::Neutral => (m.muted_foreground, None),
    };
    let mut pill = row()
        .px(12.0)
        .py(5.0)
        .radius(999.0)
        .gap(6.0)
        .center_y()
        .fill(m.surface)
        .border(1.0, m.border);
    if let Some(g) = glyph {
        pill = pill.child(icon(g, 12.0).color(accent));
    } else {
        pill = pill.child(el().size(6.0, 6.0).radius(3.0).fill(accent));
    }
    pill = pill.child(
        text(turn.markdown.clone())
            .font(k.ty.small)
            .color(m.muted_foreground),
    );
    row()
        .key(format!("turn-{}", turn.id))
        .w_full()
        .gap(12.0)
        .center_y()
        .child(el().grow(1.0).h(1.0).fill(m.border))
        .child(pill)
        .child(el().grow(1.0).h(1.0).fill(m.border))
}

/// Amp-style milestone work phase accordion matching Mobile's `WorkPhaseAccordion`:
/// - Quiet single-line milestone header (`Building ... >`, optional live violet spinner + error badge)
/// - Expands into a sleek left hairline rail with collapsible Reasoning bodies and ultra-dense
///   1-line tool rows (`Read app.rs L70-250`, `Ran cargo test`, `Subagent Create art.js`).
fn build_work_phase_accordion(
    phase: &WorkPhase,
    turn_is_streaming: bool,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let summary = summarize_work_phase(phase, turn_is_streaming);
    let expanded = s.is_activity_expanded(&phase.id);

    let rail_steps: Vec<&WorkPhaseStep> = phase
        .steps
        .iter()
        .filter(|step| match step {
            WorkPhaseStep::Tool(_) => true,
            WorkPhaseStep::Thought {
                heading, content, ..
            } => {
                let body = strip_leading_thinking_heading(content);
                if body.is_empty()
                    && (heading.is_none()
                        || heading.as_deref() == summary.single_heading_title.as_deref())
                {
                    false
                } else {
                    !body.is_empty() || heading.is_some()
                }
            }
        })
        .collect();

    let can_expand = !rail_steps.is_empty();
    let phase_id = phase.id.clone();

    let mut header = row()
        .key(format!("activity-toggle-{}", phase.id))
        .h((26.0 * (k.ty.ui.size / 14.0)).clamp(26.0, 34.0).round())
        .px(6.0)
        .radius(8.0)
        .gap(7.0)
        .center_y();

    if can_expand {
        header = header
            .role("button")
            .label(format!("Toggle work phase: {}", summary.title))
            .hover(k.c.hover)
            .hit()
            .on_press(move |s: &mut MitsuroUiState| {
                s.toggle_activity(&phase_id);
            });
    }

    if summary.is_running {
        header = header.child(Spinner::new().size(13.0).color(m.pulse).build(k));
    }

    header = header.child(
        text(summary.title.clone())
            .font(k.ty.text_small_medium)
            .color(if summary.is_running {
                m.foreground
            } else {
                m.muted_foreground
            })
            .truncate(),
    );

    if summary.error_count > 0 {
        header = header.child(
            text(format!("· {} failed", summary.error_count))
                .font(k.ty.small_medium)
                .color(m.error),
        );
    }

    if can_expand {
        header = header.child(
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
    }

    let mut wrap = col()
        .key(format!("activity-accordion-{}", phase.id))
        .w_full()
        .items_start()
        .gap(4.0)
        .child(header);

    if expanded && can_expand {
        let mut steps_col = col().grow(1.0).min_w(0.0).gap(4.0).py(2.0);
        for step in rail_steps {
            match step {
                WorkPhaseStep::Thought {
                    id,
                    heading,
                    content,
                } => {
                    let body_text = strip_leading_thinking_heading(content);
                    let label = match heading.as_deref() {
                        Some(h) if Some(h) != summary.single_heading_title.as_deref() => h,
                        _ => "Reasoning",
                    };
                    let is_open = s.is_thought_expanded(id);
                    let can_open = !body_text.is_empty();
                    let tid = id.clone();
                    let mut thought_hdr = row()
                        .key(format!("thought-toggle-{id}"))
                        .w_full()
                        .px(8.0)
                        .py(4.0)
                        .radius(7.0)
                        .gap(6.0)
                        .center_y();
                    if can_open {
                        thought_hdr = thought_hdr
                            .role("button")
                            .label(format!("Toggle {label}"))
                            .hover(k.c.hover)
                            .hit()
                            .on_press(move |s: &mut MitsuroUiState| s.toggle_thought(&tid));
                    }
                    thought_hdr = thought_hdr.child(
                        text(label.to_string())
                            .font(k.ty.small_medium)
                            .color(m.thinking)
                            .truncate(),
                    );
                    if can_open {
                        thought_hdr = thought_hdr.child(
                            icon(
                                if is_open {
                                    &ICON_CHEVRON_DOWN
                                } else {
                                    &ICON_CHEVRON_RIGHT
                                },
                                12.0,
                            )
                            .color(m.muted_foreground),
                        );
                    }
                    let mut thought_wrap = col().key(format!("thinking-{id}")).w_full().gap(4.0);
                    thought_wrap = thought_wrap.child(thought_hdr);
                    if is_open && !body_text.is_empty() {
                        thought_wrap = thought_wrap.child(
                            col()
                                .w_full()
                                .px(12.0)
                                .py(9.0)
                                .radius(9.0)
                                .fill(m.surface)
                                .child(
                                    text(body_text)
                                        .font(k.ty.text_small)
                                        .color(m.muted_foreground)
                                        .wrap()
                                        .selectable(true),
                                ),
                        );
                    }
                    steps_col = steps_col.child(thought_wrap);
                }
                WorkPhaseStep::Tool(tool) => {
                    steps_col = steps_col.child(build_timeline_tool_row(tool, s, k, m));
                }
            }
        }

        let timeline = el()
            .key(format!("activity-timeline-{}", phase.id))
            .w_full()
            .child(
                el().pin(Some(10.0), Some(3.0), None, Some(3.0))
                    .w(1.5)
                    .radius(1.0)
                    .fill(m.border),
            )
            .child(steps_col.w_full().pl(22.0));

        wrap = wrap.child(timeline);
    }

    wrap
}

fn tool_family_icon(family: ToolFamily) -> &'static rune::Icon {
    match family {
        ToolFamily::Bash => &ICON_TERMINAL,
        ToolFamily::Read => &ICON_FILE,
        ToolFamily::Edit => &ICON_EDIT,
        ToolFamily::Search => &ICON_SEARCH,
        ToolFamily::Agent => &ICON_AGENT,
        ToolFamily::Generic => &ICON_TOOL,
    }
}

fn build_timeline_tool_row(
    tool: &ToolCallView,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let amp = format_amp_tool_step(tool);
    let can_open_subagent = amp.is_agent && amp.child_session_id.is_some();
    let expandable = !can_open_subagent && tool.has_expandable_body();
    let expanded = expandable && s.is_tool_expanded(&tool.id);
    let family_glyph = tool_family_icon(tool.family);

    let mut header = row()
        .key(format!("tool-{}", tool.id))
        .w_full()
        .px(8.0)
        .py(4.0)
        .radius(7.0)
        .gap(7.0)
        .center_y()
        .fill(if expanded {
            m.surface
        } else {
            Color::TRANSPARENT
        });

    if let Some(cid) = amp.child_session_id.clone().filter(|_| amp.is_agent) {
        let title = amp.target.clone();
        header = header
            .role("button")
            .label(format!("Open subagent {}", amp.target))
            .hover(k.c.hover)
            .hit()
            .on_press(move |s: &mut MitsuroUiState| {
                s.open_subagent(cid.clone(), title.clone());
            });
    } else if expandable {
        let tid = tool.id.clone();
        header = header
            .role("button")
            .label(format!("Inspect {} {}", amp.verb, amp.target))
            .hover(k.c.hover)
            .hit()
            .on_press(move |s: &mut MitsuroUiState| s.toggle_tool(&tid));
    }

    if amp.is_running {
        header = header.child(Spinner::new().size(12.0).color(m.pulse).build(k));
    } else if amp.is_agent {
        header = header.child(icon(family_glyph, 13.0).color(if amp.is_error {
            m.error
        } else {
            m.pulse
        }));
    }

    header = header.child(
        text(amp.verb)
            .font(k.ty.text_small_medium)
            .color(if amp.is_error {
                m.error
            } else {
                m.muted_foreground
            }),
    );

    if !amp.target.is_empty() {
        header = header.child(
            text(amp.target)
                .font(if amp.mono_target {
                    k.ty.mono
                } else {
                    k.ty.text_small
                })
                .color(if amp.is_error { m.error } else { m.foreground })
                .truncate()
                .grow(1.0),
        );
    } else {
        header = header.child(spacer());
    }

    if let (Some(adds), Some(dels)) = (tool.additions, tool.deletions) {
        if adds > 0 || dels > 0 {
            let mut stats = row().gap(5.0).center_y();
            if adds > 0 {
                stats = stats.child(
                    text(format!("+{adds}"))
                        .font(TextStyle::new(k.ty.small.size, 600.0).mono())
                        .color(m.success),
                );
            }
            if dels > 0 {
                stats = stats.child(
                    text(format!("-{dels}"))
                        .font(TextStyle::new(k.ty.small.size, 600.0).mono())
                        .color(m.error),
                );
            }
            header = header.child(stats);
        }
    } else if let Some(ref meta) = amp.meta {
        header = header.child(text(meta.clone()).font(k.ty.small).color(if amp.is_error {
            m.error
        } else {
            m.muted_foreground
        }));
    }

    if can_open_subagent {
        header = header.child(icon(&ICON_CHEVRON_RIGHT, 12.0).color(m.muted_foreground));
    } else if expandable {
        header = header.child(
            icon(
                if expanded {
                    &ICON_CHEVRON_DOWN
                } else {
                    &ICON_CHEVRON_RIGHT
                },
                12.0,
            )
            .color(m.muted_foreground),
        );
    }

    if !expanded {
        return header;
    }

    let detail = build_tool_detail_panel(tool, k, m);
    col()
        .key(format!("tool-card-{}", tool.id))
        .w_full()
        .gap(6.0)
        .child(header)
        .child(detail)
}

fn build_tool_detail_panel(tool: &ToolCallView, k: &Kit, m: MitsuroTokens) -> El {
    let mut card = col()
        .key(format!("tool-detail-{}", tool.id))
        .w_full()
        .radius(10.0)
        .fill(m.code_surface)
        .border(
            1.0,
            if tool.status == ToolCallStatus::Failed {
                k.c.danger.border
            } else {
                m.border
            },
        );

    // Header bar for file path or shell command
    if let Some(ref cmd) = tool.command {
        card = card
            .child(
                row()
                    .w_full()
                    .px(12.0)
                    .py(7.0)
                    .gap(6.0)
                    .center_y()
                    .fill(m.surface_elevated)
                    .child(text("$").font(k.ty.mono).color(m.brass))
                    .child(
                        text(cmd.clone())
                            .font(k.ty.mono)
                            .color(m.foreground)
                            .wrap()
                            .selectable(true)
                            .grow(1.0),
                    ),
            )
            .child(el().w_full().h(1.0).fill(m.border));
    } else if let Some(ref path) = tool.file_path {
        let mut hdr = row()
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .fill(m.surface_elevated)
            .child(
                text(path.clone())
                    .font(k.ty.mono)
                    .color(m.muted_foreground)
                    .truncate()
                    .grow(1.0),
            );
        if let (Some(a), Some(d)) = (tool.additions, tool.deletions) {
            if a > 0 {
                hdr = hdr.child(text(format!("+{a}")).font(k.ty.mono).color(m.success));
            }
            if d > 0 {
                hdr = hdr.child(text(format!("-{d}")).font(k.ty.mono).color(m.error));
            }
        }
        card = card.child(hdr).child(el().w_full().h(1.0).fill(m.border));
    }

    // Primary body: unified diff, textual output, or redacted args preview
    if let Some(ref diff) = tool.diff {
        let mut diff_rows = col().w_full().py(6.0).gap(1.0);
        for (idx, line) in diff.lines().take(120).enumerate() {
            let (bg, fg) =
                if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
                    (Color::TRANSPARENT, m.thinking)
                } else if line.starts_with('+') {
                    (
                        m.success.alpha(if m.dark { 0.16 } else { 0.18 }),
                        m.foreground,
                    )
                } else if line.starts_with('-') {
                    (
                        m.error.alpha(if m.dark { 0.16 } else { 0.18 }),
                        m.foreground,
                    )
                } else {
                    (Color::TRANSPARENT, m.muted_foreground)
                };
            let prefix_color = if line.starts_with('+') && !line.starts_with("+++") {
                Some(m.success)
            } else if line.starts_with('-') && !line.starts_with("---") {
                Some(m.error)
            } else {
                None
            };
            let mut row_el = row()
                .key(format!("diff-{}-{idx}", tool.id))
                .w_full()
                .px(10.0)
                .py(1.5)
                .fill(bg);
            if let Some(bar) = prefix_color {
                row_el = row_el
                    .gap(6.0)
                    .child(el().w(2.5).h(16.0).radius(1.0).fill(bar))
                    .child(
                        text(line.to_string())
                            .font(k.ty.mono)
                            .color(fg)
                            .wrap()
                            .selectable(true)
                            .grow(1.0),
                    );
            } else {
                row_el = row_el.child(
                    text(line.to_string())
                        .font(k.ty.mono)
                        .color(fg)
                        .wrap()
                        .selectable(true)
                        .grow(1.0),
                );
            }
            diff_rows = diff_rows.child(row_el);
        }
        card = card.child(
            col()
                .w_full()
                .max_h(260.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(diff_rows),
        );
    } else if let Some(ref output) = tool.output {
        let trimmed = output.trim_end();
        let preview: String = trimmed.lines().take(120).collect::<Vec<_>>().join("\n");
        let truncated_lines = trimmed.lines().count().saturating_sub(120);
        let body_text = if truncated_lines > 0 {
            format!("{preview}\n… {truncated_lines} more lines …")
        } else {
            preview
        };
        card = card.child(
            col()
                .w_full()
                .max_h(240.0)
                .px(12.0)
                .py(9.0)
                .scroll(ScrollSpec {
                    stick_bottom: tool.status == ToolCallStatus::Running,
                })
                .child(
                    text(body_text)
                        .font(k.ty.mono)
                        .color(if tool.status == ToolCallStatus::Failed {
                            k.c.danger.fg
                        } else {
                            m.foreground
                        })
                        .wrap()
                        .selectable(true),
                ),
        );
    } else if let Some(ref args) = tool.args_preview {
        card = card.child(
            col()
                .w_full()
                .max_h(180.0)
                .px(12.0)
                .py(9.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    text(args.clone())
                        .font(k.ty.mono)
                        .color(m.muted_foreground)
                        .wrap()
                        .selectable(true),
                ),
        );
    }

    card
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
        let mut rt = Runtime::new(state, view, (1360.0, 1020.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // No duplicate Settings gear button, Chat/Code toggle, or redundant top folder dropdown.
        assert!(
            rt.find("toolbar-settings-btn").is_none(),
            "Settings must live in one place (sidebar footer), not duplicated in toolbar"
        );
        assert!(
            rt.find("toolbar-mode-island").is_none(),
            "Chat/Code toggle removed — workspace runs strictly in unified Code mode"
        );
        assert!(
            rt.find("toolbar-folder-btn").is_none(),
            "Folder dropdown removed from top bar — folders live directly in the sidebar tree"
        );
        assert!(
            rt.find("toolbar-branch-pill").is_some(),
            "Git branch pill stays in the minimal top strip"
        );

        // Default composer uses calm Matte Solid chrome (0 glass effect slots unless opted in).
        assert!(!rt.state.liquid_glass_enabled);
        let default_effects = rt
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_EFFECT || i.params[1] == KIND_BACKDROP_BLUR)
            .count();
        assert_eq!(default_effects, 0);

        // Opting into Liquid Glass mounts the WGSL effect + backdrop blur slots cleanly.
        rt.state.liquid_glass_enabled = true;
        rt.frame(0.008);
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
        rt.state.liquid_glass_enabled = false;
        rt.frame(0.010);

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
        let mut rt = Runtime::new(state, view, (1360.0, 1020.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Compact by default: accordion toggle visible, expanded timeline hidden.
        let (ax, ay) = rt
            .find("activity-toggle-t2")
            .expect("compact activity accordion row on assistant turn");
        assert!(rt.find("activity-timeline-t2").is_none());

        // Click to expand accordion timeline and let the disclosure spring settle.
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(1.0 / 60.0);
        rt.frame(0.6);
        assert!(rt.state.is_activity_expanded("t2"));
        assert!(rt.find("activity-timeline-t2").is_some());
        assert!(rt.find("tool-call-1").is_some());
        assert!(rt.find("tool-detail-call-1").is_none());

        // Click individual tool row to expand its rich diff panel, then collapse it again.
        let (tx, ty) = rt.find("tool-call-1").expect("tool row");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.62);
        rt.frame(1.2);
        assert!(rt.state.is_tool_expanded("call-1"));
        assert!(rt.find("tool-detail-call-1").is_some());

        let (tx2, ty2) = rt.find("tool-call-1").expect("expanded tool row");
        rt.pointer_down(tx2, ty2);
        rt.pointer_up(tx2, ty2);
        rt.frame(1.22);
        rt.frame(1.8);
        assert!(!rt.state.is_tool_expanded("call-1"));
        assert!(rt.find("tool-detail-call-1").is_none());

        // Click again to collapse the turn activity accordion.
        let (ax2, ay2) = rt.find("activity-toggle-t2").expect("accordion toggle");
        rt.pointer_down(ax2, ay2);
        rt.pointer_up(ax2, ay2);
        rt.frame(1.82);
        assert!(!rt.state.is_activity_expanded("t2"));
        assert!(rt.find("activity-timeline-t2").is_none());
    }

    #[test]
    fn ask_user_question_card_selects_and_submits_answers() {
        let state = MitsuroUiState::demo_ask_user();
        let mut rt = Runtime::new(state, view, (1360.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(0.6);

        assert!(rt.find("ask-user-glass-card").is_some());
        assert!(rt.state.can_submit_ask_user());

        // Toggle the second multi-select option on Q2.
        let (ox, oy) = rt.find("ask-opt-1-1").expect("multi-select option");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.65);

        // Submit answers and verify wire payload shape matches AskUserQuestion contract.
        let (sx, sy) = rt
            .find("ask-user-submit-btn")
            .expect("submit answers button");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.7);

        assert!(rt.state.pending_interaction.is_none());
        assert!(rt.state.is_streaming);
        let cmd = rt
            .state
            .pending_commands
            .last()
            .expect("SubmitToolResult emitted");
        match cmd {
            UiCommand::SubmitToolResult {
                session_id,
                tool_call_id,
                result,
                ..
            } => {
                assert_eq!(session_id, "thread-liquid-glass");
                assert_eq!(tool_call_id, "ask-1");
                let parsed: serde_json::Value =
                    serde_json::from_str(result).expect("valid JSON answers");
                assert_eq!(
                    parsed["answers"]["Overlay"],
                    "Root scrim overlay (Recommended)"
                );
                let features = parsed["answers"]["Features"]
                    .as_array()
                    .expect("multi-select array");
                assert_eq!(features.len(), 2);
            }
            other => panic!("expected SubmitToolResult, got {other:?}"),
        }
    }

    #[test]
    fn plan_confirm_card_executes_and_switches_to_build_mode() {
        let state = MitsuroUiState::demo_plan_confirm();
        let mut rt = Runtime::new(state, view, (1360.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(0.6);

        assert_eq!(rt.state.work_mode, WorkModeUi::Plan);
        assert!(rt.find("plan-confirm-glass-card").is_some());

        let (ex, ey) = rt.find("plan-execute-btn").expect("execute plan button");
        rt.pointer_down(ex, ey);
        rt.pointer_up(ex, ey);
        rt.frame(0.65);

        assert!(rt.state.pending_interaction.is_none());
        assert_eq!(rt.state.work_mode, WorkModeUi::Build);
        assert!(rt.state.is_streaming);
        match rt.state.pending_commands.last() {
            Some(UiCommand::SubmitToolResult {
                tool_call_id,
                result,
                ..
            }) => {
                assert_eq!(tool_call_id, "plan-1");
                let parsed: serde_json::Value = serde_json::from_str(result).expect("json");
                assert_eq!(parsed["choice"], "execute");
            }
            other => panic!("expected SubmitToolResult for plan execute, got {other:?}"),
        }
    }

    #[test]
    fn recovery_banner_resumes_and_queued_followup_cancels() {
        let state = MitsuroUiState::demo_recovery();
        let mut rt = Runtime::new(state, view, (1360.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(0.6);

        assert!(rt.find("recovery-banner").is_some());
        assert!(rt.find("queue-q-1").is_some());

        // Cancel the queued follow-up pill directly.
        let (cx, cy) = rt
            .find("cancel-queue-q-1")
            .expect("cancel queued input button");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.65);
        assert!(rt.state.queued_inputs.is_empty());
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::CancelQueuedInput { session_id, input_id })
                if session_id == "thread-liquid-glass" && input_id == "q-1"
        ));

        // Click Resume on recovery banner -> submits the interrupted objective.
        let (rx, ry) = rt
            .find("recovery-resume-btn")
            .expect("recovery resume button");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.7);
        assert!(rt.state.recovery_notice.is_none());
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::SendMessage { queued: false, steer: false, prompt, .. })
                if prompt.contains("Finish wiring live session attach")
        ));
    }

    #[test]
    fn streaming_composer_can_toggle_and_emit_steer_mode() {
        let mut state = MitsuroUiState::demo(true);
        state.composer = rune::TextEdit::new("Focus on desktop tests first");
        let mut rt = Runtime::new(state, view, (1360.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(0.6);

        // Toggle Queue -> Steer inside the streaming Liquid Glass composer bar.
        let (fx, fy) = rt
            .find("composer-followup-mode-btn")
            .expect("follow-up mode toggle while streaming");
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(0.65);
        assert_eq!(rt.state.follow_up_mode, crate::state::FollowUpMode::Steer);

        let (sx, sy) = rt.find("composer-send-btn").expect("send steer button");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.7);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::SendMessage { queued: false, steer: true, prompt, .. })
                if prompt == "Focus on desktop tests first"
        ));
    }

    #[test]
    fn settings_opens_full_window_without_double_sidebar_and_updates_preferences() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 1020.0), Env::new(true, 2.0));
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
        let (lx, ly) = rt
            .find("settings-scale-Large")
            .expect("Large scale segment");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(2.0 / 60.0);
        assert_eq!(rt.state.ui_scale, UiScale::Large);

        // Navigate to Chat & Tools tab and switch ToolVisibilityMode to Expanded.
        let (cx, cy) = rt
            .find("settings-tab-Chat & Tools")
            .expect("Chat & Tools tab");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(3.0 / 60.0);
        assert_eq!(rt.state.settings_section, SettingsSection::Chat);

        let (ex, ey) = rt
            .find("settings-tools-Expanded")
            .expect("Expanded tool mode");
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
        let (bx, by) = rt
            .find("settings-back-btn")
            .expect("Back to workspace button");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(6.0 / 60.0);
        assert_eq!(rt.state.active_surface, ActiveSurface::Workspace);
        assert!(rt.find("sidebar-brand").is_some());
    }

    #[test]
    fn streaming_state_mounts_bottom_edge_running_line_without_composer_ring() {
        let idle = MitsuroUiState::demo(false);
        let mut rt_idle = Runtime::new(idle, view, (1360.0, 860.0), Env::new(true, 2.0));
        rt_idle.frame(0.0);
        let idle_fx = rt_idle
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_EFFECT)
            .count();
        assert!(rt_idle.find("agent-running-line").is_none());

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
            "streaming must mount the bottom-edge violet running line effect slot"
        );
        assert!(
            rt_stream.find("agent-running-line").is_some(),
            "bottom-edge running line must be mounted while streaming"
        );
        assert!(
            rt_stream.find("composer-pulse-beam").is_none(),
            "composer rainbow ring must not be mounted"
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
    fn popover_scrim_dismisses_on_outside_click_and_copy_marks_turn() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 1020.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Open Model Picker and verify clicking outside dismisses via root scrim.
        let (mx, my) = rt.find("composer-model-btn").expect("model picker btn");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        rt.frame(0.016);
        rt.frame(0.6);
        assert!(rt.state.model_picker_open);
        assert!(rt.find("composer-popover-scrim").is_some());

        // Click in the upper-left sidebar area outside the popover -> scrim closes it.
        rt.pointer_down(80.0, 80.0);
        rt.pointer_up(80.0, 80.0);
        rt.frame(0.65);
        assert!(!rt.state.model_picker_open);

        // Click Copy on the assistant turn.
        let (cx, cy) = rt
            .find("copy-turn-t2")
            .expect("copy button on assistant turn");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.7);
        assert_eq!(rt.state.copied_turn_id.as_deref(), Some("t2"));
    }

    #[test]
    fn right_workbench_switches_between_changes_artifacts_terminal_preview_and_tasks() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Changes (Diff Viewer) is default right workbench tab with diff viewer mounted.
        assert_eq!(rt.state.inspector_tab, InspectorTab::Changes);
        assert!(rt.find("workbench-diff-scroll").is_some());

        // Switch to Artifacts -> emits RefreshArtifacts.
        let (ax, ay) = rt.find("inspector-tab-Artifacts").expect("Artifacts tab");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.05);
        assert_eq!(rt.state.inspector_tab, InspectorTab::Artifacts);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::RefreshArtifacts)
        ));

        // Switch to Terminal -> hosts libghostty-vt surface and creates new PTY tab.
        let (tx, ty) = rt.find("inspector-tab-Terminal").expect("Terminal tab");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.1);
        assert_eq!(rt.state.inspector_tab, InspectorTab::Terminal);
        assert!(rt.find("workbench-terminal-surface").is_some());
        let (nx, ny) = rt
            .find("term-new-tab-btn")
            .expect("New terminal tab button");
        rt.pointer_down(nx, ny);
        rt.pointer_up(nx, ny);
        rt.frame(0.15);
        assert!(rt
            .state
            .pending_commands
            .iter()
            .any(|cmd| matches!(cmd, UiCommand::CreateTerminal { .. })));

        // Switch to Browser -> emits RefreshPreview.
        let (px, py) = rt.find("inspector-tab-Browser").expect("Browser tab");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(0.2);
        assert_eq!(rt.state.inspector_tab, InspectorTab::Preview);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::RefreshPreview)
        ));

        // Switch to Tasks -> shows checklist items cleanly.
        let (kx, ky) = rt.find("inspector-tab-Tasks").expect("Tasks tab");
        rt.pointer_down(kx, ky);
        rt.pointer_up(kx, ky);
        rt.frame(0.25);
        assert_eq!(rt.state.inspector_tab, InspectorTab::Tasks);
        assert!(rt.find("task-task-1").is_some());
    }

    #[test]
    fn sidebar_folder_expand_and_independent_thread_delete_work() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1360.0, 1020.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Mitsuro is expanded by default, Atom-Wallet is collapsed.
        assert!(rt.find("thread-thread-liquid-glass").is_some());
        assert!(rt.find("thread-thread-atom-audit").is_none());

        // Clicking Atom-Wallet expands it cleanly.
        let (fx, fy) = rt
            .find("folder-toggle-Atom-Wallet")
            .expect("Atom-Wallet folder");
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

    #[test]
    fn inline_artifact_card_opens_loaded_artifact_and_emits_webview() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(0.6);

        let (ax, ay) = rt
            .find("inline-artifact-xml-t2-0")
            .expect("inline artifact card in demo turn t2");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.6);

        assert_eq!(rt.state.inspector_tab, InspectorTab::Artifacts);
        assert!(rt.state.inspector_wide);
        assert!(rt.state.active_artifact_record.is_some());
        assert!(rt.find("artifact-viewer-header").is_some());
        assert!(rt.find("artifact-open-webview-btn").is_some());

        let (wx, wy) = rt
            .find("artifact-open-webview-btn")
            .expect("WebView window button on loaded artifact");
        rt.pointer_down(wx, wy);
        rt.pointer_up(wx, wy);
        rt.frame(1.0 / 60.0);

        assert!(rt.state.pending_commands.iter().any(|cmd| matches!(
            cmd,
            UiCommand::OpenNativeWebView { html: Some(h), .. } if h.contains("Mitsuro Telemetry HUD")
        )));
    }

    #[test]
    fn terminal_tab_hosts_libghostty_surface_and_preview_launches_webview() {
        let mut state = MitsuroUiState::demo(false);
        state.inspector_tab = InspectorTab::Terminal;
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(0.6);

        assert!(rt.find("workbench-terminal-surface").is_some());
        let (cx, cy) = rt.find("term-ctrl-c-btn").expect("Ctrl+C button");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.pending_commands.iter().any(|cmd| matches!(
            cmd,
            UiCommand::TerminalInput { bytes, .. } if bytes == &vec![0x03]
        )));

        // Switch to Browser tab and verify quiet pop-out button
        let (px, py) = rt.find("inspector-tab-Browser").expect("Browser tab");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(0.6);

        let (bx, by) = rt
            .find("preview-open-webview-btn")
            .expect("Preview WebView window button");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(1.0 / 60.0);
        assert!(rt
            .state
            .pending_commands
            .iter()
            .any(|cmd| matches!(cmd, UiCommand::OpenNativeWebView { url: Some(_), .. })));
    }

    #[test]
    fn sidebar_and_workbench_dividers_drag_resize_panes() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);

        let init_sidebar = rt.state.sidebar.width();
        let (sx, sy) = rt
            .find("sidebar-resize-handle")
            .expect("sidebar drag handle");
        rt.pointer_down(sx, sy);
        rt.pointer_move(sx + 60.0, sy);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(sx + 60.0, sy);
        rt.frame(2.0 / 60.0);
        assert!(
            (rt.state.sidebar.width() - (init_sidebar + 60.0)).abs() <= 2.0,
            "sidebar should widen by ~60pt (got {}, expected {})",
            rt.state.sidebar.width(),
            init_sidebar + 60.0
        );

        let init_inspector = rt.state.inspector.width();
        let (ix, iy) = rt
            .find("inspector-resize-handle")
            .expect("inspector drag handle");
        rt.pointer_down(ix, iy);
        rt.pointer_move(ix - 120.0, iy);
        rt.frame(3.0 / 60.0);
        rt.pointer_up(ix - 120.0, iy);
        rt.frame(4.0 / 60.0);
        assert!(
            (rt.state.inspector.width() - (init_inspector + 120.0)).abs() <= 2.0,
            "inspector should widen by ~120pt when dragging left (got {}, expected {})",
            rt.state.inspector.width(),
            init_inspector + 120.0
        );
        assert!(rt.state.inspector_wide);
    }

    #[test]
    fn opencode_providers_render_in_settings_and_model_picker_with_brand_icons() {
        let mut state = MitsuroUiState::demo(false);
        for prov in &mut state.providers {
            if prov.id == "opencode_go" || prov.id == "opencode" {
                prov.configured = true;
                prov.has_api_key = true;
            }
        }
        state.models.push(crate::state::ModelOption {
            id: "glm-5.3".to_string(),
            display_name: "GLM 5.3".to_string(),
            provider: "OpenCode Go".to_string(),
            provider_id: "opencode_go".to_string(),
            key: None,
            context_window: 204_800,
            max_output: 131_072,
            supports_thinking: true,
            supported_reasoning_levels: vec![
                crate::state::ThinkingLevelUi::Low,
                crate::state::ThinkingLevelUi::Medium,
                crate::state::ThinkingLevelUi::High,
            ],
            default_reasoning_level: Some(crate::state::ThinkingLevelUi::Medium),
            reasoning_is_mandatory: false,
            reasoning_output_only: false,
            supports_fast_mode: false,
        });
        state.models.push(crate::state::ModelOption {
            id: "claude-opus-5-5".to_string(),
            display_name: "Claude Opus 5.5".to_string(),
            provider: "OpenCode Console".to_string(),
            provider_id: "opencode".to_string(),
            key: None,
            context_window: 200_000,
            max_output: 64_000,
            supports_thinking: true,
            supported_reasoning_levels: vec![
                crate::state::ThinkingLevelUi::Low,
                crate::state::ThinkingLevelUi::Medium,
                crate::state::ThinkingLevelUi::High,
            ],
            default_reasoning_level: Some(crate::state::ThinkingLevelUi::High),
            reasoning_is_mandatory: false,
            reasoning_output_only: false,
            supports_fast_mode: false,
        });

        let mut rt = Runtime::new(state, view, (1360.0, 1020.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Open Model Picker and verify OpenCode Go and OpenCode Console filter pills + selection.
        let (mx, my) = rt.find("composer-model-btn").expect("model picker button");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        rt.frame(0.016);
        rt.frame(0.6);

        let (gx, gy) = rt
            .find("provider-filter-OpenCode Go")
            .expect("OpenCode Go provider filter pill");
        assert!(rt.find("provider-filter-OpenCode Console").is_some());
        rt.pointer_down(gx, gy);
        rt.pointer_up(gx, gy);
        rt.frame(0.62);

        let (ox, oy) = rt
            .find("model-opt-opencode_go-glm-5.3")
            .expect("OpenCode Go glm-5.3 model option");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.65);
        assert_eq!(rt.state.active_model.as_deref(), Some("glm-5.3"));

        // Switch to Settings -> Providers via UI navigation and verify both OpenCode provider rows render.
        let (sx, sy) = rt
            .find("sidebar-settings-btn")
            .expect("sidebar settings button");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.68);
        assert_eq!(rt.state.active_surface, ActiveSurface::Settings);

        let (px, py) = rt
            .find("settings-tab-Providers")
            .expect("Providers tab in settings");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(0.72);
        assert_eq!(rt.state.settings_section, SettingsSection::Providers);
        assert!(rt.find("provider-row-opencode_go").is_some());
        assert!(rt.find("provider-row-opencode").is_some());
    }

    #[test]
    fn connection_settings_renders_remote_access_pairing_and_restart_controls() {
        let mut state = MitsuroUiState::demo(false);
        state.active_surface = ActiveSurface::Settings;
        state.settings_section = SettingsSection::Connection;
        state.server_runtime = crate::state::ServerRuntimeView {
            version: Some("0.10.1".to_string()),
            pid: Some(4242),
            active_agent_streams: 0,
            update_available_local: true,
            desktop_version: "0.11.0".to_string(),
            restarting: false,
        };
        state.server_access = Some(crate::state::ServerAccessView {
            local_url: "http://localhost:3000".to_string(),
            remote_access_enabled: true,
            remote_access_token_available: true,
            revealed_token: None,
            remote_launch_url: Some("https://honey-1.example.ts.net:8443".to_string()),
            tailscale_status: "available".to_string(),
            tailscale_url: Some("https://honey-1.example.ts.net:8443".to_string()),
            tailscale_detail: None,
        });

        let mut rt = Runtime::new(state, view, (1360.0, 1360.0), Env::new(true, 2.0));
        rt.frame(0.0);

        assert!(rt.find("settings-remote-access-row").is_some());
        assert!(rt.find("settings-tailscale-row").is_some());
        assert!(rt.find("settings-pairing-row").is_some());

        let (tx, ty) = rt
            .find("settings-remote-access-toggle")
            .expect("remote access toggle button");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.016);
        assert!(
            rt.state
                .pending_commands
                .contains(&UiCommand::SetRemoteAccess { enabled: false }),
            "expected SetRemoteAccess(false) command, got {:?}",
            rt.state.pending_commands
        );

        let (px, py) = rt
            .find("settings-copy-pairing-link")
            .expect("copy mobile pair link button");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(0.032);
        assert!(rt
            .state
            .pending_commands
            .contains(&UiCommand::CopyRemotePairingLink));

        let (rx, ry) = rt
            .find("settings-restart-server-btn")
            .expect("restart server button");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.048);
        assert!(rt
            .state
            .pending_commands
            .contains(&UiCommand::RestartLocalServer));
        assert!(rt.state.server_runtime.restarting);
    }

    #[test]
    fn connection_settings_renders_qr_code_and_approves_pending_device() {
        let mut state = MitsuroUiState::demo(false);
        state.active_surface = ActiveSurface::Settings;
        state.settings_section = SettingsSection::Connection;
        state.server_access = Some(crate::state::ServerAccessView {
            local_url: "http://localhost:3000".to_string(),
            remote_access_enabled: true,
            remote_access_token_available: true,
            revealed_token: None,
            remote_launch_url: Some("https://honey-1.example.ts.net:8443".to_string()),
            tailscale_status: "available".to_string(),
            tailscale_url: Some("https://honey-1.example.ts.net:8443".to_string()),
            tailscale_detail: None,
        });
        let uri = mitsuro_protocol::build_pairing_uri(
            "https://honey-1.example.ts.net:8443",
            &format!("mitsuro_pair_{}", "a".repeat(64)),
        );
        state.device_pairing = crate::state::DevicePairingView {
            active_invitation: Some(mitsuro_protocol::PairingInvitationDto {
                id: "inv-1".to_string(),
                secret: format!("mitsuro_pair_{}", "a".repeat(64)),
                origin: "https://honey-1.example.ts.net:8443".to_string(),
                expires_at: 9_999_999_999,
            }),
            active_qr: Some(mitsuro_protocol::QrMatrix::encode(&uri).expect("qr")),
            active_pair_uri: Some(uri),
            pending: vec![mitsuro_protocol::PendingDeviceDto {
                id: "inv-1".to_string(),
                name: "Galaxy Z Fold".to_string(),
                comparison_code: "482-917".to_string(),
                expires_at: 9_999_999_999,
            }],
            devices: vec![mitsuro_protocol::PairedDeviceDto {
                id: "dev-1".to_string(),
                name: "Jacob's Phone".to_string(),
                created_at: 1_700_000_000,
                expires_at: 1_800_000_000,
                revoked_at: None,
            }],
            loading: false,
            error: None,
        };

        let mut rt = Runtime::new(state, view, (1360.0, 1280.0), Env::new(true, 2.0));
        rt.frame(0.0);

        assert!(rt.find("settings-qr-card").is_some());
        let (ax, ay) = rt
            .find("settings-approve-pairing-inv-1")
            .expect("approve pending device button");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.016);
        assert!(rt
            .state
            .pending_commands
            .contains(&UiCommand::ApproveDevicePairing {
                invitation_id: "inv-1".to_string(),
            }));

        let (vx, vy) = rt
            .find("settings-revoke-device-dev-1")
            .expect("revoke paired device button");
        rt.pointer_down(vx, vy);
        rt.pointer_up(vx, vy);
        rt.frame(0.032);
        assert!(rt
            .state
            .pending_commands
            .contains(&UiCommand::RevokePairedDevice {
                device_id: "dev-1".to_string(),
            }));
    }

    #[test]
    fn subagent_dock_archive_inline_jump_and_amp_milestone_phases_work_end_to_end() {
        let state = MitsuroUiState::demo_subagents();
        let mut rt = Runtime::new(state, view, (1360.0, 960.0), Env::new(true, 2.0));
        rt.frame(0.0);

        // Local tool work phase renders inline while `spawn_agent` stays cleanly in the Subagent Dock.
        assert!(rt.find("activity-toggle-t-curr").is_some());
        assert!(rt.find("activity-toggle-t-curr::phase-1").is_none());

        // Subagent dock and jump-to-bottom pill live inline on the same horizontal row.
        let (dx, dy) = rt
            .find("subagent-dock-toggle")
            .expect("collapsed subagent dock");
        let (jx, jy) = rt
            .find("scroll-to-bottom-btn")
            .expect("inline jump-to-bottom pill");
        assert!(
            jx > dx,
            "jump-to-bottom should sit to the right of the subagent dock"
        );
        assert!(
            (jy - dy).abs() < 40.0,
            "jump-to-bottom should align inline with the subagent dock (dy={dy}, jy={jy})"
        );

        // Expanding the subagent dock shows the active subagent + collapsed archive toggle.
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(0.016);
        assert!(rt.state.subagent_dock_expanded);
        assert!(rt.find("subagent-row-child-live-1").is_some());
        assert!(rt.find("subagent-row-arch-child-old-1").is_none());

        // Expanding archive reveals prior-turn subagent.
        let (ax, ay) = rt
            .find("subagent-archive-toggle")
            .expect("previous subagents archive toggle");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(0.032);
        assert!(rt.state.subagent_archive_expanded);
        assert!(rt.find("subagent-row-arch-child-old-1").is_some());

        // Clicking an active subagent opens the dedicated subagent transcript view.
        let (sx, sy) = rt
            .find("subagent-row-child-live-1")
            .expect("active subagent row");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.048);
        assert!(rt.state.active_subagent.is_some());
        assert!(rt.find("subagent-workspace").is_some());
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::OpenSubagent { child_session_id, .. })
                if child_session_id == "child-live-1"
        ));

        // Clicking Back returns cleanly to the main thread.
        let (bx, by) = rt
            .find("subagent-back-btn")
            .expect("back to main thread button");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.064);
        assert!(rt.state.active_subagent.is_none());
        assert!(rt.find("main-workspace").is_some());
    }

    #[test]
    fn git_changes_ship_scope_toggle_and_init_repo_work_end_to_end() {
        // 1. Non-repo folder shows 1-click Initialize Git (main) button.
        let mut init_state = MitsuroUiState::new();
        init_state.active_directory = Some("/tmp/new-project".to_string());
        init_state.inspector_tab = InspectorTab::Changes;
        init_state.inspector.set_open(true);
        let mut init_rt = Runtime::new(init_state, view, (1360.0, 960.0), Env::new(true, 2.0));
        init_rt.frame(0.0);
        let (ix, iy) = init_rt
            .find("git-init-repo-btn")
            .expect("Initialize Git button should render when not in a repo");
        init_rt.pointer_down(ix, iy);
        init_rt.pointer_up(ix, iy);
        init_rt.frame(0.016);
        assert!(init_rt.state.pending_commands.contains(&UiCommand::InitGitRepo));

        // 2. Repo with uncommitted changes renders scope toggle, Ship panel, and submits direct-to-main ship.
        let mut state = MitsuroUiState::demo(false);
        state.inspector_tab = InspectorTab::Changes;
        state.inspector.set_open(true);
        state.pending_commands.clear();
        let mut rt = Runtime::new(state, view, (1360.0, 960.0), Env::new(true, 2.0));
        rt.frame(0.0);

        let (bx, by) = rt
            .find("git-scope-branch")
            .expect("Branch scope toggle button");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.016);
        assert!(rt.state.pending_commands.contains(&UiCommand::SetGitScope {
            scope: crate::state::GitDiffScopeUi::Branch,
        }));

        let (sx, sy) = rt
            .find("git-ship-toggle-btn")
            .expect("Ship toggle button");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.032);
        rt.frame(0.6);
        assert!(rt.state.git_ship_open);
        assert!(rt
            .state
            .pending_commands
            .contains(&UiCommand::DraftGitShipMessage));

        let (cx, cy) = rt
            .find("git-ship-confirm-btn")
            .expect("Ship confirm button");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.62);
        assert!(
            rt.state.pending_commands.iter().any(|c| matches!(
                c,
                UiCommand::ShipGitChanges {
                    mode_pr: false,
                    ..
                }
            )),
            "expected ShipGitChanges after clicking ({cx}, {cy}); got commands: {:?}, git_ship_open={}, git_ship_busy={}",
            rt.state.pending_commands,
            rt.state.git_ship_open,
            rt.state.git_ship_busy
        );
    }
}
