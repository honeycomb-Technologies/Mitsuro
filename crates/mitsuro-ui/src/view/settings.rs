//! Dedicated full-window Settings view styled in T3 Code / Linear / macOS discipline:
//! - Single left navigation rail (`← Back to workspace` + clean section list + status footer)
//! - Airy centered content column (`max_w(720.0)`) with grouped key-value setting containers
//!   separated by hairline `1px` dividers and right-aligned segmented controls.

use rune::{col, el, icon, row, spacer, text, Color, El, ScrollSpec, TextEdit, TextStyle, Tx};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, TextInput};

use crate::brand::{
    provider_icon, ICON_BACK, ICON_CHAT, ICON_COPY, ICON_EYE, ICON_MEMORY, ICON_MODEL, ICON_PLUG,
    ICON_REFRESH, ICON_SETTINGS, ICON_SHIELD, ICON_SKILLS, ICON_SMARTPHONE, ICON_THEME,
    MITSURO_HEX_MARK,
};
use crate::state::{
    ActiveSurface, ConnectionStatus, FollowUpMode, MitsuroUiState, PermissionModeUi,
    SettingsSection, ToolVisibilityMode, UiCommand, WorkModeUi,
};
use crate::tokens::{rgb_hex, FontPreset, LayoutMetrics, MitsuroTokens, UiScale};

pub(super) fn build_settings_surface(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let compact = metrics.compact;
    let content = build_section_content(s, k, m, metrics);

    let mut detail_col = col()
        .key("settings-detail-inner")
        .w_full()
        .max_w((720.0 * metrics.scale).clamp(640.0, 920.0).round())
        .px(if compact { 18.0 } else { 44.0 })
        .py(if compact { 20.0 } else { 36.0 })
        .gap(24.0);

    if let Some(ref notice) = s.settings_notice {
        detail_col = detail_col.child(
            row()
                .key("settings-notice")
                .w_full()
                .px(14.0)
                .py(10.0)
                .radius(12.0)
                .fill(m.accent_surface)
                .gap(10.0)
                .center_y()
                .child(
                    text(notice.clone())
                        .font(k.ty.ui)
                        .color(m.foreground)
                        .grow(1.0),
                )
                .child(
                    Button::new("Dismiss")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut MitsuroUiState| s.settings_notice = None)
                        .build(k),
                ),
        );
    }

    detail_col = detail_col.child(content);

    let detail_scroll = col()
        .key("settings-detail-scroll")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .items_center()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(detail_col);

    if compact {
        let top_bar = row()
            .key("settings-compact-header")
            .w_full()
            .px(16.0)
            .py(12.0)
            .gap(10.0)
            .center_y()
            .fill(m.surface)
            .child(build_back_button(k, m, false))
            .child(spacer())
            .child(text("Settings").font(k.ty.body_medium).color(m.foreground));

        let mut tabs = row()
            .key("settings-nav-compact")
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(6.0)
            .flex_wrap()
            .fill(m.surface);
        for section in SettingsSection::ALL {
            tabs = tabs.child(build_nav_item(
                section,
                s.settings_section == section,
                k,
                m,
                false,
            ));
        }

        col()
            .key("settings-surface")
            .w_full()
            .h_full()
            .fill(m.background)
            .child(top_bar)
            .child(tabs)
            .child(detail_scroll)
    } else {
        let nav_rail = build_desktop_nav_rail(s, k, m, metrics);
        row()
            .key("settings-surface")
            .w_full()
            .h_full()
            .fill(m.background)
            .child(nav_rail)
            .child(detail_scroll)
    }
}

fn build_back_button(k: &Kit, m: MitsuroTokens, full_width: bool) -> El {
    let btn = row()
        .key("settings-back-btn")
        .role("button")
        .label("Back to workspace")
        .h(34.0)
        .px(10.0)
        .radius(9.0)
        .gap(8.0)
        .center_y()
        .hover(k.c.hover)
        .press(k.c.pressed)
        .hit()
        .on_press(|s: &mut MitsuroUiState| {
            s.active_surface = ActiveSurface::Workspace;
        })
        .child(icon(&ICON_BACK, 15.0).color(m.muted_foreground))
        .child(
            text("Back to workspace")
                .font(k.ty.ui_medium)
                .color(m.foreground),
        );
    if full_width {
        btn.w_full()
    } else {
        btn
    }
}

fn build_desktop_nav_rail(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let (status_color, status_label) = match &s.connection {
        ConnectionStatus::Connected { .. } => (m.success, "Server connected"),
        ConnectionStatus::Connecting => (m.brass, "Connecting…"),
        ConnectionStatus::Disconnected { .. } => (m.error, "Server offline"),
    };

    let mut list = col().w_full().gap(3.0);
    for section in SettingsSection::ALL {
        list = list.child(build_nav_item(
            section,
            s.settings_section == section,
            k,
            m,
            true,
        ));
    }

    col()
        .key("settings-nav")
        .w((240.0 * metrics.scale).clamp(228.0, 290.0).round())
        .h_full()
        .fill(m.surface)
        .px(12.0)
        .py(18.0)
        .gap(16.0)
        .child(build_back_button(k, m, true))
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    text("Settings")
                        .font(metrics.group_label)
                        .color(m.muted_foreground)
                        .px(12.0),
                )
                .child(list),
        )
        .child(spacer())
        .child(
            row()
                .w_full()
                .px(10.0)
                .gap(8.0)
                .center_y()
                .child(icon(&MITSURO_HEX_MARK, 14.0).color(m.brass))
                .child(text("Mitsuro").font(k.ty.small_medium).color(m.foreground))
                .child(spacer())
                .child(el().size(7.0, 7.0).radius(4.0).fill(status_color))
                .child(
                    text(status_label)
                        .font(k.ty.small)
                        .color(m.muted_foreground),
                ),
        )
}

fn build_nav_item(
    section: SettingsSection,
    active: bool,
    k: &Kit,
    m: MitsuroTokens,
    full_width: bool,
) -> El {
    let glyph = section_icon(section);
    let item = row()
        .key(format!("settings-tab-{}", section.label()))
        .role("button")
        .label(section.label())
        .h(38.0)
        .px(12.0)
        .radius(11.0)
        .gap(12.0)
        .center_y()
        .fill(if active {
            m.surface_elevated
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .hit()
        .on_press(move |s: &mut MitsuroUiState| {
            s.settings_section = section;
        })
        .child(icon(glyph, 16.0).color(if active {
            m.foreground
        } else {
            m.muted_foreground
        }))
        .child(
            text(section.label())
                .font(if active { k.ty.ui_medium } else { k.ty.ui })
                .color(if active {
                    m.foreground
                } else {
                    m.muted_foreground
                }),
        );
    if full_width {
        item.w_full()
    } else {
        item
    }
}

fn section_icon(section: SettingsSection) -> &'static rune::Icon {
    match section {
        SettingsSection::Appearance => &ICON_THEME,
        SettingsSection::Chat => &ICON_CHAT,
        SettingsSection::Connection => &ICON_SHIELD,
        SettingsSection::Providers => &ICON_MODEL,
        SettingsSection::Skills => &ICON_SKILLS,
        SettingsSection::Memory => &ICON_MEMORY,
        SettingsSection::Mcp => &ICON_PLUG,
        SettingsSection::About => &ICON_SETTINGS,
    }
}

fn build_section_content(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    match s.settings_section {
        SettingsSection::Appearance => build_appearance_section(s, k, m, metrics),
        SettingsSection::Chat => build_chat_section(s, k, m),
        SettingsSection::Connection => build_connection_section(s, k, m),
        SettingsSection::Providers => build_providers_section(s, k, m),
        SettingsSection::Skills => build_skills_section(s, k, m),
        SettingsSection::Memory => build_memory_section(s, k, m),
        SettingsSection::Mcp => build_mcp_section(s, k, m),
        SettingsSection::About => build_about_section(k, m),
    }
}

// ---------------------------------------------------------------------------
// Reusable clean T3 / Linear settings primitives
// ---------------------------------------------------------------------------

fn section_header(
    title: &'static str,
    subtitle: &'static str,
    action: Option<El>,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let base = k.ty.body.size;
    let title_style = rune::TextStyle::new((base * 1.42).round(), 620.0).lh((base * 1.75).round());
    let mut top = row().w_full().gap(12.0).center_y().child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(4.0)
            .child(text(title).font(title_style).color(m.foreground))
            .child(
                text(subtitle)
                    .font(k.ty.ui)
                    .color(m.muted_foreground)
                    .wrap(),
            ),
    );
    if let Some(act) = action {
        top = top.child(act);
    }
    top
}

