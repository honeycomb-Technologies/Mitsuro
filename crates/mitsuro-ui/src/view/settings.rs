//! Full Settings surface for Mitsuro Rune desktop (Appearance & Scale, Server Connection,
//! AI Providers & API Keys, Skills, Hermes Memory, MCP Servers, and Shortcuts/About).

use rune::{El, ScrollSpec, TextEdit, TextStyle, col, el, icon, row, spacer, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Card, ControlSize, Divider, Kit, TextInput,
};

use crate::brand::{
    ICON_BACK, ICON_MEMORY, ICON_MODEL, ICON_PLUG, ICON_REFRESH, ICON_SETTINGS, ICON_SHIELD,
    ICON_SKILLS, ICON_THEME, MITSURO_HEX_MARK,
};
use crate::state::{
    ActiveSurface, ConnectionStatus, MitsuroUiState, SettingsSection, UiCommand,
};
use crate::tokens::{MitsuroTokens, UiScale};

pub(super) fn build_settings_surface(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    compact: bool,
) -> El {
    let top_bar = row()
        .key("settings-header")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(12.0)
        .center_y()
        .border(1.0, m.border)
        .fill(m.surface)
        .child(
            Button::new("Back to Thread")
                .icon(&ICON_BACK)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| {
                    s.active_surface = ActiveSurface::Workspace;
                })
                .build(k)
                .key("settings-back-btn"),
        )
        .child(
            text("Settings")
                .font(TextStyle::new(20.0, 640.0))
                .color(m.foreground),
        )
        .child(spacer())
        .child(
            Button::new("Refresh")
                .icon(&ICON_REFRESH)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| {
                    s.emit(UiCommand::RefreshSettingsData);
                })
                .build(k)
                .key("settings-refresh-btn"),
        );

    let mut nav_items = if compact {
        row().key("settings-nav-compact").w_full().px(16.0).py(10.0).gap(6.0).flex_wrap()
    } else {
        col().key("settings-nav").w(220.0).h_full().padding(14.0).gap(6.0).fill(m.surface)
    };

    for section in SettingsSection::ALL {
        let active = s.settings_section == section;
        let glyph = section_icon(section);
        let btn = row()
            .key(format!("settings-tab-{}", section.label()))
            .role("button")
            .label(section.label())
            .h(38.0)
            .px(12.0)
            .radius(10.0)
            .gap(10.0)
            .center_y()
            .fill(if active {
                m.accent_surface
            } else {
                rune::Color::TRANSPARENT
            })
            .border(
                1.0,
                if active {
                    m.pulse.alpha(0.45)
                } else {
                    rune::Color::TRANSPARENT
                },
            )
            .hover(k.c.hover)
            .hit()
            .on_press(move |s: &mut MitsuroUiState| {
                s.settings_section = section;
            })
            .child(icon(glyph, 16.0).color(if active {
                m.pulse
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
        nav_items = nav_items.child(if compact { btn } else { btn.w_full() });
    }

    let detail_inner = match s.settings_section {
        SettingsSection::Appearance => build_appearance_section(s, k, m),
        SettingsSection::Connection => build_connection_section(s, k, m),
        SettingsSection::Providers => build_providers_section(s, k, m),
        SettingsSection::Skills => build_skills_section(s, k, m),
        SettingsSection::Memory => build_memory_section(s, k, m),
        SettingsSection::Mcp => build_mcp_section(s, k, m),
        SettingsSection::About => build_about_section(k, m),
    };

    let mut detail_col = col()
        .key("settings-detail-inner")
        .w_full()
        .max_w(760.0)
        .padding(24.0)
        .gap(18.0);

    if let Some(ref notice) = s.settings_notice {
        detail_col = detail_col.child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .radius(12.0)
                .fill(m.accent_surface)
                .border(1.0, m.pulse.alpha(0.4))
                .child(text(notice.clone()).font(k.ty.ui).color(m.foreground).grow(1.0))
                .child(
                    Button::new("Dismiss")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut MitsuroUiState| s.settings_notice = None)
                        .build(k),
                ),
        );
    }

    detail_col = detail_col.child(detail_inner);

    let detail_scroll = col()
        .key("settings-detail-scroll")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .items_center()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(detail_col);

    let body = if compact {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(nav_items)
            .child(Divider::horizontal().build(k))
            .child(detail_scroll)
    } else {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(nav_items)
            .child(Divider::vertical().build(k))
            .child(detail_scroll)
    };

    col()
        .key("settings-surface")
        .w_full()
        .h_full()
        .fill(m.background)
        .child(top_bar)
        .child(body)
}

