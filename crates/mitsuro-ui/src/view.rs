//! Responsive Mitsuro workspace view built on Rune + `rune-kit` + WGSL Liquid Glass.
//!
//! Automatically adapts between a 3-pane desktop `SplitView` (`width >= 820 pt`)
//! and a single-column mobile-ready drawer shell (`width < 820 pt`), keeping the
//! floating Liquid Glass composer pill pinned over the scrolling transcript so
//! messages refract smoothly beneath it.

use mitsuro_protocol::ThreadTaskStatusDto;
use rune::{
    Color, Cx, El, Key, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, icon, row, spacer, text,
    text_input,
};
use rune_kit::shell::RowStatus;
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Card, ControlSize, Divider, IconButton,
    IconButtonVariant, Kit, Markdown, Sidebar, SidebarRow, SidebarSection, Spinner, SplitView,
    TextInput, Toolbar,
};

use crate::brand::{
    ICON_CLOCK, ICON_FOLDER, ICON_PLUS, ICON_SEND, ICON_SHIELD, ICON_STOP, ICON_SYSTEM,
    ICON_TASKS, ICON_THEME, ICON_THREAD, MITSURO_HEX_MARK,
};
use crate::liquid_glass::{
    COMPOSER_CORNER_RADIUS, LiquidGlassKind, ambient_brand_glow, liquid_glass_backdrop,
    pulse_beam_ring,
};
use crate::state::{
    ChatTurn, ConnectionStatus, MitsuroUiState, PendingApprovalView, PermissionModeUi,
    ToolCallStatus, ToolCallView, TurnRole, UiCommand,
};
use crate::tokens::{MitsuroTokens, kit};

/// Breakpoint below which the desktop `SplitView` collapses to a mobile-ready
/// single-column workspace with a floating drawer.
pub const COMPACT_BREAKPOINT: f32 = 820.0;

/// Floating composer clearance at the bottom of the transcript scroll view.
const COMPOSER_CLEARANCE: f32 = 128.0;