fn group_label(label: &'static str, m: MitsuroTokens) -> El {
    text(label)
        .font(rune::TextStyle::new(13.0, 540.0))
        .color(m.muted_foreground)
        .px(4.0)
}

/// Cardless settings row group matching Mobile's X-style rhythm: rows sit
/// directly on the canvas separated only by whisper-quiet inset hairlines.
fn setting_group(rows: Vec<El>, m: MitsuroTokens) -> El {
    let mut container = col().w_full();

    let count = rows.len();
    for (idx, item) in rows.into_iter().enumerate() {
        container = container.child(item);
        if idx + 1 < count {
            container = container.child(el().w_full().h(1.0).fill(m.border));
        }
    }
    container
}

fn setting_row(
    title: &'static str,
    description: &'static str,
    control: El,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    row()
        .w_full()
        .px(4.0)
        .py(15.0)
        .gap(20.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text(title).font(k.ty.ui_medium).color(m.foreground))
                .child(
                    text(description)
                        .font(k.ty.text_small)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
        )
        .child(control)
}

fn segmented_track(items: Vec<El>, m: MitsuroTokens) -> El {
    let mut track = row()
        .px(3.0)
        .py(3.0)
        .radius(999.0)
        .fill(m.surface)
        .gap(2.0)
        .center_y();
    for item in items {
        track = track.child(item);
    }
    track
}