fn section_icon(section: SettingsSection) -> &'static rune::Icon {
    match section {
        SettingsSection::Appearance => &ICON_THEME,
        SettingsSection::Connection => &ICON_SHIELD,
        SettingsSection::Providers => &ICON_MODEL,
        SettingsSection::Skills => &ICON_SKILLS,
        SettingsSection::Memory => &ICON_MEMORY,
        SettingsSection::Mcp => &ICON_PLUG,
        SettingsSection::About => &ICON_SETTINGS,
    }
}

fn build_appearance_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let theme_row = row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .child(
            Button::new("Dark")
                .variant(if s.dark_override == Some(true) {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| s.dark_override = Some(true))
                .build(k)
                .key("settings-theme-dark"),
        )
        .child(
            Button::new("Light")
                .variant(if s.dark_override == Some(false) {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| s.dark_override = Some(false))
                .build(k)
                .key("settings-theme-light"),
        )
        .child(
            Button::new("System")
                .variant(if s.dark_override.is_none() {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| s.dark_override = None)
                .build(k)
                .key("settings-theme-system"),
        );

    let scale_row = row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .child(scale_button(UiScale::Standard, s.ui_scale, k))
        .child(scale_button(UiScale::Comfortable, s.ui_scale, k))
        .child(scale_button(UiScale::Large, s.ui_scale, k));

    let glass_row = row()
        .w_full()
        .gap(10.0)
        .child(
            Button::new("Full WGSL Liquid Glass")
                .variant(if s.liquid_glass_enabled {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| s.liquid_glass_enabled = true)
                .build(k),
        )
        .child(
            Button::new("Solid Graphite Surfaces")
                .variant(if !s.liquid_glass_enabled {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Large)
                .on_press(|s: &mut MitsuroUiState| s.liquid_glass_enabled = false)
                .build(k),
        );

    col()
        .w_full()
        .gap(16.0)
        .child(
            Card::new()
                .title("Theme", Some(&ICON_THEME))
                .description("Graphite Brass dark clear foundation or warm alabaster light mode.")
                .accent(m.pulse)
                .child(theme_row)
                .build(k),
        )
        .child(
            Card::new()
                .title("Interface Scale", Some(&ICON_SETTINGS))
                .description("Adjust typography and workspace density for your display.")
                .accent(m.brass)
                .child(scale_row)
                .build(k),
        )
        .child(
            Card::new()
                .title("Liquid Glass Optics", Some(&MITSURO_HEX_MARK))
                .description("GPU superellipse refraction, chromatic dispersion, and frosted dual-filter backdrop.")
                .accent(m.thinking)
                .child(glass_row)
                .build(k),
        )
}

fn scale_button(target: UiScale, current: UiScale, k: &Kit) -> El {
    Button::new(target.label())
        .variant(if current == target {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Neutral
        })
        .control_size(ControlSize::Large)
        .on_press(move |s: &mut MitsuroUiState| s.ui_scale = target)
        .build(k)
        .key(format!("settings-scale-{}", target.label()))
}

fn build_connection_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let (status_badge, status_detail) = match &s.connection {
        ConnectionStatus::Connected { server_url } => ("Connected", server_url.clone()),
        ConnectionStatus::Connecting => ("Connecting", "Probing local mitsuro serve…".to_string()),
        ConnectionStatus::Disconnected { reason } => ("Disconnected", reason.clone()),
    };

    Card::new()
        .title("Server Connection", Some(&ICON_SHIELD))
        .description("Mitsuro desktop connects directly to your local or remote mitsuro-server instance.")
        .accent(m.success)
        .child(
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(Badge::new(status_badge).variant(BadgeVariant::Accent).build(k))
                        .child(text(status_detail).font(k.ty.mono).color(m.foreground).wrap()),
                )
                .child(
                    TextInput::new(&s.server_url_input)
                        .placeholder("http://127.0.0.1:4193")
                        .large()
                        .on_edit(|s: &mut MitsuroUiState| &mut s.server_url_input)
                        .build(k)
                        .key("settings-server-url-input"),
                )
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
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
                        )
                        .child(
                            Button::new("Refresh Workspace")
                                .icon(&ICON_REFRESH)
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Large)
                                .on_press(|s: &mut MitsuroUiState| {
                                    s.emit(UiCommand::RefreshWorkspace);
                                })
                                .build(k),
                        ),
                ),
        )
        .build(k)
}

