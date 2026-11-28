//! Unified Folder/Project collapsible thread tree (Eddie layout in Mitsuro Graphite Brass
//! styling, zero horizontal cross-lines) + live `/api/files/browse` directory picker.

use rune::{col, el, icon, memo, row, spacer, text, Color, El, ScrollSpec, TextStyle};
use rune_kit::{
    context_menu, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, MenuItem,
    Spinner, TextInput,
};

use crate::brand::{
    ICON_BACK, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_COMPOSE, ICON_FOLDER, ICON_FOLDER_PLUS,
    ICON_SETTINGS, ICON_THREAD, ICON_TRASH, MITSURO_HEX_MARK,
};
use crate::state::{
    folder_basename, ActiveSurface, ConnectionStatus, FolderGroup, MitsuroUiState, ThreadSummary,
    UiCommand,
};
use crate::tokens::MitsuroTokens;

pub(super) fn build_sidebar(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    overlays: &mut Vec<El>,
) -> El {
    let (status_color, status_text) = match &s.connection {
        ConnectionStatus::Connected { .. } => (m.success, "Connected"),
        ConnectionStatus::Connecting => (m.brass, "Connecting…"),
        ConnectionStatus::Disconnected { .. } => (m.error, "Offline"),
    };

    let brand_bar = row()
        .key("sidebar-brand")
        .w_full()
        .h(46.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .window_drag()
        .child(icon(&MITSURO_HEX_MARK, 18.0).color(m.brass))
        .child(
            text("Mitsuro")
                .font(TextStyle::new(16.0, 640.0))
                .color(m.foreground),
        )
        .child(spacer())
        .child(
            IconButton::new(&ICON_FOLDER_PLUS)
                .label("Add workspace folder")
                .variant(if s.folder_picker_open {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::Ghost
                })
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.folder_picker_open = !s.folder_picker_open;
                    if s.folder_picker_open {
                        let start = s.active_directory.clone();
                        s.emit(UiCommand::BrowseDirectory { path: start });
                    }
                })
                .build(k)
                .key("sidebar-open-folder-btn"),
        )
        .child(
            IconButton::new(&ICON_COMPOSE)
                .label("New thread")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    let dir = s.active_directory.clone();
                    s.active_surface = ActiveSurface::Workspace;
                    s.select_context(None);
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::NewThreadInDirectory { directory: dir });
                })
                .build(k)
                .key("sidebar-new-thread"),
        )
        .child(
            IconButton::new(&rune_kit::shell::SIDEBAR)
                .label("Hide sidebar")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.sidebar.toggle();
                    s.compact_drawer_open = false;
                })
                .build(k)
                .key("sidebar-hide-btn"),
        );

    let search_bar = el().w_full().px(12.0).pt(8.0).pb(8.0).child(
        TextInput::new(&s.search_input)
            .placeholder("Search threads…")
            .leading_icon(k.glyph.search)
            .width(None)
            .on_edit(|s: &mut MitsuroUiState| &mut s.search_input)
            .on_submit(|s: &mut MitsuroUiState, _| {
                let q = s.search_input.text.trim().to_string();
                s.emit(UiCommand::SearchThreads { query: q });
            })
            .build(k)
            .key("sidebar-search"),
    );

    let mut body_list = col()
        .key("sidebar-tree-list")
        .w_full()
        .px(10.0)
        .py(4.0)
        .gap(6.0);

    if s.folder_picker_open {
        body_list = body_list.child(build_folder_picker_panel(s, k, m));
    }

    if !s.search_hits.is_empty() {
        let mut hits_col = col().key("section-search-hits").w_full().gap(4.0);
        hits_col = hits_col.child(
            text(format!("SEARCH RESULTS ({})", s.search_hits.len()))
                .font(TextStyle::new(11.0, 620.0))
                .color(m.muted_foreground)
                .px(8.0)
                .pt(4.0),
        );
        for hit in &s.search_hits {
            let sid = hit.session_id.clone();
            let selected = s.active_thread_id.as_deref() == Some(hit.session_id.as_str());
            hits_col = hits_col.child(
                col()
                    .key(format!("hit-{}-{}", hit.session_id, hit.message_id))
                    .role("button")
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .radius(10.0)
                    .gap(2.0)
                    .fill(if selected {
                        m.surface_elevated
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(k.c.hover)
                    .hit()
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.active_surface = ActiveSurface::Workspace;
                        s.select_context(Some(sid.clone()));
                        s.compact_drawer_open = false;
                        s.emit(UiCommand::SelectThread {
                            epoch: s.epoch,
                            session_id: sid.clone(),
                        });
                    })
                    .child(
                        text(hit.session_title.clone())
                            .font(k.ty.ui_medium)
                            .color(m.foreground)
                            .truncate(),
                    )
                    .child(
                        text(hit.snippet.clone())
                            .font(k.ty.small)
                            .color(m.muted_foreground)
                            .truncate(),
                    ),
            );
        }
        body_list = body_list.child(hits_col);
    }

    let groups_section = if s.thread_context_menu.is_some() {
        build_folder_groups_section(s, k, m, overlays)
    } else {
        let mut proj_key: u64 = s.projects.len() as u64;
        for p in &s.projects {
            proj_key = proj_key.wrapping_mul(31).wrapping_add(p.id.len() as u64);
        }
        memo(
            "sidebar-groups-memo",
            (
                &s.threads,
                &s.expanded_folders,
                &s.active_thread_id,
                &s.active_directory,
                &s.selected_project_id,
                proj_key,
                s.ui_scale,
                m.dark,
            ),
            || {
                let mut unused_overlays = Vec::new();
                build_folder_groups_section(s, k, m, &mut unused_overlays)
            },
        )
    };
    body_list = body_list.child(groups_section);

    let scroll_tree = col()
        .key("sidebar-tree-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(body_list);

    let settings_active = s.active_surface == ActiveSurface::Settings;
    let footer = el().key("sidebar-footer").w_full().px(10.0).py(10.0).child(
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
                Color::TRANSPARENT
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
            .child(icon(&ICON_SETTINGS, 16.0).color(if settings_active {
                m.pulse
            } else {
                m.foreground
            }))
            .child(text("Settings").font(k.ty.ui_medium).color(m.foreground))
            .child(spacer())
            .child(el().size(7.0, 7.0).radius(4.0).fill(status_color))
            .child(text(status_text).font(k.ty.small).color(m.muted_foreground)),
    );

    col()
        .key("mitsuro-sidebar")
        .w_full()
        .h_full()
        .fill(m.surface)
        .child(brand_bar)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(search_bar)
        .child(scroll_tree)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(footer)
}