fn segment_btn(
    key: impl Into<String>,
    label: &'static str,
    active: bool,
    k: &Kit,
    m: MitsuroTokens,
    on_press: impl Fn(&mut MitsuroUiState) + 'static,
) -> El {
    let h = (26.0 * (k.ty.ui.size / 14.0)).clamp(28.0, 36.0).round();
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .h(h)
        .px(12.0)
        .radius(999.0)
        .center()
        .fill(if active {
            m.surface_strong
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .hit()
        .on_press(on_press)
        .child(
            text(label)
                .font(if active {
                    k.ty.text_small_medium
                } else {
                    k.ty.text_small
                })
                .color(if active {
                    m.foreground
                } else {
                    m.muted_foreground
                }),
        )
}

fn segment_btn_tx(
    key: impl Into<String>,
    label: &'static str,
    active: bool,
    k: &Kit,
    m: MitsuroTokens,
    on_press: impl Fn(&mut MitsuroUiState, &mut Tx) + 'static,
) -> El {
    let h = (26.0 * (k.ty.ui.size / 14.0)).clamp(28.0, 36.0).round();
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .h(h)
        .px(12.0)
        .radius(999.0)
        .center()
        .fill(if active {
            m.surface_strong
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .hit()
        .on_press_tx(on_press)
        .child(
            text(label)
                .font(if active {
                    k.ty.text_small_medium
                } else {
                    k.ty.text_small
                })
                .color(if active {
                    m.foreground
                } else {
                    m.muted_foreground
                }),
        )
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

fn build_appearance_section(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let theme_seg = segmented_track(
        vec![
            segment_btn(
                "settings-theme-dark",
                "Dark",
                s.dark_override == Some(true),
                k,
                m,
                |s| {
                    s.dark_override = Some(true);
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-theme-light",
                "Light",
                s.dark_override == Some(false),
                k,
                m,
                |s| {
                    s.dark_override = Some(false);
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-theme-system",
                "System",
                s.dark_override.is_none(),
                k,
                m,
                |s| {
                    s.dark_override = None;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
        ],
        m,
    );

    let scale_seg = segmented_track(
        vec![
            segment_btn(
                "settings-scale-Auto",
                "Auto",
                s.ui_scale == UiScale::Auto,
                k,
                m,
                |s| {
                    s.ui_scale = UiScale::Auto;
                    s.zoom_steps = 0;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-scale-Standard",
                "Standard",
                s.ui_scale == UiScale::Standard,
                k,
                m,
                |s| {
                    s.ui_scale = UiScale::Standard;
                    s.zoom_steps = 0;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-scale-Comfortable",
                "Comfortable",
                s.ui_scale == UiScale::Comfortable,
                k,
                m,
                |s| {
                    s.ui_scale = UiScale::Comfortable;
                    s.zoom_steps = 0;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-scale-Large",
                "Large",
                s.ui_scale == UiScale::Large,
                k,
                m,
                |s| {
                    s.ui_scale = UiScale::Large;
                    s.zoom_steps = 0;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-scale-XL",
                "XL",
                s.ui_scale == UiScale::XLarge,
                k,
                m,
                |s| {
                    s.ui_scale = UiScale::XLarge;
                    s.zoom_steps = 0;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
        ],
        m,
    );

    let font_seg = segmented_track(
        FontPreset::ALL
            .into_iter()
            .map(|preset| {
                segment_btn_tx(
                    format!("settings-font-{}", preset.as_wire_str()),
                    preset.label(),
                    s.font_preset == preset,
                    k,
                    m,
                    move |s, tx| {
                        s.font_preset = preset;
                        let (sans, mono) = preset.families();
                        tx.set_font_families(sans, mono);
                        s.emit(UiCommand::SaveUiPrefs);
                    },
                )
            })
            .collect(),
        m,
    );

    let glass_seg = segmented_track(
        vec![
            segment_btn(
                "settings-glass-off",
                "Matte Solid",
                !s.liquid_glass_enabled,
                k,
                m,
                |s| {
                    s.liquid_glass_enabled = false;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-glass-on",
                "Liquid Glass",
                s.liquid_glass_enabled,
                k,
                m,
                |s| {
                    s.liquid_glass_enabled = true;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
        ],
        m,
    );

    let scale_pct = (metrics.scale * 100.0).round() as i32;
    let zoom_note = if s.zoom_steps != 0 {
        format!("Active: {scale_pct}% (Ctrl+0 resets zoom)")
    } else {
        format!("Adapts automatically to screen size · Active {scale_pct}% (Ctrl+/- to fine-tune)")
    };

    col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "Appearance",
            "Customize theme, screen-adaptive typography, and Mitsuro WGSL glass rendering.",
            None,
            k,
            m,
        ))
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(group_label("Display & typography", m))
                .child(setting_group(
                    vec![
                        setting_row(
                            "Theme",
                            "Graphite Brass dark mode or warm alabaster light mode.",
                            theme_seg,
                            k,
                            m,
                        ),
                        row()
                            .w_full()
                            .px(4.0)
                            .py(15.0)
                            .gap(20.0)
                            .center_y()
                            .child(
                                col()
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .gap(3.0)
                                    .child(
                                        text("Interface scale")
                                            .font(k.ty.ui_medium)
                                            .color(m.foreground),
                                    )
                                    .child(
                                        text(zoom_note)
                                            .font(k.ty.text_small)
                                            .color(m.muted_foreground)
                                            .wrap(),
                                    ),
                            )
                            .child(scale_seg),
                        setting_row(
                            "Typography",
                            "Crisp UI sans paired with dedicated monospace for code, diffs, and logs.",
                            font_seg,
                            k,
                            m,
                        ),
                        setting_row(
                            "Surface material",
                            "WGSL superellipse refraction and dual-filter frosted backdrop.",
                            glass_seg,
                            k,
                            m,
                        ),
                    ],
                    m,
                )),
        )
}

fn build_chat_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let tools_seg = segmented_track(
        vec![
            segment_btn(
                "settings-tools-Compact",
                "Compact",
                s.tool_visibility == ToolVisibilityMode::Compact,
                k,
                m,
                |s| {
                    s.tool_visibility = ToolVisibilityMode::Compact;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-tools-Expanded",
                "Expanded",
                s.tool_visibility == ToolVisibilityMode::Expanded,
                k,
                m,
                |s| {
                    s.tool_visibility = ToolVisibilityMode::Expanded;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-tools-Zen",
                "Zen",
                s.tool_visibility == ToolVisibilityMode::Zen,
                k,
                m,
                |s| {
                    s.tool_visibility = ToolVisibilityMode::Zen;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
        ],
        m,
    );

    let followup_seg = segmented_track(
        vec![
            segment_btn(
                "settings-followup-Queue",
                "Queue",
                s.follow_up_mode == FollowUpMode::Queue,
                k,
                m,
                |s| {
                    s.follow_up_mode = FollowUpMode::Queue;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
            segment_btn(
                "settings-followup-Steer",
                "Steer",
                s.follow_up_mode == FollowUpMode::Steer,
                k,
                m,
                |s| {
                    s.follow_up_mode = FollowUpMode::Steer;
                    s.emit(UiCommand::SaveUiPrefs);
                },
            ),
        ],
        m,
    );

    let work_seg = segmented_track(
        vec![
            segment_btn(
                "settings-work-Build",
                "Build",
                s.work_mode == WorkModeUi::Build,
                k,
                m,
                |s| {
                    s.work_mode = WorkModeUi::Build;
                    s.emit(UiCommand::SetWorkMode {
                        mode: WorkModeUi::Build,
                    });
                },
            ),
            segment_btn(
                "settings-work-Plan",
                "Plan",
                s.work_mode == WorkModeUi::Plan,
                k,
                m,
                |s| {
                    s.work_mode = WorkModeUi::Plan;
                    s.emit(UiCommand::SetWorkMode {
                        mode: WorkModeUi::Plan,
                    });
                },
            ),
        ],
        m,
    );

    let perm_seg = segmented_track(
        vec![
            segment_btn(
                "settings-perm-Supervised",
                "Supervised",
                s.permission_mode == PermissionModeUi::Supervised,
                k,
                m,
                |s| {
                    s.permission_mode = PermissionModeUi::Supervised;
                    s.emit(UiCommand::SetPermissionMode {
                        mode: PermissionModeUi::Supervised,
                    });
                },
            ),
            segment_btn(
                "settings-perm-YOLO",
                "YOLO",
                s.permission_mode == PermissionModeUi::Autonomous,
                k,
                m,
                |s| {
                    s.permission_mode = PermissionModeUi::Autonomous;
                    s.emit(UiCommand::SetPermissionMode {
                        mode: PermissionModeUi::Autonomous,
                    });
                },
            ),
        ],
        m,
    );

    col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "Chat & Tools",
            "Control how tool executions, thinking steps, and follow-up turns appear in threads.",
            None,
            k,
            m,
        ))
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(group_label("Transcript", m))
                .child(setting_group(
                    vec![
                        setting_row(
                            "Tool calls in chat",
                            "Compact folds tools into an expandable accordion; Zen hides completed steps.",
                            tools_seg,
                            k,
                            m,
                        ),
                        setting_row(
                            "Follow-up behavior",
                            "Queue messages after the active turn finishes, or steer mid-turn.",
                            followup_seg,
                            k,
                            m,
                        ),
                    ],
                    m,
                )),
        )
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(group_label("Agent defaults", m))
                .child(setting_group(
                    vec![
                        setting_row(
                            "Work mode",
                            "Build edits files and runs commands; Plan focuses on read-only design.",
                            work_seg,
                            k,
                            m,
                        ),
                        setting_row(
                            "Approval policy",
                            "Supervised asks before sensitive tool calls; YOLO runs autonomously.",
                            perm_seg,
                            k,
                            m,
                        ),
                    ],
                    m,
                )),
        )
}

fn render_qr_card(qr: &mitsuro_protocol::QrMatrix, m: MitsuroTokens) -> El {
    let cell = 4.0_f32;
    let dark = rgb_hex(0x0B0B0D);
    let white = rgb_hex(0xFFFFFF);
    let mut grid = col().gap(0.0);

    for y in 0..qr.size {
        let mut line = row().h(cell).gap(0.0);
        let mut x = 0;
        while x < qr.size {
            let is_dark = qr.modules[y * qr.size + x];
            let start = x;
            while x < qr.size && qr.modules[y * qr.size + x] == is_dark {
                x += 1;
            }
            let span_w = (x - start) as f32 * cell;
            let mut seg = el().size(span_w, cell);
            if is_dark {
                seg = seg.fill(dark);
            }
            line = line.child(seg);
        }
        grid = grid.child(line);
    }

    el().key("settings-qr-card")
        .px(14.0)
        .py(14.0)
        .radius(12.0)
        .fill(white)
        .border(1.0, m.border)
        .child(grid)
}

fn build_device_pairing_group(
    s: &MitsuroUiState,
    remote_enabled: bool,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let mut rows = Vec::new();

    let mut qr_header = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Pair with QR code")
                        .font(k.ty.ui_medium)
                        .color(m.foreground),
                )
                .child(
                    text("Scan a 2-minute QR code from Mitsuro Mobile and confirm the matching code here. Each phone gets its own revocable credential.")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
        )
        .child(
            Button::new(if s.device_pairing.loading {
                "Creating QR…"
            } else if s.device_pairing.active_qr.is_some() {
                "New QR Code"
            } else {
                "Show QR Code"
            })
            .icon(&ICON_SMARTPHONE)
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .on_press(|s: &mut MitsuroUiState| {
                if !s.device_pairing.loading {
                    s.device_pairing.loading = true;
                    s.device_pairing.error = None;
                    s.emit(UiCommand::CreateDevicePairingQr);
                }
            })
            .build(k)
            .key("settings-create-pairing-qr"),
        );

    if !remote_enabled {
        qr_header = qr_header.child(
            Badge::new("Enables remote access")
                .variant(BadgeVariant::Neutral)
                .build(k),
        );
    }

    let mut qr_section = col()
        .key("settings-qr-pairing-row")
        .w_full()
        .px(18.0)
        .py(15.0)
        .gap(14.0)
        .child(qr_header);

    if let Some(ref err) = s.device_pairing.error {
        qr_section = qr_section.child(
            text(err.clone())
                .font(k.ty.text_small)
                .color(m.error)
                .wrap(),
        );
    }

    if let Some(ref qr) = s.device_pairing.active_qr {
        let mut qr_details = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .child(
                text("Scan with Mitsuro Mobile")
                    .font(k.ty.ui_medium)
                    .color(m.foreground),
            )
            .child(
                text("1. Open Mitsuro on your phone and tap Pair using a QR code.")
                    .font(k.ty.text_small)
                    .color(m.muted_foreground)
                    .wrap(),
            )
            .child(
                text("2. Scan this code and tap Request pairing.")
                    .font(k.ty.text_small)
                    .color(m.muted_foreground)
                    .wrap(),
            )
            .child(
                text("3. Confirm the matching code appears below, then click Approve.")
                    .font(k.ty.text_small)
                    .color(m.muted_foreground)
                    .wrap(),
            )
            .child(
                text("Valid for 2 minutes · one-use invitation · waiting for scan…")
                    .font(k.ty.small)
                    .color(m.brass)
                    .wrap(),
            );

        let mut qr_actions = row().gap(8.0).flex_wrap().center_y();
        if let Some(ref uri) = s.device_pairing.active_pair_uri {
            qr_actions = qr_actions.child(compact_copy_pill(
                "settings-copy-qr-pair-uri",
                "Copy Pair Link",
                uri.clone(),
                "Copied one-use pairing link to clipboard.",
                k,
                m,
            ));
        }
        if let Some(ref inv) = s.device_pairing.active_invitation {
            let cancel_id = inv.id.clone();
            qr_actions = qr_actions.child(
                Button::new("Cancel")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.emit(UiCommand::CancelDevicePairing {
                            invitation_id: cancel_id.clone(),
                        });
                    })
                    .build(k)
                    .key("settings-cancel-pairing-qr"),
            );
        }
        qr_details = qr_details.child(qr_actions);

        qr_section = qr_section.child(
            row()
                .w_full()
                .gap(18.0)
                .center_y()
                .child(render_qr_card(qr, m))
                .child(qr_details),
        );
    }

    rows.push(qr_section);

    // Pending approval claims (confirmation code check)
    for pending in &s.device_pairing.pending {
        let approve_id = pending.id.clone();
        let deny_id = pending.id.clone();
        rows.push(
            row()
                .key(format!("settings-pending-device-{}", pending.id))
                .w_full()
                .px(18.0)
                .py(15.0)
                .gap(14.0)
                .center_y()
                .fill(m.accent_surface)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(
                            text(format!("Pairing request: {}", pending.name))
                                .font(k.ty.ui_medium)
                                .color(m.foreground),
                        )
                        .child(
                            row()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    text("Match code on phone:")
                                        .font(k.ty.text_small)
                                        .color(m.muted_foreground),
                                )
                                .child(
                                    row()
                                        .px(10.0)
                                        .py(4.0)
                                        .radius(8.0)
                                        .fill(m.background)
                                        .border(1.0, m.pulse.alpha(0.45))
                                        .child(
                                            text(pending.comparison_code.clone())
                                                .font(TextStyle::new(16.0, 700.0))
                                                .color(m.foreground),
                                        ),
                                ),
                        ),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            Button::new("Approve")
                                .variant(ButtonVariant::Submit)
                                .control_size(ControlSize::Regular)
                                .on_press(move |s: &mut MitsuroUiState| {
                                    s.emit(UiCommand::ApproveDevicePairing {
                                        invitation_id: approve_id.clone(),
                                    });
                                })
                                .build(k)
                                .key(format!("settings-approve-pairing-{}", pending.id)),
                        )
                        .child(
                            Button::new("Deny")
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Regular)
                                .on_press(move |s: &mut MitsuroUiState| {
                                    s.emit(UiCommand::CancelDevicePairing {
                                        invitation_id: deny_id.clone(),
                                    });
                                })
                                .build(k)
                                .key(format!("settings-deny-pairing-{}", pending.id)),
                        ),
                ),
        );
    }

    // Active paired devices list
    let active_devices: Vec<_> = s
        .device_pairing
        .devices
        .iter()
        .filter(|d| d.revoked_at.is_none())
        .collect();
    if active_devices.is_empty() {
        rows.push(
            row()
                .w_full()
                .px(18.0)
                .py(12.0)
                .center_y()
                .child(
                    text("No paired devices yet.")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground)
                        .grow(1.0),
                )
                .child(
                    Button::new("Check Requests")
                        .icon(&ICON_REFRESH)
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut MitsuroUiState| {
                            s.emit(UiCommand::RefreshDevicePairing);
                        })
                        .build(k)
                        .key("settings-refresh-pairing-btn"),
                ),
        );
    } else {
        for device in active_devices {
            let revoke_id = device.id.clone();
            rows.push(
                row()
                    .key(format!("settings-paired-device-{}", device.id))
                    .w_full()
                    .px(18.0)
                    .py(13.0)
                    .gap(12.0)
                    .center_y()
                    .child(icon(&ICON_SMARTPHONE, 15.0).color(m.success))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text(device.name.clone())
                                    .font(k.ty.ui_medium)
                                    .color(m.foreground),
                            )
                            .child(
                                text(format!("ID {}", &device.id[..device.id.len().min(12)]))
                                    .font(k.ty.small)
                                    .color(m.muted_foreground),
                            ),
                    )
                    .child(Badge::new("Paired").variant(BadgeVariant::Accent).build(k))
                    .child(
                        Button::new("Revoke")
                            .variant(ButtonVariant::GhostMuted)
                            .control_size(ControlSize::Regular)
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.emit(UiCommand::RevokePairedDevice {
                                    device_id: revoke_id.clone(),
                                });
                            })
                            .build(k)
                            .key(format!("settings-revoke-device-{}", device.id)),
                    ),
            );
        }
    }

    setting_group(rows, m)
}

fn is_loopback_server_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://[::1]")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("https://localhost")
        || lower.starts_with("https://[::1]")
}

fn compact_copy_pill(
    key: &'static str,
    label: &'static str,
    value: String,
    notice: &'static str,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .h(30.0)
        .px(12.0)
        .radius(999.0)
        .gap(6.0)
        .center_y()
        .fill(m.surface_elevated)
        .hover(k.c.hover)
        .hit()
        .on_press_tx(move |s: &mut MitsuroUiState, tx: &mut Tx| {
            tx.copy(value.clone());
            s.settings_notice = Some(notice.to_string());
        })
        .child(icon(&ICON_COPY, 13.0).color(m.muted_foreground))
        .child(text(label).font(k.ty.small_medium).color(m.foreground))
}

fn build_connection_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let (status_color, status_badge, status_detail, is_local) = match &s.connection {
        ConnectionStatus::Connected { server_url } => (
            m.success,
            "Connected",
            server_url.clone(),
            is_loopback_server_url(server_url),
        ),
        ConnectionStatus::Connecting => (
            m.brass,
            "Connecting",
            "Probing local mitsuro serve…".to_string(),
            true,
        ),
        ConnectionStatus::Disconnected { reason } => {
            (m.error, "Disconnected", reason.clone(), true)
        }
    };

    let mut status_meta = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text("Active authority")
                .font(k.ty.ui_medium)
                .color(m.foreground),
        )
        .child(
            text(status_detail)
                .font(k.ty.mono)
                .color(m.muted_foreground)
                .truncate(),
        );

    let mut runtime_parts = Vec::new();
    if let Some(ref version) = s.server_runtime.version {
        runtime_parts.push(format!("v{version}"));
    }
    if let Some(pid) = s.server_runtime.pid {
        runtime_parts.push(format!("PID {pid}"));
    }
    if matches!(s.connection, ConnectionStatus::Connected { .. }) {
        let count = s.server_runtime.active_agent_streams;
        runtime_parts.push(if count == 1 {
            "1 active run".to_string()
        } else {
            format!("{count} active runs")
        });
    }
    if !runtime_parts.is_empty() {
        status_meta = status_meta.child(
            text(runtime_parts.join(" · "))
                .font(k.ty.text_small)
                .color(m.muted_foreground),
        );
    }
    if s.server_runtime.update_available_local {
        status_meta = status_meta.child(
            text(format!(
                "Update available — Desktop is v{}; restart server when idle to upgrade.",
                s.server_runtime.desktop_version
            ))
            .font(k.ty.text_small)
            .color(m.brass)
            .wrap(),
        );
    }

    let mut status_actions = row().gap(8.0).center_y().child(
        Badge::new(status_badge)
            .variant(
                if matches!(s.connection, ConnectionStatus::Connected { .. }) {
                    BadgeVariant::Accent
                } else {
                    BadgeVariant::Neutral
                },
            )
            .build(k),
    );
    if is_local {
        let restart_label = if s.server_runtime.restarting {
            "Restarting…"
        } else if s.server_runtime.update_available_local {
            "Update & Restart"
        } else {
            "Restart Server"
        };
        let restart_variant = if s.server_runtime.update_available_local {
            ButtonVariant::Submit
        } else {
            ButtonVariant::Ghost
        };
        status_actions = status_actions.child(
            Button::new(restart_label)
                .icon(&ICON_REFRESH)
                .variant(restart_variant)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    if !s.server_runtime.restarting {
                        s.server_runtime.restarting = true;
                        s.emit(UiCommand::RestartLocalServer);
                    }
                })
                .build(k)
                .key("settings-restart-server-btn"),
        );
    }

    let status_row = row()
        .w_full()
        .px(18.0)
        .py(15.0)
        .gap(14.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(status_color))
        .child(status_meta)
        .child(status_actions);

    let endpoint_row = col()
        .w_full()
        .px(18.0)
        .py(15.0)
        .gap(10.0)
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(text("Server URL").font(k.ty.ui_medium).color(m.foreground))
                .child(
                    text("Point Mitsuro Desktop at your local daemon or remote Honey server.")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        TextInput::new(&s.server_url_input)
                            .placeholder("http://127.0.0.1:3000")
                            .width(None)
                            .large()
                            .on_edit(|s: &mut MitsuroUiState| &mut s.server_url_input)
                            .build(k)
                            .key("settings-server-url-input"),
                    ),
                )
                .child(
                    Button::new("Connect")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Large)
                        .on_press(|s: &mut MitsuroUiState| {
                            let url = s.server_url_input.text.trim().to_string();
                            if !url.is_empty() {
                                s.emit(UiCommand::ConnectServer { server_url: url });
                            }
                        })
                        .build(k),
                ),
        );

    let mut page = col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "Connection",
            "Manage the live mitsuro-server runtime behind projects, threads, and tools.",
            Some(
                Button::new("Refresh")
                    .icon(&ICON_REFRESH)
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshWorkspace))
                    .build(k),
            ),
            k,
            m,
        ))
        .child(setting_group(vec![status_row, endpoint_row], m));

    if matches!(s.connection, ConnectionStatus::Connected { .. }) {
        page = page.child(group_label("Remote access & mobile pairing", m));
        if let Some(ref access) = s.server_access {
            let next_enabled = !access.remote_access_enabled;
            let remote_toggle_row = row()
                .key("settings-remote-access-row")
                .w_full()
                .px(18.0)
                .py(15.0)
                .gap(16.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            text("Allow remote connections")
                                .font(k.ty.ui_medium)
                                .color(m.foreground),
                        )
                        .child(
                            text("Accept authenticated Mitsuro Mobile and Web connections over Tailscale HTTPS.")
                                .font(k.ty.text_small)
                                .color(m.muted_foreground)
                                .wrap(),
                        ),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            Badge::new(if access.remote_access_enabled {
                                "Enabled"
                            } else {
                                "Disabled"
                            })
                            .variant(if access.remote_access_enabled {
                                BadgeVariant::Accent
                            } else {
                                BadgeVariant::Neutral
                            })
                            .build(k),
                        )
                        .child(
                            Button::new(if access.remote_access_enabled {
                                "Disable"
                            } else {
                                "Enable"
                            })
                            .variant(if access.remote_access_enabled {
                                ButtonVariant::Ghost
                            } else {
                                ButtonVariant::Submit
                            })
                            .control_size(ControlSize::Regular)
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.emit(UiCommand::SetRemoteAccess {
                                    enabled: next_enabled,
                                });
                            })
                            .build(k)
                            .key("settings-remote-access-toggle"),
                        ),
                );

            let (ts_color, ts_label, ts_variant) = match access.tailscale_status.as_str() {
                "available" => (m.success, "Ready", BadgeVariant::Accent),
                "port_mismatch" => (m.brass, "Port mismatch", BadgeVariant::Neutral),
                "not_configured" => (m.brass, "Needs setup", BadgeVariant::Neutral),
                "offline" => (m.error, "Offline", BadgeVariant::Neutral),
                "not_installed" => (m.muted_foreground, "Not installed", BadgeVariant::Neutral),
                _ => (m.error, "Error", BadgeVariant::Neutral),
            };

            let mut ts_body = col().grow(1.0).min_w(0.0).gap(4.0).child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(el().size(8.0, 8.0).radius(4.0).fill(ts_color))
                    .child(
                        text("Tailscale HTTPS")
                            .font(k.ty.ui_medium)
                            .color(m.foreground),
                    )
                    .child(spacer())
                    .child(Badge::new(ts_label).variant(ts_variant).build(k)),
            );

            if let Some(ref ts_url) = access.tailscale_url {
                ts_body = ts_body.child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(
                            text(ts_url.clone())
                                .font(k.ty.mono)
                                .color(m.foreground)
                                .grow(1.0)
                                .truncate(),
                        )
                        .child(compact_copy_pill(
                            "settings-copy-tailscale-url",
                            "Copy URL",
                            ts_url.clone(),
                            "Copied Tailscale URL to clipboard.",
                            k,
                            m,
                        )),
                );
            }
            if let Some(ref detail) = access.tailscale_detail {
                let detail_color = if access.tailscale_status == "available" {
                    m.muted_foreground
                } else {
                    m.brass
                };
                ts_body = ts_body.child(
                    text(detail.clone())
                        .font(k.ty.text_small)
                        .color(detail_color)
                        .wrap(),
                );
            }

            let tailscale_row = row()
                .key("settings-tailscale-row")
                .w_full()
                .px(18.0)
                .py(15.0)
                .child(ts_body);

            let token_display = if let Some(ref revealed) = access.revealed_token {
                revealed.clone()
            } else if access.remote_access_token_available {
                "mitsuro_remote_••••••••••••••••".to_string()
            } else {
                "Enable remote access to generate a token.".to_string()
            };

            let mut pairing_actions = row().w_full().gap(8.0).flex_wrap().center_y();
            if access.remote_access_enabled && access.tailscale_url.is_some() {
                pairing_actions = pairing_actions.child(
                    Button::new("Copy Mobile Pair Link")
                        .icon(&ICON_SMARTPHONE)
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut MitsuroUiState| {
                            s.emit(UiCommand::CopyRemotePairingLink);
                        })
                        .build(k)
                        .key("settings-copy-pairing-link"),
                );
            }
            if access.remote_access_token_available {
                let is_revealed = access.revealed_token.is_some();
                pairing_actions = pairing_actions.child(
                    Button::new(if is_revealed {
                        "Hide Token"
                    } else {
                        "Reveal Token"
                    })
                    .icon(&ICON_EYE)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut MitsuroUiState| {
                        if is_revealed {
                            if let Some(ref mut a) = s.server_access {
                                a.revealed_token = None;
                            }
                        } else {
                            s.emit(UiCommand::RevealRemoteToken);
                        }
                    })
                    .build(k)
                    .key("settings-reveal-token"),
                );
                if let Some(ref tok) = access.revealed_token {
                    pairing_actions = pairing_actions.child(compact_copy_pill(
                        "settings-copy-token",
                        "Copy Token",
                        tok.clone(),
                        "Copied remote access token to clipboard.",
                        k,
                        m,
                    ));
                }
                pairing_actions = pairing_actions.child(
                    Button::new("Rotate Token")
                        .icon(&ICON_REFRESH)
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut MitsuroUiState| {
                            s.emit(UiCommand::RotateRemoteToken);
                        })
                        .build(k)
                        .key("settings-rotate-token"),
                );
            }

            let pairing_row = col()
                .key("settings-pairing-row")
                .w_full()
                .px(18.0)
                .py(15.0)
                .gap(10.0)
                .child(
                    col()
                        .w_full()
                        .gap(3.0)
                        .child(
                            text("Owner access token (advanced)")
                                .font(k.ty.ui_medium)
                                .color(m.foreground),
                        )
                        .child(
                            text("Fallback shared owner token for manual setup or automation. Prefer QR pairing above for phones.")
                                .font(k.ty.text_small)
                                .color(m.muted_foreground)
                                .wrap(),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .px(12.0)
                        .py(9.0)
                        .radius(10.0)
                        .fill(m.surface_elevated)
                        .child(
                            text(token_display)
                                .font(k.ty.mono)
                                .color(m.foreground)
                                .truncate(),
                        ),
                )
                .child(pairing_actions);

            page = page
                .child(build_device_pairing_group(
                    s,
                    access.remote_access_enabled,
                    k,
                    m,
                ))
                .child(group_label("Remote access & Tailscale", m))
                .child(setting_group(
                    vec![remote_toggle_row, tailscale_row, pairing_row],
                    m,
                ));
        } else {
            page = page.child(setting_group(
                vec![row().w_full().px(18.0).py(15.0).child(
                    text("Loading remote access configuration…")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground),
                )],
                m,
            ));
        }
    }

    page
}