/// Root Mitsuro view function (`AppSpec::new(..., view)`).
pub fn view(s: &MitsuroUiState, cx: &mut Cx<MitsuroUiState>) -> El {
    let dark = s.dark_override.unwrap_or_else(|| cx.system_dark());
    let k = kit(dark);
    let m = MitsuroTokens::for_appearance(dark);
    let compact = cx
        .layout_size("mitsuro-root")
        .is_some_and(|[w, _]| w > 0.0 && w < COMPACT_BREAKPOINT);

    cx.foreground(m.foreground);
    cx.focus_ring(1.5, 1.0, m.pulse);

    let main_pane = build_main_pane(s, k, m, compact);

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
                .w(284.0)
                .fill(m.surface)
                .border(1.0, m.border)
                .child(build_sidebar(s, k, m));
            stack = stack.child(scrim).child(drawer);
        }
        stack
    } else {
        SplitView::new(main_pane)
            .sidebar(
                &s.sidebar,
                |s: &mut MitsuroUiState| &mut s.sidebar,
                build_sidebar(s, k, m),
            )
            .inspector(
                &s.inspector,
                |s: &mut MitsuroUiState| &mut s.inspector,
                build_inspector(s, k, m),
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
    let active_title = s
        .active_thread_id
        .as_deref()
        .and_then(|id| s.threads.iter().find(|t| t.id == id))
        .map(|t| t.title.clone())
        .unwrap_or_else(|| "New Thread".to_string());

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
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.compact_drawer_open = !s.compact_drawer_open
                    })
                    .build(k)
                    .key("toolbar-nav-toggle"),
            )
            .leading(icon(&MITSURO_HEX_MARK, 16.0).color(m.brass))
            .title(active_title);
    } else {
        tb = tb
            .leading(
                row()
                    .key("toolbar-project")
                    .gap(6.0)
                    .center_y()
                    .child(icon(&MITSURO_HEX_MARK, 16.0).color(m.brass))
                    .child(
                        Badge::new(project_name)
                            .variant(BadgeVariant::Neutral)
                            .build(k),
                    ),
            )
            .title(active_title);

        if let Some(ref model) = s.active_model {
            tb = tb.trailing(
                text(model.clone())
                    .key("toolbar-model")
                    .font(k.ty.small_medium)
                    .color(m.muted_foreground)
                    .truncate(),
            );
        }
    }

    let perm_variant = match s.permission_mode {
        PermissionModeUi::Supervised => ButtonVariant::GhostMuted,
        PermissionModeUi::Autonomous => ButtonVariant::Warning,
    };

    if compact {
        tb = tb.trailing(
            IconButton::new(&ICON_SHIELD)
                .label(s.permission_mode.label())
                .variant(match s.permission_mode {
                    PermissionModeUi::Supervised => IconButtonVariant::Ghost,
                    PermissionModeUi::Autonomous => IconButtonVariant::Neutral,
                })
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    let next = s.permission_mode.toggled();
                    s.permission_mode = next;
                    s.emit(UiCommand::SetPermissionMode { mode: next });
                })
                .build(k)
                .key("toolbar-permission-mode"),
        );
    } else {
        tb = tb.trailing(
            Button::new(s.permission_mode.label())
                .icon(&ICON_SHIELD)
                .variant(perm_variant)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    let next = s.permission_mode.toggled();
                    s.permission_mode = next;
                    s.emit(UiCommand::SetPermissionMode { mode: next });
                })
                .build(k)
                .key("toolbar-permission-mode"),
        );
    }

    tb = tb.trailing(
        IconButton::new(&ICON_THEME)
            .label("Toggle dark or light appearance")
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .on_press(move |s: &mut MitsuroUiState| {
                let currently_dark = s.dark_override.unwrap_or(m.dark);
                s.dark_override = Some(!currently_dark);
            })
            .build(k)
            .key("toolbar-theme-toggle"),
    );

    if !compact {
        tb = tb.trailing(
            IconButton::new(&ICON_TASKS)
                .label("Toggle tasks and schedules inspector")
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

    tb
}

fn build_sidebar(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let (status_color, status_text) = match &s.connection {
        ConnectionStatus::Connected { .. } => (m.success, "Server connected"),
        ConnectionStatus::Connecting => (m.brass, "Connecting server…"),
        ConnectionStatus::Disconnected { .. } => (m.error, "Server offline"),
    };

    let brand_bar = row()
        .key("sidebar-brand")
        .w_full()
        .px(6.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .child(icon(&MITSURO_HEX_MARK, 18.0).color(m.pulse))
        .child(
            text("Mitsuro")
                .font(TextStyle::new(14.5, 650.0))
                .color(m.foreground),
        )
        .child(spacer())
        .child(
            IconButton::new(&ICON_PLUS)
                .label("New thread")
                .variant(IconButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    let project_id = s.selected_project_id.clone();
                    s.active_thread_id = None;
                    s.turns.clear();
                    s.tasks.clear();
                    s.queued_inputs.clear();
                    s.pending_approval = None;
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::NewThread { project_id });
                })
                .build(k),
        );

    let search_bar = TextInput::new(&s.search_input)
        .placeholder("Search threads (FTS5)…")
        .leading_icon(k.glyph.search)
        .on_edit(|s: &mut MitsuroUiState| &mut s.search_input)
        .on_submit(|s: &mut MitsuroUiState, _| {
            let q = s.search_input.text.trim().to_string();
            s.emit(UiCommand::SearchThreads { query: q });
        })
        .build(k)
        .key("sidebar-search");

    // Projects section
    let mut projects_section = SidebarSection::new("Projects")
        .key("section-projects")
        .count(s.projects.len());
    for project in &s.projects {
        let pid = project.id.clone();
        let selected = s.selected_project_id.as_deref() == Some(project.id.as_str());
        let glyph = if project.is_system {
            &ICON_SYSTEM
        } else {
            &ICON_FOLDER
        };
        let row_el = SidebarRow::new(project.name.clone())
            .icon(glyph)
            .badge(project.thread_count.to_string())
            .selected(selected)
            .on_select(move |s: &mut MitsuroUiState, _| {
                s.selected_project_id = Some(pid.clone());
                s.emit(UiCommand::SelectProject {
                    project_id: Some(pid.clone()),
                });
            })
            .build(k)
            .key(format!("project-{}", project.id));
        projects_section = projects_section.row(row_el);
    }

    // Threads section
    let visible = s.visible_threads();
    let mut threads_section = SidebarSection::new("Threads")
        .key("section-threads")
        .count(visible.len());
    for thread in visible {
        let tid = thread.id.clone();
        let selected = s.active_thread_id.as_deref() == Some(thread.id.as_str());
        let mut row_builder = SidebarRow::new(thread.title.clone())
            .icon(&ICON_THREAD)
            .detail(thread.updated_at.clone())
            .selected(selected)
            .on_select(move |s: &mut MitsuroUiState, _| {
                s.active_thread_id = Some(tid.clone());
                s.compact_drawer_open = false;
                s.emit(UiCommand::SelectThread {
                    session_id: tid.clone(),
                });
            });
        if thread.agent_state == "streaming" || thread.agent_state == "tool_executing" {
            row_builder = row_builder.status(RowStatus::Busy);
        } else if thread.agent_state == "awaiting_input" {
            row_builder = row_builder.status(RowStatus::Attention);
        }
        threads_section = threads_section.row(row_builder.build(k).key(format!("thread-{}", thread.id)));
    }

    let mut sidebar = Sidebar::new()
        .label("Projects and threads")
        .header(brand_bar)
        .header(search_bar)
        .section(projects_section)
        .section(threads_section);

    if !s.search_hits.is_empty() {
        let mut hits_section = SidebarSection::new("Search Results")
            .key("section-search-hits")
            .count(s.search_hits.len());
        for hit in &s.search_hits {
            let sid = hit.session_id.clone();
            let hit_row = SidebarRow::new(hit.session_title.clone())
                .subtitle(hit.snippet.clone())
                .selected(s.active_thread_id.as_deref() == Some(hit.session_id.as_str()))
                .on_select(move |s: &mut MitsuroUiState, _| {
                    s.active_thread_id = Some(sid.clone());
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::SelectThread {
                        session_id: sid.clone(),
                    });
                })
                .build(k)
                .key(format!("hit-{}-{}", hit.session_id, hit.message_id));
            hits_section = hits_section.row(hit_row);
        }
        sidebar = sidebar.section(hits_section);
    }

    let footer = row()
        .key("sidebar-status")
        .w_full()
        .px(6.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .child(el().size(7.0, 7.0).radius(4.0).fill(status_color))
        .child(
            text(status_text)
                .font(k.ty.small)
                .color(m.muted_foreground)
                .truncate(),
        );

    sidebar.footer(footer).build(k)
}

