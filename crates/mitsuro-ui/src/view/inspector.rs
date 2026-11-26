//! Right-hand collapsible Inspector rail with Tasks, Schedules, and Git tabs.

use mitsuro_protocol::ThreadTaskStatusDto;
use rune::{El, ScrollSpec, col, el, icon, row, spacer, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
};

use crate::brand::{ICON_CLOCK, ICON_GIT, ICON_REFRESH, ICON_TASKS};
use crate::state::{ConnectionStatus, InspectorTab, MitsuroUiState, UiCommand};
use crate::tokens::MitsuroTokens;

pub(super) fn build_inspector(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let tab_bar = row()
        .key("inspector-tabs")
        .w_full()
        .gap(4.0)
        .px(3.0)
        .py(3.0)
        .radius(10.0)
        .fill(m.background)
        .border(1.0, m.border)
        .child(tab_button(
            "Tasks",
            &ICON_TASKS,
            s.inspector_tab == InspectorTab::Tasks,
            InspectorTab::Tasks,
            k,
            m,
        ))
        .child(tab_button(
            "Schedules",
            &ICON_CLOCK,
            s.inspector_tab == InspectorTab::Schedules,
            InspectorTab::Schedules,
            k,
            m,
        ))
        .child(tab_button(
            "Git",
            &ICON_GIT,
            s.inspector_tab == InspectorTab::Git,
            InspectorTab::Git,
            k,
            m,
        ));

    let body = match s.inspector_tab {
        InspectorTab::Tasks => build_tasks_tab(s, k, m),
        InspectorTab::Schedules => build_schedules_tab(s, k, m),
        InspectorTab::Git => build_git_tab(s, k, m),
    };

    let endpoint_label = match &s.connection {
        ConnectionStatus::Connected { server_url } => server_url.clone(),
        ConnectionStatus::Connecting => "Discovering local mitsuro serve…".to_string(),
        ConnectionStatus::Disconnected { reason } => reason.clone(),
    };

    col()
        .key("inspector-rail")
        .w_full()
        .h_full()
        .px(14.0)
        .py(14.0)
        .gap(14.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(tab_bar)
        .child(body)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(
            col()
                .w_full()
                .px(4.0)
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

fn tab_button(
    label: &'static str,
    glyph: &'static rune::Icon,
    active: bool,
    tab: InspectorTab,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    row()
        .key(format!("inspector-tab-{label}"))
        .role("button")
        .label(label)
        .grow(1.0)
        .h(28.0)
        .px(8.0)
        .radius(7.0)
        .gap(5.0)
        .center()
        .fill(if active {
            m.surface_strong
        } else {
            rune::Color::TRANSPARENT
        })
        .border(
            1.0,
            if active {
                m.glass_border_light
            } else {
                rune::Color::TRANSPARENT
            },
        )
        .hover(k.c.hover)
        .hit()
        .on_press(move |s: &mut MitsuroUiState| {
            s.inspector_tab = tab;
            if tab == InspectorTab::Git {
                s.emit(UiCommand::RefreshGit);
            }
        })
        .child(icon(glyph, 13.0).color(if active {
            m.pulse
        } else {
            m.muted_foreground
        }))
        .child(
            text(label)
                .font(if active {
                    k.ty.small_medium
                } else {
                    k.ty.small
                })
                .color(if active {
                    m.foreground
                } else {
                    m.muted_foreground
                }),
        )
}

fn inspector_panel(
    title: &'static str,
    glyph: &'static rune::Icon,
    action: Option<El>,
    body: El,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let mut header = row()
        .w_full()
        .px(14.0)
        .py(11.0)
        .gap(8.0)
        .center_y()
        .child(icon(glyph, 14.0).color(m.muted_foreground))
        .child(text(title).font(k.ty.ui_medium).color(m.foreground))
        .child(spacer());

    if let Some(act) = action {
        header = header.child(act);
    }

    col()
        .w_full()
        .radius(12.0)
        .fill(m.surface)
        .border(1.0, m.border)
        .child(header)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(col().w_full().padding(14.0).gap(10.0).child(body))
}

fn build_tasks_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let content = if s.tasks.is_empty() {
        text("No active checklist items on this thread.")
            .font(k.ty.text_small)
            .color(m.muted_foreground)
            .wrap()
    } else {
        let mut rows = col().w_full().gap(10.0);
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
                    .gap(10.0)
                    .center_y()
                    .child(el().size(7.0, 7.0).radius(4.0).fill(dot_color))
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
        rows
    };

    inspector_panel("Thread Tasks", &ICON_TASKS, None, content, k, m)
}

fn build_schedules_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let content = if s.schedules.is_empty() {
        text("No scheduled background runs configured.")
            .font(k.ty.text_small)
            .color(m.muted_foreground)
            .wrap()
    } else {
        let mut rows = col().w_full().gap(10.0);
        for sched in &s.schedules {
            let run_id = sched.id.clone();
            let toggle_id = sched.id.clone();
            let is_paused = sched.status.eq_ignore_ascii_case("paused");
            rows = rows.child(
                col()
                    .key(format!("sched-{}", sched.id))
                    .w_full()
                    .padding(10.0)
                    .radius(10.0)
                    .fill(m.background)
                    .border(1.0, m.border)
                    .gap(8.0)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .gap(8.0)
                            .child(
                                text(sched.name.clone())
                                    .font(k.ty.ui_medium)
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
                                    .control_size(ControlSize::Regular)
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
                                    .control_size(ControlSize::Regular)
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
        rows
    };

    inspector_panel("Schedules", &ICON_CLOCK, None, content, k, m)
}

fn build_git_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let refresh_btn = IconButton::new(&ICON_REFRESH)
        .label("Refresh git status")
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshGit))
        .build(k);

    let content = if !s.git.in_repo {
        text("Select a workspace project to inspect git changes.")
            .font(k.ty.text_small)
            .color(m.muted_foreground)
            .wrap()
    } else {
        let mut inner = col().w_full().gap(10.0);
        if let Some(ref branch) = s.git.branch {
            inner = inner.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(icon(&ICON_GIT, 14.0).color(m.pulse))
                    .child(text(branch.clone()).font(k.ty.mono).color(m.foreground))
                    .child(spacer())
                    .child(
                        Badge::new(format!("{} files", s.git.files.len()))
                            .variant(BadgeVariant::Subtle)
                            .build(k),
                    ),
            );
        }
        if s.git.files.is_empty() {
            inner = inner.child(
                text("Working tree clean.")
                    .font(k.ty.text_small)
                    .color(m.muted_foreground),
            );
        } else {
            for f in &s.git.files {
                inner = inner.child(
                    row()
                        .key(format!("git-file-{}", f.path))
                        .w_full()
                        .px(10.0)
                        .py(7.0)
                        .radius(9.0)
                        .fill(m.background)
                        .border(1.0, m.border)
                        .gap(8.0)
                        .center_y()
                        .child(
                            Badge::new(f.status.clone())
                                .variant(BadgeVariant::Neutral)
                                .build(k),
                        )
                        .child(
                            text(f.path.clone())
                                .font(k.ty.mono)
                                .color(m.foreground)
                                .truncate()
                                .grow(1.0),
                        )
                        .child(
                            text(format!("+{} -{}", f.additions, f.deletions))
                                .font(k.ty.small)
                                .color(m.muted_foreground),
                        ),
                );
            }
        }
        inner
    };

    inspector_panel("Git Status", &ICON_GIT, Some(refresh_btn), content, k, m)
}