fn build_provider_row(
    prov: &crate::state::ProviderStatusView,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let pid = prov.id.clone();
    let pid_oauth = prov.id.clone();
    let pid_edit = prov.id.clone();
    let pid_url_edit = prov.id.clone();
    let pid_ctx_edit = prov.id.clone();
    let pid_save = prov.id.clone();
    let pid_del = prov.id.clone();
    let is_local = prov.is_local;
    let default_url_seed = prov
        .base_url
        .clone()
        .or_else(|| prov.default_base_url.clone())
        .unwrap_or_default();
    let default_url_for_open = default_url_seed.clone();
    let default_url_for_save = default_url_seed.clone();
    let default_ctx_seed = prov
        .context_window
        .map(|limit| limit.to_string())
        .unwrap_or_default();
    let default_ctx_for_open = default_ctx_seed.clone();
    let is_editing = s.editing_provider_id.as_deref() == Some(prov.id.as_str());

    let status_text = if is_local {
        if prov.configured {
            "Connected"
        } else {
            "Not configured"
        }
    } else if prov.has_oauth {
        "OAuth"
    } else if prov.configured {
        "API Key"
    } else {
        "Not configured"
    };

    let mut title_col = col().min_w(0.0).gap(2.0).child(
        text(prov.name.clone())
            .font(k.ty.ui_medium)
            .color(m.foreground),
    );
    if is_local {
        if let Some(url_label) = prov
            .base_url
            .as_deref()
            .or(prov.default_base_url.as_deref())
        {
            let subtitle = match prov.context_window {
                Some(limit) => format!("{url_label} · {limit} ctx"),
                None => url_label.to_string(),
            };
            title_col = title_col.child(
                text(subtitle)
                    .font(k.ty.mono)
                    .color(m.muted_foreground)
                    .truncate(),
            );
        }
    }

    let provider_glyph = provider_icon(&prov.id)
        .or_else(|| provider_icon(&prov.name))
        .unwrap_or(&ICON_MODEL);

    let mut header_row = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(if prov.configured {
            m.success
        } else {
            m.muted_foreground.alpha(0.45)
        }))
        .child(
            row()
                .size(28.0, 28.0)
                .radius(8.0)
                .center()
                .fill(m.surface_elevated)
                .child(icon(provider_glyph, 15.0).color(if prov.configured {
                    m.foreground
                } else {
                    m.muted_foreground
                })),
        )
        .child(title_col)
        .child(
            Badge::new(status_text)
                .variant(if prov.configured {
                    BadgeVariant::Accent
                } else {
                    BadgeVariant::Subtle
                })
                .build(k),
        )
        .child(spacer());

    if prov.supports_oauth {
        header_row = header_row.child(
            Button::new(if prov.has_oauth {
                "Re-sign in"
            } else {
                "Sign in"
            })
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .on_press(move |s: &mut MitsuroUiState| {
                s.settings_notice = Some(format!("Starting browser sign-in for {}…", pid_oauth));
                s.emit(UiCommand::StartProviderOAuth {
                    provider_id: pid_oauth.clone(),
                });
            })
            .build(k),
        );
    }

    header_row = header_row.child(
        Button::new(if is_editing {
            "Close"
        } else if is_local {
            if prov.configured {
                "Edit endpoint"
            } else {
                "Connect"
            }
        } else if prov.configured {
            "Update key"
        } else {
            "Configure"
        })
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut MitsuroUiState| {
            if s.editing_provider_id.as_deref() == Some(pid.as_str()) {
                s.editing_provider_id = None;
            } else {
                s.provider_key_inputs
                    .entry(pid.clone())
                    .or_insert_with(|| TextEdit::new(""));
                if is_local {
                    s.provider_url_inputs
                        .entry(pid.clone())
                        .or_insert_with(|| TextEdit::new(&default_url_for_open));
                    s.provider_context_inputs
                        .entry(pid.clone())
                        .or_insert_with(|| TextEdit::new(&default_ctx_for_open));
                }
                s.editing_provider_id = Some(pid.clone());
            }
        })
        .build(k),
    );

    let mut item = col()
        .key(format!("provider-row-{}", prov.id))
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .child(header_row);

    if s.oauth_paste_provider_id.as_deref() == Some(prov.id.as_str()) {
        let pid_submit = prov.id.clone();
        let paste_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                el().grow(1.0).min_w(0.0).child(
                    TextInput::new(&s.oauth_code_input)
                        .placeholder("Paste authorization code from browser…")
                        .width(None)
                        .large()
                        .on_edit(|s: &mut MitsuroUiState| &mut s.oauth_code_input)
                        .build(k)
                        .key(format!("oauth-code-input-{}", prov.id)),
                ),
            )
            .child(
                Button::new("Complete Sign-in")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Large)
                    .on_press(move |s: &mut MitsuroUiState| {
                        let code = s.oauth_code_input.text.trim().to_string();
                        if !code.is_empty() {
                            s.oauth_code_input = TextEdit::new("");
                            s.settings_notice =
                                Some(format!("Exchanging authorization code for {}…", pid_submit));
                            s.emit(UiCommand::SubmitOAuthCode {
                                provider_id: pid_submit.clone(),
                                code,
                            });
                        }
                    })
                    .build(k),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.oauth_paste_provider_id = None;
                        s.oauth_code_input = TextEdit::new("");
                    })
                    .build(k),
            );
        item = item.child(paste_row);
    }

    if is_editing {
        if is_local {
            let url_draft = s
                .provider_url_inputs
                .get(&prov.id)
                .cloned()
                .unwrap_or_else(|| TextEdit::new(&default_url_seed));
            let ctx_draft = s
                .provider_context_inputs
                .get(&prov.id)
                .cloned()
                .unwrap_or_else(|| TextEdit::new(&default_ctx_seed));
            let key_draft = s
                .provider_key_inputs
                .get(&prov.id)
                .cloned()
                .unwrap_or_else(|| TextEdit::new(""));
            let placeholder_url = prov
                .default_base_url
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:8080".to_string());

            let url_row = row()
                .w_full()
                .gap(8.0)
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        TextInput::new(&url_draft)
                            .placeholder(placeholder_url)
                            .width(None)
                            .large()
                            .on_edit(move |s: &mut MitsuroUiState| {
                                s.provider_url_inputs
                                    .entry(pid_url_edit.clone())
                                    .or_insert_with(|| TextEdit::new(""))
                            })
                            .build(k)
                            .key(format!("provider-url-input-{}", prov.id)),
                    ),
                )
                .child(
                    el().w(180.0).child(
                        TextInput::new(&ctx_draft)
                            .placeholder("Max ctx (e.g. 10240)")
                            .width(None)
                            .large()
                            .on_edit(move |s: &mut MitsuroUiState| {
                                s.provider_context_inputs
                                    .entry(pid_ctx_edit.clone())
                                    .or_insert_with(|| TextEdit::new(""))
                            })
                            .build(k)
                            .key(format!("provider-ctx-input-{}", prov.id)),
                    ),
                );

            let mut actions = row().w_full().gap(8.0).child(
                el().grow(1.0).min_w(0.0).child(
                    TextInput::new(&key_draft)
                        .placeholder("Optional API key (leave empty for local/LAN)…")
                        .width(None)
                        .secure()
                        .large()
                        .on_edit(move |s: &mut MitsuroUiState| {
                            s.provider_key_inputs
                                .entry(pid_edit.clone())
                                .or_insert_with(|| TextEdit::new(""))
                        })
                        .build(k),
                ),
            );
            actions = actions.child(
                Button::new(if prov.configured { "Save" } else { "Connect" })
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Large)
                    .on_press(move |s: &mut MitsuroUiState| {
                        let base_url = s
                            .provider_url_inputs
                            .get(&pid_save)
                            .map(|e| e.text.trim().to_string())
                            .filter(|v| !v.is_empty())
                            .unwrap_or_else(|| default_url_for_save.clone());
                        let api_key = s
                            .provider_key_inputs
                            .get(&pid_save)
                            .map(|e| e.text.trim().to_string())
                            .unwrap_or_default();
                        let raw_ctx = s
                            .provider_context_inputs
                            .get(&pid_save)
                            .map(|e| e.text.trim().to_string())
                            .unwrap_or_default();
                        let context_window = if raw_ctx.is_empty() {
                            None
                        } else {
                            match raw_ctx.parse::<usize>() {
                                Ok(limit) if limit >= 4_096 => Some(limit),
                                _ => {
                                    s.settings_notice = Some(
                                        "Context limit must be a number of at least 4096 tokens."
                                            .to_string(),
                                    );
                                    return;
                                }
                            }
                        };
                        if !base_url.is_empty() {
                            s.provider_key_inputs
                                .insert(pid_save.clone(), TextEdit::new(""));
                            s.editing_provider_id = None;
                            s.emit(UiCommand::SaveLocalProvider {
                                provider_id: pid_save.clone(),
                                base_url,
                                api_key,
                                context_window,
                            });
                        }
                    })
                    .build(k),
            );
            if prov.configured {
                actions = actions.child(
                    Button::new("Disconnect")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Large)
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.editing_provider_id = None;
                            s.emit(UiCommand::DeleteProviderKey {
                                provider_id: pid_del.clone(),
                            });
                        })
                        .build(k),
                );
            }
            item = item.child(col().w_full().gap(8.0).child(url_row).child(actions));
        } else {
            let draft = s
                .provider_key_inputs
                .get(&prov.id)
                .cloned()
                .unwrap_or_else(|| TextEdit::new(""));
            let key_placeholder = if prov.id == "opencode_go" || prov.id == "opencode" {
                "Paste OpenCode Console API key (oc_sk_...)…"
            } else {
                "Paste provider API key…"
            };
            let mut actions = row().w_full().gap(8.0).child(
                el().grow(1.0).min_w(0.0).child(
                    TextInput::new(&draft)
                        .placeholder(key_placeholder)
                        .width(None)
                        .secure()
                        .large()
                        .on_edit(move |s: &mut MitsuroUiState| {
                            s.provider_key_inputs
                                .entry(pid_edit.clone())
                                .or_insert_with(|| TextEdit::new(""))
                        })
                        .build(k),
                ),
            );
            actions = actions.child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Large)
                    .on_press(move |s: &mut MitsuroUiState| {
                        let key = s
                            .provider_key_inputs
                            .get(&pid_save)
                            .map(|e| e.text.trim().to_string())
                            .unwrap_or_default();
                        if !key.is_empty() {
                            s.provider_key_inputs
                                .insert(pid_save.clone(), TextEdit::new(""));
                            s.editing_provider_id = None;
                            s.emit(UiCommand::SaveProviderKey {
                                provider_id: pid_save.clone(),
                                api_key: key,
                            });
                        }
                    })
                    .build(k),
            );
            if prov.configured {
                actions = actions.child(
                    Button::new("Remove")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Large)
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.editing_provider_id = None;
                            s.emit(UiCommand::DeleteProviderKey {
                                provider_id: pid_del.clone(),
                            });
                        })
                        .build(k),
                );
            }
            item = item.child(actions);
        }
    }

    item
}