fn build_folder_groups_section(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    overlays: &mut Vec<El>,
) -> El {
    let groups = s.folder_groups();
    if groups.is_empty() {
        col()
            .w_full()
            .px(10.0)
            .py(18.0)
            .gap(8.0)
            .items_start()
            .child(
                text("No folders selected yet")
                    .font(k.ty.ui_medium)
                    .color(m.foreground),
            )
            .child(
                text("Choose a directory to group threads by workspace folder.")
                    .font(k.ty.small)
                    .color(m.muted_foreground)
                    .wrap(),
            )
            .child(
                Button::new("Select Folder")
                    .icon(&ICON_FOLDER_PLUS)
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.folder_picker_open = true;
                        s.emit(UiCommand::BrowseDirectory { path: None });
                    })
                    .build(k),
            )
    } else {
        let mut container = col().w_full().gap(6.0);
        for group in &groups {
            container = container.child(build_folder_group(group, s, k, m, overlays));
        }
        container
    }
}

fn build_folder_picker_panel(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let current_path = s.folder_browse_current.clone();
    let current_label = if current_path.is_empty() {
        "Loading folders…".to_string()
    } else {
        folder_basename(&current_path)
    };

    let mut header = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(icon(&ICON_FOLDER, 14.0).color(m.brass))
        .child(
            text(current_label)
                .font(k.ty.ui_medium)
                .color(m.foreground)
                .truncate()
                .grow(1.0),
        );

    if let Some(ref parent) = s.folder_browse_parent {
        let parent_path = parent.clone();
        header = header.child(
            IconButton::new(&ICON_BACK)
                .label("Parent folder")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.emit(UiCommand::BrowseDirectory {
                        path: Some(parent_path.clone()),
                    });
                })
                .build(k)
                .key("folder-picker-up-btn"),
        );
    }

    let select_current_path = current_path.clone();
    let actions = row()
        .w_full()
        .gap(6.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| {
                    s.folder_picker_open = false;
                })
                .build(k),
        )
        .child(spacer())
        .child(
            Button::new("Use This Folder")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut MitsuroUiState| {
                    if !select_current_path.is_empty() {
                        s.active_directory = Some(select_current_path.clone());
                        s.expanded_folders.insert(select_current_path.clone());
                        s.folder_picker_open = false;
                        s.emit(UiCommand::SelectDirectory {
                            path: select_current_path.clone(),
                        });
                    }
                })
                .build(k)
                .key("folder-picker-use-current"),
        );

    let mut entries_col = col().w_full().gap(2.0);
    if let Some(ref err) = s.folder_browse_error {
        entries_col = entries_col.child(
            text(err.clone())
                .font(k.ty.small)
                .color(m.error)
                .wrap()
                .px(6.0)
                .py(4.0),
        );
    } else if s.folder_browse_entries.is_empty() {
        entries_col = entries_col.child(
            text("No subfolders")
                .font(k.ty.small)
                .color(m.muted_foreground)
                .px(6.0)
                .py(6.0),
        );
    } else {
        for entry in &s.folder_browse_entries {
            let open_path = entry.path.clone();
            let pick_path = entry.path.clone();
            entries_col = entries_col.child(
                row()
                    .key(format!("folder-entry-{}", entry.name))
                    .w_full()
                    .h(30.0)
                    .px(6.0)
                    .radius(8.0)
                    .gap(6.0)
                    .center_y()
                    .hover(k.c.hover)
                    .child(
                        row()
                            .role("button")
                            .label(format!("Open folder {}", entry.name))
                            .grow(1.0)
                            .min_w(0.0)
                            .h_full()
                            .gap(7.0)
                            .center_y()
                            .hit()
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.emit(UiCommand::BrowseDirectory {
                                    path: Some(open_path.clone()),
                                });
                            })
                            .child(icon(&ICON_FOLDER, 13.0).color(m.muted_foreground))
                            .child(
                                text(entry.name.clone())
                                    .font(k.ty.text_small)
                                    .color(m.foreground)
                                    .truncate(),
                            ),
                    )
                    .child(
                        row()
                            .key(format!("folder-pick-{}", entry.name))
                            .role("button")
                            .label(format!("Select {}", entry.name))
                            .h(22.0)
                            .px(7.0)
                            .radius(6.0)
                            .center()
                            .hover(k.c.pressed)
                            .hit()
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.active_directory = Some(pick_path.clone());
                                s.expanded_folders.insert(pick_path.clone());
                                s.folder_picker_open = false;
                                s.emit(UiCommand::SelectDirectory {
                                    path: pick_path.clone(),
                                });
                            })
                            .child(text("Select").font(k.ty.small_medium).color(m.pulse)),
                    ),
            );
        }
    }

    let list_h = ((s.folder_browse_entries.len().max(1) as f32) * 32.0).min(192.0);

    col()
        .key("folder-picker-panel")
        .w_full()
        .padding(10.0)
        .radius(12.0)
        .fill(m.surface_elevated)
        .border(1.0, m.glass_border_light)
        .gap(8.0)
        .child(header)
        .child(
            text(current_path)
                .font(k.ty.small)
                .color(m.muted_foreground)
                .truncate(),
        )
        .child(
            col()
                .w_full()
                .h(list_h)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(entries_col),
        )
        .child(actions)
}

