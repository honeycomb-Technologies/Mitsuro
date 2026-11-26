//! Projects & Threads navigation sidebar with FTS5 search, project creation, and Settings access.

use rune::{El, TextStyle, col, el, icon, row, spacer, text};
use rune_kit::shell::RowStatus;
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Sidebar, SidebarRow,
    SidebarSection, TextInput,
};

use crate::brand::{
    ICON_FOLDER, ICON_PLUS, ICON_SETTINGS, ICON_SYSTEM, ICON_THREAD, ICON_TRASH, MITSURO_HEX_MARK,
};
use crate::state::{ActiveSurface, ConnectionStatus, MitsuroUiState, UiCommand};
use crate::tokens::MitsuroTokens;

pub(super) fn build_sidebar(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let (status_color, status_text) = match &s.connection {
        ConnectionStatus::Connected { .. } => (m.success, "Connected"),
        ConnectionStatus::Connecting => (m.brass, "Connecting…"),
        ConnectionStatus::Disconnected { .. } => (m.error, "Offline"),
    };

    let brand_bar = row()
        .key("sidebar-brand")
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(9.0)
        .center_y()
        .child(icon(&MITSURO_HEX_MARK, 18.0).color(m.brass))
        .child(
            text("Mitsuro")
                .font(TextStyle::new(16.5, 640.0))
                .color(m.foreground),
        )
        .child(spacer())
        .child(
            IconButton::new(&ICON_PLUS)
                .label("New thread")
                .variant(IconButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| {
                    let project_id = s.selected_project_id.clone();
                    s.active_surface = ActiveSurface::Workspace;
                    s.active_thread_id = None;
                    s.turns.clear();
                    s.tasks.clear();
                    s.queued_inputs.clear();
                    s.pending_approval = None;
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::NewThread { project_id });
                })
                .build(k)
                .key("sidebar-new-thread"),
        );

    let search_bar = TextInput::new(&s.search_input)
        .placeholder("Search threads (FTS5)…")
        .leading_icon(k.glyph.search)
        .large()
        .on_edit(|s: &mut MitsuroUiState| &mut s.search_input)
        .on_submit(|s: &mut MitsuroUiState, _| {
            let q = s.search_input.text.trim().to_string();
            s.emit(UiCommand::SearchThreads { query: q });
        })
        .build(k)
        .key("sidebar-search");

    // Projects section with "+ Add" action and "All Projects" option
    let add_proj_btn = IconButton::new(&ICON_PLUS)
        .label("Add project")
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut MitsuroUiState| s.adding_project = !s.adding_project)
        .build(k)
        .key("sidebar-add-project-toggle");

    let mut projects_section = SidebarSection::new("Projects")
        .key("section-projects")
        .count(s.projects.len())
        .action(add_proj_btn);

    // "All Projects" filter row
    let all_selected = s.selected_project_id.is_none();
    projects_section = projects_section.row(
        SidebarRow::new("All Projects")
            .height(34.0)
            .icon(&ICON_FOLDER)
            .badge(s.threads.len().to_string())
            .selected(all_selected)
            .on_select(|s: &mut MitsuroUiState, _| {
                s.active_surface = ActiveSurface::Workspace;
                s.selected_project_id = None;
                s.emit(UiCommand::SelectProject { project_id: None });
            })
            .build(k)
            .key("project-all"),
    );

    for project in &s.projects {
        let pid = project.id.clone();
        let selected = s.selected_project_id.as_deref() == Some(project.id.as_str());
        let glyph = if project.is_system {
            &ICON_SYSTEM
        } else {
            &ICON_FOLDER
        };
        let row_el = SidebarRow::new(project.name.clone())
            .height(34.0)
            .icon(glyph)
            .badge(project.thread_count.to_string())
            .selected(selected)
            .on_select(move |s: &mut MitsuroUiState, _| {
                s.active_surface = ActiveSurface::Workspace;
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
        let delete_tid = thread.id.clone();
        let selected = s.active_thread_id.as_deref() == Some(thread.id.as_str());
        let delete_btn = IconButton::new(&ICON_TRASH)
            .label("Delete thread")
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut MitsuroUiState| {
                s.threads.retain(|t| t.id != delete_tid);
                if s.active_thread_id.as_deref() == Some(delete_tid.as_str()) {
                    s.active_thread_id = None;
                    s.turns.clear();
                }
                s.emit(UiCommand::DeleteThread {
                    session_id: delete_tid.clone(),
                });
            })
            .build(k);

        let mut row_builder = SidebarRow::new(thread.title.clone())
            .height(38.0)
            .icon(&ICON_THREAD)
            .detail(thread.updated_at.clone())
            .selected(selected)
            .on_select(move |s: &mut MitsuroUiState, _| {
                s.active_surface = ActiveSurface::Workspace;
                s.active_thread_id = Some(tid.clone());
                s.compact_drawer_open = false;
                s.emit(UiCommand::SelectThread {
                    session_id: tid.clone(),
                });
            });
        if selected {
            row_builder = row_builder.trailing(delete_btn);
        }
        if thread.agent_state == "streaming" || thread.agent_state == "tool_executing" {
            row_builder = row_builder.status(RowStatus::Busy);
        } else if thread.agent_state == "awaiting_input" {
            row_builder = row_builder.status(RowStatus::Attention);
        }
        threads_section =
            threads_section.row(row_builder.build(k).key(format!("thread-{}", thread.id)));
    }

    let mut sidebar = Sidebar::new()
        .label("Projects and threads")
        .header(brand_bar)
        .header(search_bar);

    if s.adding_project {
        let add_form = col()
            .key("add-project-form")
            .w_full()
            .padding(10.0)
            .radius(12.0)
            .fill(m.surface_elevated)
            .border(1.0, m.glass_border)
            .gap(8.0)
            .child(
                TextInput::new(&s.new_project_name)
                    .placeholder("Project name")
                    .on_edit(|s: &mut MitsuroUiState| &mut s.new_project_name)
                    .build(k),
            )
            .child(
                TextInput::new(&s.new_project_path)
                    .placeholder("Folder path (optional)")
                    .on_edit(|s: &mut MitsuroUiState| &mut s.new_project_path)
                    .build(k),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::GhostMuted)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut MitsuroUiState| s.adding_project = false)
                            .build(k),
                    )
                    .child(spacer())
                    .child(
                        Button::new("Add")
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut MitsuroUiState| {
                                let name = s.new_project_name.text.trim().to_string();
                                if name.is_empty() {
                                    return;
                                }
                                let path = s.new_project_path.text.trim().to_string();
                                let root_path = (!path.is_empty()).then_some(path);
                                s.new_project_name = rune::TextEdit::new("");
                                s.new_project_path = rune::TextEdit::new("");
                                s.adding_project = false;
                                s.emit(UiCommand::CreateProject { name, root_path });
                            })
                            .build(k),
                    ),
            );
        sidebar = sidebar.header(add_form);
    }

    sidebar = sidebar.section(projects_section).section(threads_section);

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
                    s.active_surface = ActiveSurface::Workspace;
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

    let settings_active = s.active_surface == ActiveSurface::Settings;
    let footer = col()
        .key("sidebar-footer")
        .w_full()
        .gap(6.0)
        .child(
            row()
                .key("sidebar-settings-btn")
                .role("button")
                .label("Open Settings")
                .w_full()
                .h(38.0)
                .px(10.0)
                .radius(10.0)
                .gap(10.0)
                .center_y()
                .fill(if settings_active {
                    m.accent_surface
                } else {
                    rune::Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if settings_active {
                        m.pulse.alpha(0.45)
                    } else {
                        m.border
                    },
                )
                .hover(k.c.hover)
                .hit()
                .on_press(|s: &mut MitsuroUiState| {
                    if s.active_surface == ActiveSurface::Settings {
                        s.active_surface = ActiveSurface::Workspace;
                    } else {
                        s.open_settings(None);
                    }
                })
                .child(icon(&ICON_SETTINGS, 17.0).color(if settings_active {
                    m.pulse
                } else {
                    m.foreground
                }))
                .child(
                    text("Settings")
                        .font(k.ty.ui_medium)
                        .color(m.foreground),
                )
                .child(spacer())
                .child(el().size(8.0, 8.0).radius(4.0).fill(status_color))
                .child(
                    text(status_text)
                        .font(k.ty.small)
                        .color(m.muted_foreground),
                ),
        );

    sidebar.footer(footer).build(k)
}