fn build_providers_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let cloud_rows: Vec<El> = s
        .providers
        .iter()
        .filter(|prov| !prov.is_local)
        .map(|prov| build_provider_row(prov, s, k, m))
        .collect();
    let local_rows: Vec<El> = s
        .providers
        .iter()
        .filter(|prov| prov.is_local)
        .map(|prov| build_provider_row(prov, s, k, m))
        .collect();

    let mut content = col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "Providers",
            "Cloud credentials and local/LAN endpoints stored on your Mitsuro server. Saving refreshes the live model catalog.",
            Some(
                Button::new("Refresh")
                    .icon(&ICON_REFRESH)
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshSettingsData))
                    .build(k),
            ),
            k,
            m,
        ));

    if s.providers.is_empty() {
        content = content.child(setting_group(
            vec![row().w_full().px(18.0).py(18.0).child(
                text("No providers loaded yet. Connect to mitsuro-server and click Refresh.")
                    .font(k.ty.ui)
                    .color(m.muted_foreground),
            )],
            m,
        ));
    } else {
        if !cloud_rows.is_empty() {
            content = content.child(
                col()
                    .w_full()
                    .gap(8.0)
                    .child(group_label("Cloud providers", m))
                    .child(setting_group(cloud_rows, m)),
            );
        }
        if !local_rows.is_empty() {
            content = content.child(
                col()
                    .w_full()
                    .gap(8.0)
                    .child(group_label("Local & self-hosted", m))
                    .child(setting_group(local_rows, m)),
            );
        }
    }

    content
}