fn build_folder_group(
    group: &FolderGroup<'_>,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    overlays: &mut Vec<El>,
) -> El {
    let expanded = s.is_folder_expanded(&group.key);
    let is_active_folder = match (&s.active_directory, &group.root_path) {
        (Some(active), Some(root)) => {
            crate::state::normalize_folder_path(active) == crate::state::normalize_folder_path(root)
        }
        _ => false,
    };

    let toggle_key = group.key.clone();
    let toggle_root = group.root_path.clone();
    let new_thread_key = group.key.clone();
    let new_thread_root = group.root_path.clone();
    let chevron_key = group.key.clone();

    let mut header_left = row()
        .key(format!("folder-toggle-{}", group.name))
        .role("button")
        .label(format!("Toggle folder {}", group.name))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .gap(8.0)
        .center_y()
        .hit()
        .on_press(move |s: &mut MitsuroUiState| {
            s.toggle_folder(&toggle_key);
            if let Some(ref root) = toggle_root {
                s.active_directory = Some(root.clone());
                s.emit(UiCommand::RefreshGit);
            }
        })
        .child(icon(&ICON_FOLDER, 14.0).color(if is_active_folder {
            m.brass
        } else {
            m.muted_foreground
        }))
        .child(
            text(group.name.clone())
                .font(if is_active_folder || expanded {
                    k.ty.ui_medium
                } else {
                    k.ty.ui
                })
                .color(if is_active_folder || expanded {
                    m.foreground
                } else {
                    m.muted_foreground
                })
                .truncate(),
        );

    if group.has_busy {
        header_left = header_left.child(el().size(6.0, 6.0).radius(3.0).fill(m.pulse));
    }

    // Eddie-inspired clean folder row with NO horizontal cross-lines.
    let header_row = row()
        .key(format!("folder-row-{}", group.name))
        .w_full()
        .h(34.0)
        .px(8.0)
        .radius(9.0)
        .gap(6.0)
        .center_y()
        .fill(if is_active_folder {
            m.surface_elevated.alpha(0.65)
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .child(header_left)
        .child(
            row()
                .key(format!("folder-new-{}", group.name))
                .role("button")
                .label(format!("New thread in {}", group.name))
                .size(24.0, 24.0)
                .radius(6.0)
                .center()
                .hover(k.c.pressed)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.active_surface = ActiveSurface::Workspace;
                    s.active_directory = new_thread_root.clone();
                    s.expanded_folders.insert(new_thread_key.clone());
                    s.select_context(None);
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::NewThreadInDirectory {
                        directory: new_thread_root.clone(),
                    });
                })
                .child(icon(&ICON_COMPOSE, 13.0).color(m.muted_foreground)),
        )
        .child(
            text(group.threads.len().to_string())
                .font(k.ty.small)
                .color(m.muted_foreground),
        )
        .child(
            row()
                .role("button")
                .size(20.0, 24.0)
                .center()
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.toggle_folder(&chevron_key);
                })
                .child(
                    icon(
                        if expanded {
                            &ICON_CHEVRON_DOWN
                        } else {
                            &ICON_CHEVRON_RIGHT
                        },
                        12.0,
                    )
                    .color(m.muted_foreground),
                ),
        );

    let mut group_col = col().w_full().gap(2.0).child(header_row);

    if expanded {
        let mut threads_col = col().w_full().pl(10.0).gap(2.0);
        if group.threads.is_empty() {
            threads_col = threads_col.child(
                text("No threads yet")
                    .font(k.ty.small)
                    .color(m.muted_foreground.alpha(0.7))
                    .px(10.0)
                    .py(4.0),
            );
        } else {
            for thread in &group.threads {
                threads_col = threads_col.child(build_thread_row(thread, s, k, m, overlays));
            }
        }
        group_col = group_col.child(threads_col);
    }

    group_col
}