fn build_providers_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut list = col().w_full().gap(10.0);
    if s.providers.is_empty() {
        list = list.child(
            text("No providers loaded yet. Connect to mitsuro-server and click Refresh.")
                .font(k.ty.ui)
                .color(m.muted_foreground),
        );
    } else {
        for prov in &s.providers {
            let pid = prov.id.clone();
            let pid_edit = prov.id.clone();
            let pid_save = prov.id.clone();
            let pid_del = prov.id.clone();
            let is_editing = s.editing_provider_id.as_deref() == Some(prov.id.as_str());

            let status_text = if prov.has_oauth {
                "OAuth"
            } else if prov.configured {
                "API Key"
            } else {
                "Not set"
            };

            let mut item = col()
                .key(format!("provider-card-{}", prov.id))
                .w_full()
                .padding(14.0)
                .radius(12.0)
                .fill(m.surface)
                .border(1.0, m.border)
                .gap(10.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(
                            el().size(8.0, 8.0)
                                .radius(4.0)
                                .fill(if prov.configured {
                                    m.success
                                } else {
                                    m.muted_foreground.alpha(0.5)
                                }),
                        )
                        .child(
                            text(prov.name.clone())
                                .font(k.ty.body_medium)
                                .color(m.foreground),
                        )
                        .child(
                            Badge::new(status_text)
                                .variant(if prov.configured {
                                    BadgeVariant::Accent
                                } else {
                                    BadgeVariant::Subtle
                                })
                                .build(k),
                        )
                        .child(spacer())
                        .child(
                            Button::new(if is_editing {
                                "Close"
                            } else if prov.configured {
                                "Update Key"
                            } else {
                                "Set API Key"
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
                                    s.editing_provider_id = Some(pid.clone());
                                }
                            })
                            .build(k),
                        ),
                );

            if is_editing {
                let draft = s
                    .provider_key_inputs
                    .get(&prov.id)
                    .cloned()
                    .unwrap_or_else(|| TextEdit::new(""));
                let mut actions = row().w_full().gap(8.0).child(
                    Button::new("Save Key")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Regular)
                        .on_press(move |s: &mut MitsuroUiState| {
                            let key = s
                                .provider_key_inputs
                                .get(&pid_save)
                                .map(|e| e.text.trim().to_string())
                                .unwrap_or_default();
                            if !key.is_empty() {
                                s.provider_key_inputs.insert(pid_save.clone(), TextEdit::new(""));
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
                        Button::new("Remove Key")
                            .variant(ButtonVariant::Danger)
                            .control_size(ControlSize::Regular)
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.editing_provider_id = None;
                                s.emit(UiCommand::DeleteProviderKey {
                                    provider_id: pid_del.clone(),
                                });
                            })
                            .build(k),
                    );
                }

                item = item
                    .child(
                        TextInput::new(&draft)
                            .placeholder("Paste provider API key…")
                            .secure()
                            .large()
                            .on_edit(move |s: &mut MitsuroUiState| {
                                s.provider_key_inputs
                                    .entry(pid_edit.clone())
                                    .or_insert_with(|| TextEdit::new(""))
                            })
                            .build(k),
                    )
                    .child(actions);
            }

            list = list.child(item);
        }
    }

    Card::new()
        .title("AI Providers & Credentials", Some(&ICON_MODEL))
        .description("Configure provider API keys stored on your Mitsuro server. Saving refreshes the model catalog.")
        .accent(m.pulse)
        .child(list)
        .build(k)
}