fn build_skills_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut rows: Vec<El> = Vec::new();
    if s.skills.is_empty() {
        rows.push(
            row().w_full().px(18.0).py(18.0).child(
                text("No skills found in ~/.mitsuro/skills or project .mitsuro/skills.")
                    .font(k.ty.ui)
                    .color(m.muted_foreground),
            ),
        );
    } else {
        for skill in &s.skills {
            let toggle_name = skill.name.clone();
            let target_enabled = !skill.enabled;
            rows.push(
                col()
                    .key(format!("skill-{}", skill.name))
                    .w_full()
                    .px(18.0)
                    .py(14.0)
                    .gap(5.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text(skill.name.clone())
                                    .font(k.ty.ui_medium)
                                    .color(m.foreground),
                            )
                            .child(
                                Badge::new(skill.source.clone())
                                    .variant(BadgeVariant::Subtle)
                                    .build(k),
                            )
                            .child(spacer())
                            .child(
                                Button::new(if skill.enabled { "Enabled" } else { "Off" })
                                    .variant(if skill.enabled {
                                        ButtonVariant::Submit
                                    } else {
                                        ButtonVariant::GhostMuted
                                    })
                                    .control_size(ControlSize::Small)
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        if let Some(item) =
                                            s.skills.iter_mut().find(|i| i.name == toggle_name)
                                        {
                                            item.enabled = target_enabled;
                                        }
                                        s.emit(UiCommand::ToggleSkill {
                                            name: toggle_name.clone(),
                                            enabled: target_enabled,
                                        });
                                    })
                                    .build(k)
                                    .key(format!("skill-toggle-{}", skill.name)),
                            ),
                    )
                    .child(
                        text(skill.description.clone())
                            .font(k.ty.text_small)
                            .color(m.muted_foreground)
                            .wrap(),
                    ),
            );
        }
    }

    col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "Skills",
            "Skills start off by default. Opt in per skill below to advertise it to the model, or invoke any skill explicitly with /<name>.",
            Some(
                Button::new("Refresh")
                    .icon(&ICON_REFRESH)
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshSkills))
                    .build(k),
            ),
            k,
            m,
        ))
        .child(setting_group(rows, m))
}