fn build_thread_row(
    thread: &ThreadSummary,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    overlays: &mut Vec<El>,
) -> El {
    let selected = s.active_thread_id.as_deref() == Some(thread.id.as_str());
    let is_busy = thread.agent_state == "streaming" || thread.agent_state == "tool_executing";
    let select_tid = thread.id.clone();
    let select_dir = thread
        .project_dir
        .clone()
        .or_else(|| thread.working_dir.clone());
    let ctx_tid = thread.id.clone();
    let ctx_new_dir = select_dir.clone();
    let ctx_del_tid = thread.id.clone();
    let delete_tid = thread.id.clone();
    let menu_point = s
        .thread_context_menu
        .as_ref()
        .filter(|(id, _)| id == &thread.id)
        .map(|(_, pt)| *pt);

    let subtitle = match thread.model.as_deref() {
        Some(model) if !model.trim().is_empty() => format!("{model} · {}", thread.updated_at),
        _ => thread.updated_at.clone(),
    };

    let lead = if is_busy {
        Spinner::new().size(13.0).color(m.pulse).build(k)
    } else if selected {
        icon(&MITSURO_HEX_MARK, 12.0).color(m.brass)
    } else {
        icon(&ICON_THREAD, 13.0).color(m.muted_foreground)
    };

    // Two independent sibling hit regions so delete NEVER gets swallowed by row select.
    let trigger_row = row()
        .key(format!("thread-row-{}", thread.id))
        .w_full()
        .px(8.0)
        .py(7.0)
        .radius(10.0)
        .gap(6.0)
        .center_y()
        .fill(if selected {
            m.surface_elevated
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if selected {
                m.border
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(k.c.hover)
        .on_secondary_press(move |s: &mut MitsuroUiState, pt, _| {
            s.thread_context_menu = Some((ctx_tid.clone(), pt));
        })
        .child(
            row()
                .key(format!("thread-{}", thread.id))
                .role("button")
                .label(thread.title.clone())
                .grow(1.0)
                .min_w(0.0)
                .gap(9.0)
                .center_y()
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.active_surface = ActiveSurface::Workspace;
                    s.select_context(Some(select_tid.clone()));
                    if let Some(ref dir) = select_dir {
                        s.active_directory = Some(dir.clone());
                    }
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::SelectThread {
                        epoch: s.epoch,
                        session_id: select_tid.clone(),
                    });
                })
                .child(el().size(16.0, 16.0).center().child(lead))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(thread.title.clone())
                                .font(if selected { k.ty.ui_medium } else { k.ty.ui })
                                .color(m.foreground)
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .font(k.ty.small)
                                .color(m.muted_foreground)
                                .truncate(),
                        ),
                ),
        )
        .child(
            row()
                .key(format!("delete-thread-{}", thread.id))
                .role("button")
                .label(format!("Delete {}", thread.title))
                .size(26.0, 26.0)
                .radius(7.0)
                .center()
                .hover(k.c.danger.bg)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.threads.retain(|t| t.id != delete_tid);
                    if s.active_thread_id.as_deref() == Some(delete_tid.as_str()) {
                        s.select_context(None);
                    }
                    s.emit(UiCommand::DeleteThread {
                        session_id: delete_tid.clone(),
                    });
                })
                .child(icon(&ICON_TRASH, 13.0).color(if selected {
                    m.muted_foreground.alpha(0.75)
                } else {
                    m.muted_foreground.alpha(0.24)
                })),
        );

    context_menu(format!("thread-ctx-{}", thread.id), trigger_row, menu_point)
        .item(
            MenuItem::new("New thread in folder")
                .icon(&ICON_COMPOSE)
                .on_select(move |s: &mut MitsuroUiState| {
                    s.thread_context_menu = None;
                    s.active_surface = ActiveSurface::Workspace;
                    s.active_directory = ctx_new_dir.clone();
                    if let Some(ref d) = ctx_new_dir {
                        s.expanded_folders.insert(d.clone());
                    }
                    s.select_context(None);
                    s.compact_drawer_open = false;
                    s.emit(UiCommand::NewThreadInDirectory {
                        directory: ctx_new_dir.clone(),
                    });
                }),
        )
        .separator()
        .item(
            MenuItem::new("Delete thread")
                .icon(&ICON_TRASH)
                .danger(true)
                .on_select(move |s: &mut MitsuroUiState| {
                    s.thread_context_menu = None;
                    s.threads.retain(|t| t.id != ctx_del_tid);
                    if s.active_thread_id.as_deref() == Some(ctx_del_tid.as_str()) {
                        s.select_context(None);
                    }
                    s.emit(UiCommand::DeleteThread {
                        session_id: ctx_del_tid.clone(),
                    });
                }),
        )
        .on_close(|s: &mut MitsuroUiState| s.thread_context_menu = None)
        .build(k, overlays)
}