fn build_main_pane(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens, compact: bool) -> El {
    let side_pad = if compact { 14.0 } else { 28.0 };

    let transcript_body = if s.turns.is_empty() {
        build_empty_hero(k, m)
    } else {
        let mut list = col()
            .key("transcript-turns")
            .w_full()
            .max_w(820.0)
            .pt(20.0)
            .pb(COMPOSER_CLEARANCE)
            .px(side_pad)
            .gap(16.0);

        for turn in &s.turns {
            list = list.child(build_turn_card(turn, k, m));
        }

        if !s.queued_inputs.is_empty() {
            let mut queue_row = col().key("queued-inputs").w_full().gap(6.0);
            queue_row = queue_row.child(
                text(format!("Queued follow-ups ({})", s.queued_inputs.len()))
                    .font(k.ty.small_medium)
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
                        .px(12.0)
                        .py(8.0)
                        .radius(12.0)
                        .fill(m.thinking_bg)
                        .border(1.0, m.glass_border)
                        .child(text(preview).font(k.ty.text_small).color(m.foreground).wrap()),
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

    // Floating bottom stack (status/approval card + WGSL Liquid Glass composer pill)
    // pinned over the transcript so content scrolls and refracts underneath.
    let mut floating_bottom = col()
        .key("floating-composer-dock")
        .pin(Some(side_pad), None, Some(side_pad), Some(22.0))
        .items_center()
        .gap(10.0);

    if let Some(ref banner) = s.status_banner {
        floating_bottom = floating_bottom.child(
            row()
                .key("status-banner")
                .w_full()
                .max_w(780.0)
                .px(14.0)
                .py(8.0)
                .radius(12.0)
                .fill(k.c.danger.bg)
                .border(1.0, k.c.danger.border)
                .child(text(banner.clone()).font(k.ty.text_small).color(k.c.danger.fg).wrap()),
        );
    }

    if let Some(ref approval) = s.pending_approval {
        floating_bottom = floating_bottom.child(build_approval_glass_card(approval, k, m));
    }

    floating_bottom = floating_bottom.child(build_liquid_glass_composer(s, k, m));

    el().key("main-workspace")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(transcript_body)
        .child(floating_bottom)
}

fn build_empty_hero(k: &Kit, m: MitsuroTokens) -> El {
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

    let badge = el()
        .key("hero-mark-wrap")
        .size(64.0, 64.0)
        .center()
        .child(ambient_brand_glow("hero-glow", 0.55))
        .child(
            el().size(56.0, 56.0)
                .radius(18.0)
                .fill(m.surface_elevated)
                .border(1.0, m.glass_border_light)
                .center()
                .child(icon(&MITSURO_HEX_MARK, 30.0).color(m.pulse)),
        );

    col()
        .key("empty-hero")
        .w_full()
        .h_full()
        .pb(COMPOSER_CLEARANCE)
        .px(24.0)
        .center()
        .gap(14.0)
        .child(badge)
        .child(
            text("Mitsuro")
                .font(TextStyle::new(22.0, 620.0))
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
                    .max_w(620.0)
                    .shrink()
                    .min_w(0.0)
                    .px(15.0)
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
                .px(16.0)
                .py(14.0)
                .radius(16.0)
                .fill(m.assistant_card_bg)
                .border(1.0, m.border)
                .gap(10.0);

            if let Some(ref thinking) = turn.thinking {
                if !thinking.trim().is_empty() {
                    body = body.child(
                        col()
                            .key(format!("thinking-{}", turn.id))
                            .w_full()
                            .px(12.0)
                            .py(8.0)
                            .radius(10.0)
                            .fill(m.thinking_bg)
                            .gap(4.0)
                            .child(
                                text("Thinking")
                                    .font(k.ty.small_medium)
                                    .color(m.thinking),
                            )
                            .child(
                                text(thinking.clone())
                                    .font(k.ty.text_small)
                                    .color(m.muted_foreground)
                                    .wrap(),
                            ),
                    );
                }
            }

            if !turn.tools.is_empty() {
                let mut tool_list = col().key(format!("tools-{}", turn.id)).w_full().gap(6.0);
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
                        .gap(8.0)
                        .center_y()
                        .child(Spinner::new().size(14.0).color(m.pulse).build(k))
                        .child(
                            text("Thinking…")
                                .font(k.ty.text_small)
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
        .px(11.0)
        .py(7.0)
        .radius(10.0)
        .fill(m.surface)
        .border(1.0, m.border)
        .gap(8.0)
        .center_y()
        .child(el().size(6.0, 6.0).radius(3.0).fill(accent_color))
        .child(
            text(tool.name.clone())
                .font(k.ty.mono)
                .color(m.foreground),
        )
        .child(
            text(tool.summary.clone())
                .font(k.ty.small)
                .color(m.muted_foreground)
                .truncate()
                .grow(1.0),
        )
        .child(Badge::new(status_label).variant(status_badge).build(k))
}

fn build_approval_glass_card(
    approval: &PendingApprovalView,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let sid_approve = approval.session_id.clone();
    let cid_approve = approval.tool_call_id.clone();
    let sid_deny = approval.session_id.clone();
    let cid_deny = approval.tool_call_id.clone();

    el().key("approval-glass-card")
        .w_full()
        .max_w(780.0)
        .radius(16.0)
        .child(liquid_glass_backdrop(
            "approval-glass-bg",
            LiquidGlassKind::Card,
            m.dark,
            16.0,
        ))
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(12.0)
                .center_y()
                .child(icon(&ICON_SHIELD, 18.0).color(m.brass))
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(
                            text(format!("Approval required: {}", approval.tool_name))
                                .font(k.ty.ui_medium)
                                .color(m.foreground),
                        )
                        .child(
                            text(approval.summary.clone())
                                .font(k.ty.small)
                                .color(m.muted_foreground)
                                .truncate(),
                        ),
                )
                .child(
                    Button::new("Deny")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Regular)
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.pending_approval = None;
                            s.emit(UiCommand::ApproveTool {
                                session_id: sid_deny.clone(),
                                tool_call_id: cid_deny.clone(),
                                approved: false,
                            });
                        })
                        .build(k),
                )
                .child(
                    Button::new("Approve")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Regular)
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.pending_approval = None;
                            s.emit(UiCommand::ApproveTool {
                                session_id: sid_approve.clone(),
                                tool_call_id: cid_approve.clone(),
                                approved: true,
                            });
                        })
                        .build(k),
                ),
        )
}