fn build_memory_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut rows: Vec<El> = Vec::new();
    if s.memories.is_empty() {
        rows.push(
            row()
                .w_full()
                .px(18.0)
                .py(18.0)
                .child(
                    text("No memories stored yet. Mitsuro also injects ~/.mitsuro/USER.md and MEMORY.md automatically.")
                        .font(k.ty.ui)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
        );
    } else {
        for mem in &s.memories {
            rows.push(
                col()
                    .key(format!("mem-{}", mem.id))
                    .w_full()
                    .px(18.0)
                    .py(14.0)
                    .gap(5.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text(mem.title.clone())
                                    .font(k.ty.ui_medium)
                                    .color(m.foreground),
                            )
                            .child(
                                Badge::new(mem.memory_type.clone())
                                    .variant(BadgeVariant::Subtle)
                                    .build(k),
                            )
                            .child(spacer())
                            .child(
                                text(mem.updated_at.clone())
                                    .font(k.ty.small)
                                    .color(m.muted_foreground),
                            ),
                    )
                    .child(
                        text(mem.preview.clone())
                            .font(k.ty.text_small)
                            .color(m.muted_foreground)
                            .wrap(),
                    ),
            );
        }
    }

    col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "Memory",
            "Durable project and user memories retrieved automatically across threads.",
            Some(
                Button::new("Refresh")
                    .icon(&ICON_REFRESH)
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshSettingsData))
                    .build(k),
            ),
            k,
            m,
        ))
        .child(setting_group(rows, m))
}