fn build_skills_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut list = col().w_full().gap(8.0);
    if s.skills.is_empty() {
        list = list.child(
            text("No skills found in ~/.mitsuro/skills or project .mitsuro/skills.")
                .font(k.ty.ui)
                .color(m.muted_foreground),
        );
    } else {
        for skill in &s.skills {
            list = list.child(
                col()
                    .key(format!("skill-{}", skill.name))
                    .w_full()
                    .padding(12.0)
                    .radius(12.0)
                    .fill(m.surface)
                    .border(1.0, m.border)
                    .gap(4.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(text(skill.name.clone()).font(k.ty.ui_medium).color(m.foreground))
                            .child(Badge::new(skill.source.clone()).variant(BadgeVariant::Subtle).build(k))
                            .child(spacer())
                            .child(
                                Badge::new(if skill.enabled { "enabled" } else { "disabled" })
                                    .variant(if skill.enabled {
                                        BadgeVariant::Accent
                                    } else {
                                        BadgeVariant::Neutral
                                    })
                                    .build(k),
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

    Card::new()
        .title("Skills (SKILL.md)", Some(&ICON_SKILLS))
        .description("Reusable procedures loaded from global and project skill directories.")
        .accent(m.brass)
        .action(
            Button::new("Refresh")
                .icon(&ICON_REFRESH)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshSkills))
                .build(k),
        )
        .child(list)
        .build(k)
}

fn build_memory_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut list = col().w_full().gap(8.0);
    if s.memories.is_empty() {
        list = list.child(
            text("No memories stored yet. Mitsuro also injects ~/.mitsuro/USER.md and MEMORY.md automatically.")
                .font(k.ty.ui)
                .color(m.muted_foreground)
                .wrap(),
        );
    } else {
        for mem in &s.memories {
            list = list.child(
                col()
                    .key(format!("mem-{}", mem.id))
                    .w_full()
                    .padding(12.0)
                    .radius(12.0)
                    .fill(m.surface)
                    .border(1.0, m.border)
                    .gap(5.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(text(mem.title.clone()).font(k.ty.ui_medium).color(m.foreground))
                            .child(Badge::new(mem.memory_type.clone()).variant(BadgeVariant::Subtle).build(k))
                            .child(spacer())
                            .child(text(mem.updated_at.clone()).font(k.ty.small).color(m.muted_foreground)),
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

    Card::new()
        .title("Memory & Context", Some(&ICON_MEMORY))
        .description("Persistent project and user memories retrieved across threads.")
        .accent(m.thinking)
        .child(list)
        .build(k)
}

fn build_mcp_section(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let mut list = col().w_full().gap(8.0);
    if s.mcp_servers.is_empty() {
        list = list.child(
            text("No MCP servers configured on mitsuro-server.")
                .font(k.ty.ui)
                .color(m.muted_foreground),
        );
    } else {
        for srv in &s.mcp_servers {
            let mut item = col()
                .key(format!("mcp-{}", srv.name))
                .w_full()
                .padding(12.0)
                .radius(12.0)
                .fill(m.surface)
                .border(1.0, m.border)
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().size(8.0, 8.0)
                                .radius(4.0)
                                .fill(if srv.connected { m.success } else { m.error }),
                        )
                        .child(text(srv.name.clone()).font(k.ty.ui_medium).color(m.foreground))
                        .child(Badge::new(srv.server_type.clone()).variant(BadgeVariant::Subtle).build(k))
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
            list = list.child(item);
        }
    }

    Card::new()
        .title("MCP Servers", Some(&ICON_PLUG))
        .description("Model Context Protocol tool providers connected to your server.")
        .accent(m.pulse)
        .child(list)
        .build(k)
}

fn build_about_section(k: &Kit, m: MitsuroTokens) -> El {
    let shortcuts = [
        ("Ctrl / Cmd + N", "New thread"),
        ("Ctrl / Cmd + B", "Toggle Projects & Threads sidebar"),
        ("Ctrl / Cmd + I", "Toggle Tasks / Schedules / Git inspector"),
        ("Ctrl / Cmd + ,", "Open or close Settings"),
        ("Ctrl / Cmd + M", "Toggle Model picker in message bar"),
        ("Enter / Shift+Enter", "Send message / insert newline"),
        ("Escape", "Close popover or cancel active stream"),
    ];

    let mut shortcut_rows = col().w_full().gap(8.0);
    for (keys, desc) in shortcuts {
        shortcut_rows = shortcut_rows.child(
            row()
                .w_full()
                .center_y()
                .child(text(desc).font(k.ty.ui).color(m.foreground))
                .child(spacer())
                .child(Badge::new(keys).variant(BadgeVariant::Neutral).build(k)),
        );
    }

    col()
        .w_full()
        .gap(16.0)
        .child(
            Card::new()
                .title("Keyboard Shortcuts", Some(&ICON_SETTINGS))
                .accent(m.pulse)
                .child(shortcut_rows)
                .build(k),
        )
        .child(
            Card::new()
                .title("Mitsuro Desktop", Some(&MITSURO_HEX_MARK))
                .description("Honeycomb Technologies · Native 120Hz Rune + wgpu + WGSL Liquid Glass client")
                .accent(m.brass)
                .child(
                    text("Version 0.10.1 — backed by mitsuro-server HTTP/SSE & mitsuro-protocol")
                        .font(k.ty.mono)
                        .color(m.muted_foreground),
                )
                .build(k),
        )
}