fn build_liquid_glass_composer(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let field = text_input(&s.composer, k.ty.body)
        .key("composer-input")
        .grow(1.0)
        .min_w(0.0)
        .min_h(28.0)
        .max_h(120.0)
        .color(m.foreground)
        .placeholder(
            if s.is_streaming {
                "Queue a follow-up…"
            } else {
                "Ask Mitsuro anything…"
            },
            m.muted_foreground.alpha(0.72),
        )
        .caret(m.pulse, k.selection())
        .on_edit(|s: &mut MitsuroUiState| &mut s.composer)
        .on_input_key(|s: &mut MitsuroUiState, ev: &KeyEvent, _: &mut Tx| {
            if matches!(ev.key, Key::Enter) && !ev.mods.shift {
                s.submit_composer();
                return true;
            }
            if matches!(ev.key, Key::Escape) && s.is_streaming {
                if let Some(sid) = s.active_thread_id.clone() {
                    s.emit(UiCommand::CancelStream { session_id: sid });
                }
                return true;
            }
            false
        });

    let action_btn = if s.is_streaming && s.composer.text.trim().is_empty() {
        row()
            .key("composer-stop-btn")
            .role("button")
            .label("Stop generation")
            .size(36.0, 36.0)
            .radius(18.0)
            .center()
            .fill(m.error)
            .hit()
            .on_press(|s: &mut MitsuroUiState| {
                if let Some(sid) = s.active_thread_id.clone() {
                    s.emit(UiCommand::CancelStream { session_id: sid });
                }
            })
            .child(icon(&ICON_STOP, 15.0).color(m.on_accent))
    } else {
        let can_send = !s.composer.text.trim().is_empty();
        row()
            .key("composer-send-btn")
            .role("button")
            .label("Send message")
            .size(36.0, 36.0)
            .radius(18.0)
            .center()
            .fill(if can_send {
                m.accent
            } else {
                m.surface_strong
            })
            .border(
                1.0,
                if can_send {
                    m.pulse.alpha(0.55)
                } else {
                    m.border
                },
            )
            .hit()
            .on_press(|s: &mut MitsuroUiState| s.submit_composer())
            .child(
                icon(&ICON_SEND, 16.0).color(if can_send {
                    m.on_accent
                } else {
                    m.muted_foreground
                }),
            )
    };

    let mut shell = el()
        .key("composer-liquid-glass")
        .w_full()
        .max_w(780.0)
        .radius(COMPOSER_CORNER_RADIUS)
        .child(liquid_glass_backdrop(
            "composer-glass-layer",
            LiquidGlassKind::Bar,
            m.dark,
            COMPOSER_CORNER_RADIUS,
        ));

    if s.is_streaming {
        shell = shell.child(pulse_beam_ring(
            "composer-pulse-beam",
            COMPOSER_CORNER_RADIUS,
            1.1,
        ));
    }

    shell.child(
        row()
            .key("composer-inner")
            .w_full()
            .pl(16.0)
            .pr(10.0)
            .py(10.0)
            .gap(10.0)
            .items_end()
            .child(field)
            .child(action_btn),
    )
}