fn build_mcp_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut rows: Vec<El> = Vec::new();
    if s.mcp_servers.is_empty() {
        rows.push(
            row().w_full().px(18.0).py(18.0).child(
                text("No MCP servers configured on mitsuro-server.")
                    .font(k.ty.ui)
                    .color(m.muted_foreground),
            ),
        );
    } else {
        for srv in &s.mcp_servers {
            let mut item = col()
                .key(format!("mcp-{}", srv.name))
                .w_full()
                .px(18.0)
                .py(14.0)
                .gap(5.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(el().size(8.0, 8.0).radius(4.0).fill(if srv.connected {
                            m.success
                        } else {
                            m.error
                        }))
                        .child(
                            text(srv.name.clone())
                                .font(k.ty.ui_medium)
                                .color(m.foreground),
                        )
                        .child(
                            Badge::new(srv.server_type.clone())
                                .variant(BadgeVariant::Subtle)
                                .build(k),
                        )
                        .child(spacer())
                        .child(
                            Badge::new(format!("{} tools", srv.tool_count))
                                .variant(BadgeVariant::Neutral)
                                .build(k),
                        ),
                );
            if let Some(ref err) = srv.error {
                item = item.child(text(err.clone()).font(k.ty.small).color(m.error).wrap());
            }
            rows.push(item);
        }
    }

    col()
        .w_full()
        .gap(18.0)
        .child(section_header(
            "MCP Servers",
            "Model Context Protocol tool providers attached to your Mitsuro server.",
            Some(
                Button::new("Refresh")
                    .icon(&ICON_REFRESH)
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshSettingsData))
                    .build(k),
            ),
            k,
            m,
        ))
        .child(setting_group(rows, m))
}

fn build_about_section(k: &Kit, m: MitsuroTokens) -> El {
    let shortcuts = [
        ("New thread", "Ctrl / Cmd + N"),
        ("Toggle Projects & Threads sidebar", "Ctrl / Cmd + B"),
        ("Toggle Tasks / Schedules / Git inspector", "Ctrl / Cmd + I"),
        ("Open or close Settings", "Ctrl / Cmd + ,"),
        ("Toggle Model picker in message bar", "Ctrl / Cmd + M"),
        (
            "Zoom text larger / smaller / reset",
            "Ctrl / Cmd + = / - / 0",
        ),
        ("Send message / insert newline", "Enter / Shift + Enter"),
        ("Close popover, subagent, or cancel stream", "Escape"),
    ];

    let shortcut_rows: Vec<El> = shortcuts
        .into_iter()
        .map(|(desc, keys)| {
            row()
                .w_full()
                .px(18.0)
                .py(12.0)
                .center_y()
                .child(text(desc).font(k.ty.ui).color(m.foreground))
                .child(spacer())
                .child(Badge::new(keys).variant(BadgeVariant::Neutral).build(k))
        })
        .collect();

    let about_row = row()
        .w_full()
        .px(18.0)
        .py(16.0)
        .gap(14.0)
        .center_y()
        .child(icon(&MITSURO_HEX_MARK, 24.0).color(m.brass))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Mitsuro Desktop · v0.10.1")
                        .font(k.ty.ui_medium)
                        .color(m.foreground),
                )
                .child(
                    text("Honeycomb Technologies · Native 120Hz Rune + wgpu + WGSL Liquid Glass")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
        );

    col()
        .w_full()
        .gap(20.0)
        .child(section_header(
            "Shortcuts & About",
            "Keyboard navigation and desktop build information.",
            None,
            k,
            m,
        ))
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(group_label("Keyboard shortcuts", m))
                .child(setting_group(shortcut_rows, m)),
        )
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(group_label("Application", m))
                .child(setting_group(vec![about_row], m)),
        )
}