fn build_inspector(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut tasks_card = Card::new()
        .title("Thread Tasks", Some(&ICON_TASKS))
        .accent(m.pulse);

    if s.tasks.is_empty() {
        tasks_card = tasks_card.description("No active checklist items on this thread.");
    } else {
        let mut rows = col().w_full().gap(6.0);
        for task in &s.tasks {
            let (dot_color, badge_label, badge_var) = match task.status {
                ThreadTaskStatusDto::Completed => (m.success, "done", BadgeVariant::Subtle),
                ThreadTaskStatusDto::InProgress => (m.pulse, "active", BadgeVariant::Accent),
                ThreadTaskStatusDto::Skipped => (m.muted_foreground, "skip", BadgeVariant::Subtle),
                ThreadTaskStatusDto::Pending => (m.brass, "todo", BadgeVariant::Neutral),
            };
            rows = rows.child(
                row()
                    .key(format!("task-{}", task.id))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(el().size(6.0, 6.0).radius(3.0).fill(dot_color))
                    .child(
                        text(task.title.clone())
                            .font(k.ty.text_small)
                            .color(m.foreground)
                            .wrap()
                            .grow(1.0),
                    )
                    .child(Badge::new(badge_label).variant(badge_var).build(k)),
            );
        }
        tasks_card = tasks_card.child(rows);
    }

    let mut sched_card = Card::new()
        .title("Schedules", Some(&ICON_CLOCK))
        .accent(m.brass);

    if s.schedules.is_empty() {
        sched_card = sched_card.description("No scheduled background runs configured.");
    } else {
        let mut rows = col().w_full().gap(8.0);
        for sched in &s.schedules {
            let run_id = sched.id.clone();
            let toggle_id = sched.id.clone();
            let is_paused = sched.status.eq_ignore_ascii_case("paused");
            rows = rows.child(
                col()
                    .key(format!("sched-{}", sched.id))
                    .w_full()
                    .padding(8.0)
                    .radius(10.0)
                    .fill(m.surface)
                    .border(1.0, m.border)
                    .gap(6.0)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .gap(6.0)
                            .child(
                                text(sched.name.clone())
                                    .font(k.ty.text_small_medium)
                                    .color(m.foreground)
                                    .truncate()
                                    .grow(1.0),
                            )
                            .child(
                                Badge::new(sched.status.clone())
                                    .variant(if is_paused {
                                        BadgeVariant::Neutral
                                    } else {
                                        BadgeVariant::Accent
                                    })
                                    .build(k),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .child(
                                Button::new("Run now")
                                    .variant(ButtonVariant::Neutral)
                                    .control_size(ControlSize::Small)
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        s.emit(UiCommand::RunSchedule {
                                            schedule_id: run_id.clone(),
                                        });
                                    })
                                    .build(k),
                            )
                            .child(
                                Button::new(if is_paused { "Resume" } else { "Pause" })
                                    .variant(ButtonVariant::GhostMuted)
                                    .control_size(ControlSize::Small)
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        s.emit(UiCommand::ToggleSchedulePause {
                                            schedule_id: toggle_id.clone(),
                                            pause: !is_paused,
                                        });
                                    })
                                    .build(k),
                            ),
                    ),
            );
        }
        sched_card = sched_card.child(rows);
    }

    let endpoint_label = match &s.connection {
        ConnectionStatus::Connected { server_url } => server_url.clone(),
        ConnectionStatus::Connecting => "Discovering local mitsuro serve…".to_string(),
        ConnectionStatus::Disconnected { reason } => reason.clone(),
    };

    col()
        .key("inspector-rail")
        .w_full()
        .h_full()
        .px(12.0)
        .py(12.0)
        .gap(12.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(tasks_card.build(k))
        .child(sched_card.build(k))
        .child(Divider::horizontal().build(k))
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text("Server Authority")
                        .font(k.ty.small_medium)
                        .color(m.muted_foreground),
                )
                .child(
                    text(endpoint_label)
                        .font(k.ty.mono)
                        .color(m.foreground)
                        .wrap(),
                ),
        )
}

#[cfg(test)]
mod tests {
    use rune::render::{KIND_BACKDROP_BLUR, KIND_EFFECT};
    use rune::{Env, Runtime};

    use super::*;

    #[test]
    fn desktop_demo_emits_liquid_glass_and_handles_interactions() {
        let state = MitsuroUiState::demo(false);
        let mut rt = Runtime::new(state, view, (1280.0, 800.0), Env::new(true, 2.0));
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

        assert!(
            effect_count >= 1,
            "Liquid Glass composer must emit a rune-fx effect slot"
        );
        assert!(
            blur_count >= 1,
            "Liquid Glass composer must keep backdrop_blur fallback"
        );

        // Clicking Supervised toggles permission mode to YOLO and emits UiCommand.
        let (x, y) = rt
            .find("toolbar-permission-mode")
            .expect("permission mode button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.permission_mode, PermissionModeUi::Autonomous);
        assert!(matches!(
            rt.state.pending_commands.last(),
            Some(UiCommand::SetPermissionMode {
                mode: PermissionModeUi::Autonomous
            })
        ));
    }

    #[test]
    fn streaming_state_mounts_violet_pulse_beam_effect() {
        let idle = MitsuroUiState::demo(false);
        let mut rt_idle = Runtime::new(idle, view, (1280.0, 800.0), Env::new(true, 2.0));
        rt_idle.frame(0.0);
        let idle_fx = rt_idle
            .instances
            .iter()
            .filter(|i| i.params[1] == KIND_EFFECT)
            .count();

        let streaming = MitsuroUiState::demo(true);
        let mut rt_stream = Runtime::new(streaming, view, (1280.0, 800.0), Env::new(true, 2.0));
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
        // Frame 0 measures `mitsuro-root`; frame 1 reads layout_size and applies compact shell.
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        assert!(
            rt.find("toolbar-nav-toggle").is_some(),
            "compact viewport (< 820 pt) must show mobile navigation drawer button"
        );
    }
}
