//! Floating WGSL Liquid Glass composer bar, Model/Provider Popover, and Approval card.
//!
//! All active turn controls live directly inside the floating message bar (matching
//! Mitsuro's iOS/Expo ChatBar): Model picker, Thinking effort cycle, Fast mode toggle,
//! Build/Plan work mode, Supervised/YOLO permission mode, and workspace/token status.

use rune::{
    col, el, icon, row, spacer, text, text_input, Color, El, Key, KeyEvent, ScrollSpec, TextEdit,
    Tx,
};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, Spinner, TextInput};

use crate::brand::{
    provider_icon, ICON_AGENT, ICON_ARROW_DOWN, ICON_BOLT, ICON_BRAIN, ICON_CHECK,
    ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_CODE, ICON_MODEL, ICON_PLAN, ICON_PLAY,
    ICON_QUESTION, ICON_REFRESH, ICON_SEND, ICON_SHIELD, ICON_STOP,
};
use crate::liquid_glass::{liquid_glass_backdrop, LiquidGlassKind, COMPOSER_CORNER_RADIUS};
use crate::state::{
    FollowUpMode, MitsuroUiState, ModelOption, PendingApprovalView, PendingInteractionUi,
    PermissionModeUi, PlanTaskPreviewUi, QuestionItemUi, RecoveryNoticeView, ThinkingLevelUi,
    ToolFamily, UiCommand, WorkModeUi,
};
use crate::tokens::{LayoutMetrics, MitsuroTokens};
use crate::work_phase::{
    build_subagent_dock_model, format_compact_tokens, ChildAgentStatus, DockSubagentItem,
    SubagentDockModel,
};

/// Apply either Mitsuro's calm matte-elevated Graphite Brass card chrome (default) or
/// optional WGSL Liquid Glass optics (when enabled in Settings → Appearance).
fn apply_surface_chrome(
    card: El,
    glass_key: &'static str,
    kind: LiquidGlassKind,
    glass_enabled: bool,
    radius: f32,
    border_override: Option<Color>,
    m: MitsuroTokens,
) -> El {
    if glass_enabled {
        card.child(liquid_glass_backdrop(glass_key, kind, m.dark, radius))
    } else {
        let default_border = if m.dark {
            Color::WHITE.alpha(0.09)
        } else {
            Color::BLACK.alpha(0.11)
        };
        let shadow_alpha = match (kind, m.dark) {
            (LiquidGlassKind::Bar, true) => 0.40,
            (LiquidGlassKind::Card, true) => 0.46,
            (LiquidGlassKind::Bar, false) => 0.08,
            (LiquidGlassKind::Card, false) => 0.10,
        };
        card.fill(m.surface_elevated)
            .border(1.0, border_override.unwrap_or(default_border))
            .shadow(8.0, 26.0, Color::BLACK.alpha(shadow_alpha))
    }
}

/// Build the floating bottom dock (error banner, recovery banner, interactive prompts,
/// subagent stack + inline jump-to-bottom bar, and two-tier composer bar).
pub(super) fn build_composer_dock(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let mut dock = col()
        .key("floating-composer-dock")
        .pin(
            Some(metrics.side_pad),
            None,
            Some(metrics.side_pad),
            Some(20.0),
        )
        .items_center()
        .gap(10.0);

    if let Some(ref banner) = s.status_banner {
        dock = dock.child(
            row()
                .key("status-banner")
                .w_full()
                .max_w(metrics.composer_max_w)
                .px(16.0)
                .py(10.0)
                .radius(14.0)
                .fill(k.c.danger.bg)
                .border(1.0, k.c.danger.border)
                .gap(10.0)
                .center_y()
                .child(
                    text(banner.clone())
                        .font(k.ty.ui)
                        .color(k.c.danger.fg)
                        .wrap()
                        .grow(1.0),
                )
                .child(
                    Button::new("Dismiss")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut MitsuroUiState| s.status_banner = None)
                        .build(k),
                ),
        );
    }

    if let Some(ref recovery) = s.recovery_notice {
        dock = dock.child(build_recovery_banner(recovery, k, m));
    }

    if let Some(ref interaction) = s.pending_interaction {
        match interaction {
            PendingInteractionUi::ToolApproval(approval) => {
                dock = dock.child(build_approval_glass_card(
                    approval,
                    k,
                    m,
                    s.liquid_glass_enabled,
                ));
            }
            PendingInteractionUi::AskUserQuestion { questions, .. } => {
                dock = dock.child(build_ask_user_glass_card(s, questions, k, m));
            }
            PendingInteractionUi::PlanConfirm {
                title,
                task_count,
                tasks,
                ..
            } => {
                dock = dock.child(build_plan_confirm_glass_card(
                    title,
                    *task_count,
                    tasks,
                    k,
                    m,
                    s.liquid_glass_enabled,
                ));
            }
        }
    }

    let subagent_model =
        build_subagent_dock_model(&s.child_agents, &s.turns, s.active_thread_id.as_deref());
    let show_jump = !s.turns.is_empty() && !s.transcript_at_bottom && s.active_subagent.is_none();

    if subagent_model.is_some() || show_jump {
        let mut action_row = row()
            .key("subagent-jump-inline-row")
            .w_full()
            .max_w(metrics.composer_max_w)
            .gap(10.0)
            .items_end();

        if let Some(ref model) = subagent_model {
            action_row = action_row.child(build_subagent_dock_card(s, model, k, m));
        } else {
            action_row = action_row.child(spacer());
        }

        if show_jump {
            action_row = action_row.child(build_jump_to_latest_pill(k, m, metrics));
        }

        dock = dock.child(action_row);
    }

    dock.child(build_liquid_glass_composer(s, k, m, metrics))
}

fn build_jump_to_latest_pill(k: &Kit, m: MitsuroTokens, metrics: LayoutMetrics) -> El {
    row()
        .key("scroll-to-bottom-btn")
        .role("button")
        .label("Jump to latest message")
        .h(metrics.control_h.max(34.0))
        .px(13.0)
        .radius(999.0)
        .gap(6.0)
        .center_y()
        .fill(m.surface_elevated)
        .border(1.0, m.glass_border_light)
        .shadow(
            4.0,
            14.0,
            Color::BLACK.alpha(if m.dark { 0.34 } else { 0.10 }),
        )
        .hover(k.c.hover)
        .hit()
        .on_press_tx(|s: &mut MitsuroUiState, tx: &mut Tx| {
            s.transcript_at_bottom = true;
            tx.scroll_to_bottom("transcript-scroll");
        })
        .child(icon(&ICON_ARROW_DOWN, 14.0).color(m.pulse))
        .child(text("Latest").font(k.ty.small_medium).color(m.foreground))
}

fn build_subagent_dock_card(
    s: &MitsuroUiState,
    model: &SubagentDockModel,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let is_running = model.running_count > 0;
    let accent = if is_running {
        m.pulse
    } else if model.failed_count > 0 && model.completed_count == 0 {
        m.error
    } else {
        m.success
    };
    let expanded = s.subagent_dock_expanded;
    let has_stack_peek = !expanded && model.total_count > 1;

    let card_border = Some(if is_running {
        m.pulse.alpha(0.36)
    } else {
        m.glass_border
    });

    let card_body = if expanded {
        let header = row()
            .key("subagent-dock-toggle")
            .role("button")
            .label("Collapse active subagents")
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .hover(k.c.hover)
            .hit()
            .on_press(|s: &mut MitsuroUiState| {
                s.subagent_dock_expanded = false;
                s.subagent_archive_expanded = false;
            })
            .child(if is_running {
                Spinner::new().size(14.0).color(m.pulse).build(k)
            } else {
                icon(&ICON_AGENT, 15.0).color(accent)
            })
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(model.headline.clone())
                            .font(k.ty.ui_medium)
                            .color(m.foreground)
                            .truncate(),
                    )
                    .child(
                        text("Click a subagent to view its conversation")
                            .font(k.ty.small)
                            .color(m.muted_foreground)
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .px(9.0)
                    .py(3.0)
                    .radius(999.0)
                    .fill(accent.alpha(0.16))
                    .child(
                        text(model.counter_label.clone())
                            .font(k.ty.small_medium)
                            .color(accent),
                    ),
            )
            .child(icon(&ICON_CHEVRON_DOWN, 14.0).color(m.muted_foreground));

        let mut list = col().w_full().px(8.0).py(6.0).gap(2.0);
        for agent in &model.agents {
            list = list.child(build_subagent_dock_item_row(agent, false, k, m));
        }

        if model.archived_count > 0 {
            let arch_open = s.subagent_archive_expanded;
            let mut arch_section = col()
                .key("subagent-archive-section")
                .w_full()
                .pt(4.0)
                .gap(2.0)
                .child(el().w_full().h(1.0).fill(m.border))
                .child(
                    row()
                        .key("subagent-archive-toggle")
                        .role("button")
                        .label(format!("Previous subagents ({})", model.archived_count))
                        .w_full()
                        .px(8.0)
                        .py(7.0)
                        .radius(8.0)
                        .gap(6.0)
                        .center_y()
                        .hover(k.c.hover)
                        .hit()
                        .on_press(|s: &mut MitsuroUiState| {
                            s.subagent_archive_expanded = !s.subagent_archive_expanded;
                        })
                        .child(
                            text(format!("Previous subagents ({})", model.archived_count))
                                .font(k.ty.small_medium)
                                .color(m.muted_foreground)
                                .grow(1.0),
                        )
                        .child(
                            icon(
                                if arch_open {
                                    &ICON_CHEVRON_DOWN
                                } else {
                                    &ICON_CHEVRON_RIGHT
                                },
                                12.0,
                            )
                            .color(m.muted_foreground),
                        ),
                );
            if arch_open {
                for arch in &model.archived_agents {
                    arch_section =
                        arch_section.child(build_subagent_dock_item_row(arch, true, k, m));
                }
            }
            list = list.child(arch_section);
        }

        col()
            .w_full()
            .child(header)
            .child(el().w_full().h(1.0).fill(m.border))
            .child(
                col()
                    .w_full()
                    .max_h(260.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(list),
            )
    } else {
        row()
            .key("subagent-dock-toggle")
            .role("button")
            .label(format!("{}. Click to expand subagents", model.headline))
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .hover(k.c.hover)
            .hit()
            .on_press(|s: &mut MitsuroUiState| {
                s.subagent_dock_expanded = true;
            })
            .child(if is_running {
                Spinner::new().size(14.0).color(m.pulse).build(k)
            } else {
                el().size(8.0, 8.0).radius(4.0).fill(accent)
            })
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(model.headline.clone())
                            .font(k.ty.ui_medium)
                            .color(m.foreground)
                            .truncate(),
                    )
                    .child(
                        text(model.subtitle.clone())
                            .font(k.ty.small)
                            .color(m.muted_foreground)
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .px(9.0)
                    .py(3.0)
                    .radius(999.0)
                    .fill(accent.alpha(0.16))
                    .child(
                        text(model.counter_label.clone())
                            .font(k.ty.small_medium)
                            .color(accent),
                    ),
            )
            .child(icon(&ICON_CHEVRON_RIGHT, 14.0).color(m.muted_foreground))
    };

    let main_card = apply_surface_chrome(
        el().key("subagent-dock-card").w_full().radius(15.0),
        "subagent-dock-glass",
        LiquidGlassKind::Card,
        s.liquid_glass_enabled,
        15.0,
        card_border,
        m,
    )
    .child(card_body);

    let mut stack = col().key("subagent-dock-wrapper").grow(1.0).min_w(0.0);
    if has_stack_peek {
        stack = stack.child(row().w_full().px(14.0).child(
            el().w_full().h(5.0).radius(8.0).fill(m.surface).border(
                1.0,
                if is_running {
                    m.pulse.alpha(0.24)
                } else {
                    m.border
                },
            ),
        ));
    }
    stack.child(main_card)
}

fn build_subagent_dock_item_row(
    agent: &DockSubagentItem,
    archived: bool,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let row_color = if archived {
        m.muted_foreground
    } else {
        match agent.status {
            ChildAgentStatus::Running => m.pulse,
            ChildAgentStatus::Completed => m.success,
            ChildAgentStatus::Failed | ChildAgentStatus::Cancelled => m.error,
        }
    };
    let mut meta_parts: Vec<String> = Vec::new();
    if agent.status == ChildAgentStatus::Running {
        if let Some(ref tool) = agent.current_tool {
            meta_parts.push(format!("running {tool}"));
        } else {
            meta_parts.push("working".to_string());
        }
    } else {
        meta_parts.push(agent.status.badge().to_ascii_lowercase());
    }
    if agent.tool_calls > 0 {
        meta_parts.push(if agent.tool_calls == 1 {
            "1 tool".to_string()
        } else {
            format!("{} tools", agent.tool_calls)
        });
    }
    if let Some(tok) = format_compact_tokens(agent.tokens_used) {
        meta_parts.push(tok);
    }

    let mut item = row()
        .key(format!(
            "subagent-row-{}{}",
            if archived { "arch-" } else { "" },
            agent.id
        ))
        .w_full()
        .px(10.0)
        .py(8.0)
        .radius(10.0)
        .gap(10.0)
        .center_y()
        .hover(k.c.hover);

    if let Some(cid) = agent.child_session_id.clone() {
        let title = agent.title.clone();
        item = item
            .role("button")
            .label(format!("Inspect subagent {}", agent.title))
            .hit()
            .on_press(move |s: &mut MitsuroUiState| {
                s.open_subagent(cid.clone(), title.clone());
            });
    }

    item = item
        .child(if agent.status == ChildAgentStatus::Running {
            Spinner::new().size(13.0).color(m.pulse).build(k)
        } else {
            el().size(7.0, 7.0).radius(4.0).fill(row_color)
        })
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(agent.title.clone())
                        .font(if archived {
                            k.ty.text_small
                        } else {
                            k.ty.ui_medium
                        })
                        .color(if archived {
                            m.muted_foreground
                        } else {
                            m.foreground
                        })
                        .truncate(),
                )
                .child(
                    text(meta_parts.join(" · "))
                        .font(k.ty.small)
                        .color(m.muted_foreground)
                        .truncate(),
                ),
        )
        .child(
            text(agent.status.badge())
                .font(k.ty.small_medium)
                .color(row_color),
        );

    if agent.child_session_id.is_some() {
        item = item.child(icon(&ICON_CHEVRON_RIGHT, 13.0).color(m.muted_foreground));
    }
    item
}

pub(super) fn build_thinking_picker_popover(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let levels = s.available_thinking_levels();
    let active = s.thinking_level;
    let model_label = s.active_model_label();

    let header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(icon(&ICON_BRAIN, 17.0).color(m.thinking))
        .child(
            text("Thinking Effort")
                .font(k.ty.body_medium)
                .color(m.foreground),
        )
        .child(
            text(model_label)
                .font(k.ty.text_small)
                .color(m.muted_foreground)
                .truncate(),
        )
        .child(rune::spacer())
        .child(
            Button::new("Close")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| s.thinking_picker_open = false)
                .build(k)
                .key("thinking-picker-close"),
        );

    let mut list = col().key("thinking-list-rows").w_full().gap(4.0);
    for level in levels {
        let is_active = level == active;
        list = list.child(
            row()
                .key(format!("thinking-opt-{}", level.as_wire_str()))
                .role("button")
                .label(format!("Thinking effort: {}", level.title()))
                .w_full()
                .px(12.0)
                .py(9.0)
                .radius(10.0)
                .gap(10.0)
                .center_y()
                .fill(if is_active {
                    m.thinking_bg
                } else {
                    rune::Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if is_active {
                        m.thinking.alpha(0.42)
                    } else {
                        rune::Color::TRANSPARENT
                    },
                )
                .hover(k.c.hover)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| s.set_thinking_level(level))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(level.title())
                                .font(if is_active { k.ty.ui_medium } else { k.ty.ui })
                                .color(m.foreground),
                        )
                        .child(
                            text(level.description())
                                .font(k.ty.text_small)
                                .color(m.muted_foreground)
                                .truncate(),
                        ),
                )
                .child(if is_active {
                    icon(&ICON_CHECK, 16.0).color(m.thinking)
                } else {
                    el().size(16.0, 16.0)
                }),
        );
    }

    let popover = apply_surface_chrome(
        el().key("thinking-picker-popover")
            .w_full()
            .max_w(460.0)
            .radius(16.0),
        "thinking-picker-glass",
        LiquidGlassKind::Card,
        s.liquid_glass_enabled,
        16.0,
        None,
        m,
    );

    popover.child(
        col()
            .w_full()
            .px(16.0)
            .py(14.0)
            .gap(10.0)
            .child(header)
            .child(el().w_full().h(1.0).fill(m.border))
            .child(list),
    )
}

pub(super) fn build_model_picker_popover(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let providers = s.model_providers();
    let total_configured = s.configured_models().len();
    let filtered = s.filtered_models();
    let active_id = s.active_model.as_deref();
    let active_key = s.active_model_key.as_ref();

    let mut provider_pills = row()
        .key("model-provider-pills")
        .w_full()
        .gap(6.0)
        .flex_wrap();
    let all_selected = s.model_provider_filter.is_none();
    provider_pills = provider_pills.child(
        Button::new("All")
            .variant(if all_selected {
                ButtonVariant::Contrast
            } else {
                ButtonVariant::GhostMuted
            })
            .control_size(ControlSize::Regular)
            .on_press(|s: &mut MitsuroUiState| s.model_provider_filter = None)
            .build(k)
            .key("provider-filter-all"),
    );
    for prov in providers {
        let p_clone = prov.clone();
        let selected = s.model_provider_filter.as_deref() == Some(prov.as_str());
        let mut pill_btn = Button::new(prov.clone())
            .variant(if selected {
                ButtonVariant::Contrast
            } else {
                ButtonVariant::GhostMuted
            })
            .control_size(ControlSize::Regular)
            .on_press(move |s: &mut MitsuroUiState| {
                s.model_provider_filter = Some(p_clone.clone());
            });
        if let Some(glyph) = provider_icon(&prov) {
            pill_btn = pill_btn.icon(glyph);
        }
        provider_pills =
            provider_pills.child(pill_btn.build(k).key(format!("provider-filter-{prov}")));
    }

    let search = TextInput::new(&s.model_search_input)
        .placeholder("Filter models by name or provider…")
        .leading_icon(k.glyph.search)
        .width(None)
        .large()
        .on_edit(|s: &mut MitsuroUiState| &mut s.model_search_input)
        .build(k)
        .key("model-search-input");

    let mut list = col().key("model-list-rows").w_full().gap(4.0);
    if filtered.is_empty() {
        list = list.child(
            row().w_full().py(18.0).center().child(
                text(if total_configured == 0 {
                    "No configured providers yet — add a key in Settings → Providers."
                } else {
                    "No models match your filter."
                })
                .font(k.ty.ui)
                .color(m.muted_foreground),
            ),
        );
    } else {
        for model in &filtered {
            list = list.child(build_model_row(model, active_id, active_key, k, m));
        }
    }

    let header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(icon(&ICON_MODEL, 18.0).color(m.pulse))
        .child(
            text("Select Model")
                .font(k.ty.body_medium)
                .color(m.foreground),
        )
        .child(
            Badge::new(format!("{total_configured} available"))
                .variant(BadgeVariant::Subtle)
                .build(k),
        )
        .child(spacer())
        .child(
            Button::new("Refresh")
                .icon(&ICON_REFRESH)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.emit(UiCommand::RefreshModels);
                })
                .build(k)
                .key("model-picker-refresh-btn"),
        )
        .child(
            Button::new("Providers")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.open_settings(Some(crate::state::SettingsSection::Providers));
                })
                .build(k),
        )
        .child(
            Button::new("Close")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| s.model_picker_open = false)
                .build(k),
        );

    let card = apply_surface_chrome(
        el().key("model-picker-popover")
            .w_full()
            .max_w(860.0)
            .radius(16.0),
        "model-popover-glass",
        LiquidGlassKind::Card,
        s.liquid_glass_enabled,
        16.0,
        None,
        m,
    );

    let list_h = ((filtered.len().max(1) as f32) * 66.0).min(300.0);

    card.child(
        col()
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .child(header)
            .child(provider_pills)
            .child(search)
            .child(
                col()
                    .key("model-list-scroll")
                    .w_full()
                    .h(list_h)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .scroll_edge_fade(18.0)
                    .child(list),
            ),
    )
}

fn build_model_row(
    model: &ModelOption,
    active_id: Option<&str>,
    active_key: Option<&serde_json::Value>,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let selected = match (model.key.as_ref(), active_key) {
        (Some(mk), Some(ak)) => mk == ak,
        _ => active_id == Some(model.id.as_str()),
    };

    let ctx_label = if model.context_window >= 1_000_000 {
        format!("{}M", model.context_window / 1_000_000)
    } else if model.context_window >= 1_000 {
        format!("{}k", model.context_window / 1_000)
    } else {
        String::new()
    };

    let model_id = model.id.clone();
    let model_key = model.key.clone();
    let supports_fast = model.supports_fast_mode;
    let selected_option = model.clone();

    let model_glyph = provider_icon(&model.provider_id)
        .or_else(|| provider_icon(&model.provider))
        .unwrap_or(&ICON_MODEL);

    let mut row_el = row()
        .key(format!("model-opt-{}-{}", model.provider_id, model.id))
        .role("button")
        .label(model.display_name.clone())
        .w_full()
        .px(12.0)
        .py(10.0)
        .radius(12.0)
        .gap(10.0)
        .center_y()
        .fill(if selected {
            m.accent_surface
        } else {
            rune::Color::TRANSPARENT
        })
        .border(
            1.0,
            if selected {
                m.pulse.alpha(0.45)
            } else {
                rune::Color::TRANSPARENT
            },
        )
        .hover(k.c.hover)
        .press(k.c.pressed)
        .hit()
        .on_press(move |s: &mut MitsuroUiState| {
            s.active_model = Some(model_id.clone());
            s.active_model_key = model_key.clone();
            if !supports_fast && s.fast_mode {
                s.fast_mode = false;
                s.emit(UiCommand::SetFastMode { enabled: false });
            }
            let next_thinking =
                MitsuroUiState::normalize_thinking_for_model(s.thinking_level, &selected_option);
            if next_thinking != s.thinking_level {
                s.thinking_level = next_thinking;
                s.emit(UiCommand::SetThinkingLevel {
                    level: next_thinking,
                });
            }
            s.model_picker_open = false;
            s.emit(UiCommand::SelectModel {
                model_id: model_id.clone(),
                model_key: model_key.clone(),
            });
        })
        .child(
            row()
                .size(26.0, 26.0)
                .radius(7.0)
                .center()
                .fill(if selected {
                    m.surface_elevated
                } else {
                    m.surface
                })
                .border(
                    1.0,
                    if selected {
                        m.pulse.alpha(0.35)
                    } else {
                        m.border
                    },
                )
                .child(icon(model_glyph, 14.0).color(if selected {
                    m.pulse
                } else {
                    m.foreground
                })),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(model.display_name.clone())
                        .font(k.ty.ui_medium)
                        .color(m.foreground)
                        .truncate(),
                )
                .child(
                    text(format!("{}  ·  {}", model.provider, model.id))
                        .font(k.ty.small)
                        .color(m.muted_foreground)
                        .truncate(),
                ),
        );

    if !ctx_label.is_empty() {
        row_el = row_el.child(Badge::new(ctx_label).variant(BadgeVariant::Subtle).build(k));
    }
    if model.supports_thinking {
        row_el = row_el.child(icon(&ICON_BRAIN, 15.0).color(m.thinking));
    }
    if model.supports_fast_mode {
        row_el = row_el.child(icon(&ICON_BOLT, 15.0).color(m.brass));
    }
    if selected {
        row_el = row_el.child(icon(&ICON_CHECK, 16.0).color(m.pulse));
    }
    row_el
}

fn build_recovery_banner(recovery: &RecoveryNoticeView, k: &Kit, m: MitsuroTokens) -> El {
    let mut bar = row()
        .key("recovery-banner")
        .w_full()
        .max_w(860.0)
        .px(16.0)
        .py(11.0)
        .radius(14.0)
        .fill(m.brass_bg)
        .border(1.0, m.brass.alpha(0.45))
        .gap(12.0)
        .center_y()
        .child(icon(&ICON_SHIELD, 17.0).color(m.brass))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(recovery.headline.clone())
                        .font(k.ty.ui_medium)
                        .color(m.foreground),
                )
                .child(
                    text(recovery.detail.clone())
                        .font(k.ty.small)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
        );

    if recovery.resumable_objective.is_some() {
        bar = bar.child(
            Button::new("Resume")
                .icon(&ICON_PLAY)
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| s.resume_recovery())
                .build(k)
                .key("recovery-resume-btn"),
        );
    }

    bar.child(
        Button::new("Dismiss")
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Regular)
            .on_press(|s: &mut MitsuroUiState| s.recovery_notice = None)
            .build(k)
            .key("recovery-dismiss-btn"),
    )
}

fn build_approval_glass_card(
    approval: &PendingApprovalView,
    k: &Kit,
    m: MitsuroTokens,
    glass_enabled: bool,
) -> El {
    let sid_approve = approval.session_id.clone();
    let cid_approve = approval.tool_call_id.clone();
    let sid_deny = approval.session_id.clone();
    let cid_deny = approval.tool_call_id.clone();
    let display_tool = ToolFamily::display_label(&approval.tool_name);

    let card = apply_surface_chrome(
        el().key("approval-glass-card")
            .w_full()
            .max_w(860.0)
            .radius(15.0),
        "approval-glass-bg",
        LiquidGlassKind::Card,
        glass_enabled,
        15.0,
        Some(m.brass.alpha(0.55)),
        m,
    );

    let mut inner = col().w_full().px(18.0).py(14.0).gap(10.0).child(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(icon(&ICON_SHIELD, 19.0).color(m.brass))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(format!("Approval required · {display_tool}"))
                            .font(k.ty.body_medium)
                            .color(m.foreground),
                    )
                    .child(
                        text(approval.summary.clone())
                            .font(k.ty.text_small)
                            .color(m.muted_foreground)
                            .truncate(),
                    ),
            )
            .child(
                Button::new("Deny")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.set_pending_interaction(None);
                        s.emit(UiCommand::ApproveTool {
                            session_id: sid_deny.clone(),
                            tool_call_id: cid_deny.clone(),
                            approved: false,
                        });
                    })
                    .build(k)
                    .key("approval-deny-btn"),
            )
            .child(
                Button::new("Approve")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.set_pending_interaction(None);
                        s.emit(UiCommand::ApproveTool {
                            session_id: sid_approve.clone(),
                            tool_call_id: cid_approve.clone(),
                            approved: true,
                        });
                    })
                    .build(k)
                    .key("approval-approve-btn"),
            ),
    );

    if let Some(ref detail) = approval.details {
        let trimmed = detail.trim();
        if !trimmed.is_empty() && trimmed != approval.summary.trim() {
            let preview: String = trimmed.lines().take(5).collect::<Vec<_>>().join("\n");
            inner = inner.child(
                el().w_full()
                    .px(12.0)
                    .py(8.0)
                    .radius(10.0)
                    .fill(m.code_surface)
                    .border(1.0, m.border)
                    .child(
                        text(preview)
                            .font(k.ty.mono)
                            .color(m.foreground)
                            .wrap()
                            .selectable(true),
                    ),
            );
        }
    }

    card.child(inner)
}

fn build_ask_user_glass_card(
    s: &MitsuroUiState,
    questions: &[QuestionItemUi],
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let can_submit = s.can_submit_ask_user();
    let q_count = questions.len();

    let header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(icon(&ICON_QUESTION, 18.0).color(m.pulse))
        .child(
            text("Mitsuro needs your input")
                .font(k.ty.body_medium)
                .color(m.foreground),
        )
        .child(
            Badge::new(if q_count == 1 {
                "1 question".to_string()
            } else {
                format!("{q_count} questions")
            })
            .variant(BadgeVariant::Subtle)
            .build(k),
        );

    let mut q_list = col().w_full().gap(10.0);
    for (qi, q) in questions.iter().enumerate() {
        let mut q_block = col().key(format!("ask-q-{qi}")).w_full().gap(5.0);

        let mut title_row = row().w_full().gap(8.0).center_y();
        if !q.header.trim().is_empty() {
            title_row = title_row.child(
                el().px(8.0)
                    .py(2.0)
                    .radius(6.0)
                    .fill(m.accent_surface)
                    .border(1.0, m.pulse.alpha(0.35))
                    .child(
                        text(q.header.clone())
                            .font(k.ty.small_medium)
                            .color(m.foreground),
                    ),
            );
        }
        if q.multi_select {
            title_row = title_row.child(
                text("Select all that apply")
                    .font(k.ty.small)
                    .color(m.muted_foreground),
            );
        }
        q_block = q_block.child(title_row).child(
            text(q.question.clone())
                .font(k.ty.ui_medium)
                .color(m.foreground)
                .wrap(),
        );

        let mut opts_col = col().w_full().gap(5.0);
        for (oi, opt) in q.options.iter().enumerate() {
            let is_selected = q.selected.iter().any(|sel| sel == &opt.label);
            let opt_label = opt.label.clone();

            let indicator = if q.multi_select {
                row()
                    .size(16.0, 16.0)
                    .radius(4.0)
                    .center()
                    .fill(if is_selected {
                        m.accent
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.5,
                        if is_selected {
                            m.pulse
                        } else {
                            m.muted_foreground.alpha(0.6)
                        },
                    )
                    .child(if is_selected {
                        icon(&ICON_CHECK, 11.0).color(m.on_accent)
                    } else {
                        el().size(11.0, 11.0)
                    })
            } else {
                row()
                    .size(16.0, 16.0)
                    .radius(8.0)
                    .center()
                    .border(
                        1.5,
                        if is_selected {
                            m.pulse
                        } else {
                            m.muted_foreground.alpha(0.6)
                        },
                    )
                    .child(if is_selected {
                        el().size(8.0, 8.0).radius(4.0).fill(m.pulse)
                    } else {
                        el().size(8.0, 8.0)
                    })
            };

            let mut text_col = col().grow(1.0).min_w(0.0).gap(2.0).child(
                text(opt.label.clone())
                    .font(if is_selected { k.ty.ui_medium } else { k.ty.ui })
                    .color(m.foreground)
                    .wrap(),
            );
            if let Some(ref desc) = opt.description {
                if !desc.trim().is_empty() {
                    text_col = text_col.child(
                        text(desc.clone())
                            .font(k.ty.small)
                            .color(m.muted_foreground)
                            .wrap(),
                    );
                }
            }

            opts_col = opts_col.child(
                row()
                    .key(format!("ask-opt-{qi}-{oi}"))
                    .role("button")
                    .label(format!("{}: {}", q.header, opt.label))
                    .w_full()
                    .px(10.0)
                    .py(6.0)
                    .radius(10.0)
                    .gap(9.0)
                    .center_y()
                    .fill(if is_selected {
                        m.accent_surface
                    } else {
                        m.surface.alpha(0.65)
                    })
                    .border(
                        1.0,
                        if is_selected {
                            m.pulse.alpha(0.55)
                        } else {
                            m.border
                        },
                    )
                    .hover(k.c.hover)
                    .hit()
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.toggle_question_option(qi, &opt_label);
                    })
                    .child(indicator)
                    .child(text_col),
            );
        }
        q_block = q_block.child(opts_col);

        let custom_draft = s
            .ask_user_custom_inputs
            .get(&qi)
            .cloned()
            .unwrap_or_else(|| TextEdit::new(""));
        q_block = q_block.child(
            TextInput::new(&custom_draft)
                .placeholder("Or type a custom answer…")
                .width(None)
                .on_edit(move |s: &mut MitsuroUiState| {
                    s.ask_user_custom_inputs
                        .entry(qi)
                        .or_insert_with(|| TextEdit::new(""))
                })
                .build(k)
                .key(format!("ask-custom-{qi}")),
        );

        q_list = q_list.child(q_block);
    }

    let footer =
        row()
            .w_full()
            .center_y()
            .gap(10.0)
            .child(
                text(if can_submit {
                    "Ready to continue with your selections."
                } else {
                    "Answer every question to continue."
                })
                .font(k.ty.small)
                .color(m.muted_foreground),
            )
            .child(spacer())
            .child(
                row()
                    .key("ask-user-submit-btn")
                    .role("button")
                    .label("Submit Answers")
                    .h(34.0)
                    .px(14.0)
                    .radius(10.0)
                    .gap(7.0)
                    .center()
                    .fill(if can_submit {
                        m.accent
                    } else {
                        m.surface_strong
                    })
                    .border(
                        1.0,
                        if can_submit {
                            m.pulse.alpha(0.55)
                        } else {
                            m.border
                        },
                    )
                    .hover(if can_submit {
                        m.accent_pressed
                    } else {
                        m.surface_strong
                    })
                    .hit()
                    .on_press(|s: &mut MitsuroUiState| {
                        s.submit_ask_user();
                    })
                    .child(icon(&ICON_SEND, 14.0).color(if can_submit {
                        m.on_accent
                    } else {
                        m.muted_foreground
                    }))
                    .child(text("Submit Answers").font(k.ty.text_small_medium).color(
                        if can_submit {
                            m.on_accent
                        } else {
                            m.muted_foreground
                        },
                    )),
            );

    let card = apply_surface_chrome(
        el().key("ask-user-glass-card")
            .w_full()
            .max_w(860.0)
            .radius(16.0),
        "ask-user-glass-bg",
        LiquidGlassKind::Card,
        s.liquid_glass_enabled,
        16.0,
        Some(m.pulse.alpha(0.42)),
        m,
    );

    card.child(
        col()
            .w_full()
            .px(18.0)
            .py(15.0)
            .gap(12.0)
            .child(header)
            .child(el().w_full().h(1.0).fill(m.border))
            .child(
                col()
                    .key("ask-user-scroll")
                    .w_full()
                    .max_h(380.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .scroll_edge_fade(14.0)
                    .child(q_list),
            )
            .child(el().w_full().h(1.0).fill(m.border))
            .child(footer),
    )
}

fn build_plan_confirm_glass_card(
    title: &str,
    task_count: usize,
    tasks: &[PlanTaskPreviewUi],
    k: &Kit,
    m: MitsuroTokens,
    glass_enabled: bool,
) -> El {
    let card = apply_surface_chrome(
        el().key("plan-confirm-glass-card")
            .w_full()
            .max_w(860.0)
            .radius(16.0),
        "plan-confirm-glass-bg",
        LiquidGlassKind::Card,
        glass_enabled,
        16.0,
        Some(m.brass.alpha(0.48)),
        m,
    );

    let count_badge = if task_count == 1 {
        "1 task".to_string()
    } else {
        format!("{task_count} tasks")
    };

    let header = row()
        .w_full()
        .center_y()
        .gap(10.0)
        .child(icon(&ICON_PLAN, 18.0).color(m.brass))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(if title.trim().is_empty() {
                        "Plan ready for execution".to_string()
                    } else {
                        title.to_string()
                    })
                    .font(k.ty.body_medium)
                    .color(m.foreground)
                    .truncate(),
                )
                .child(
                    text("Review the plan and switch to Build mode to begin execution.")
                        .font(k.ty.small)
                        .color(m.muted_foreground),
                ),
        )
        .child(
            Badge::new(count_badge)
                .variant(BadgeVariant::Subtle)
                .build(k),
        );

    let mut inner = col().w_full().px(18.0).py(15.0).gap(12.0).child(header);

    if !tasks.is_empty() {
        let mut preview = col()
            .w_full()
            .px(12.0)
            .py(10.0)
            .radius(12.0)
            .fill(m.code_surface)
            .border(1.0, m.border)
            .gap(6.0);
        for (idx, task) in tasks.iter().take(6).enumerate() {
            let dot = if task.completed {
                icon(&ICON_CHECK, 12.0).color(m.success)
            } else {
                text(format!("{}.", idx + 1)).font(k.ty.mono).color(m.brass)
            };
            preview = preview.child(
                row().w_full().gap(8.0).center_y().child(dot).child(
                    text(task.description.clone())
                        .font(k.ty.text_small)
                        .color(if task.completed {
                            m.muted_foreground
                        } else {
                            m.foreground
                        })
                        .wrap()
                        .grow(1.0),
                ),
            );
        }
        if tasks.len() > 6 {
            preview = preview.child(
                text(format!(
                    "+{} more tasks in Inspector → Tasks",
                    tasks.len() - 6
                ))
                .font(k.ty.small)
                .color(m.muted_foreground),
            );
        }
        inner = inner.child(preview);
    }

    let footer = row()
        .w_full()
        .center_y()
        .gap(10.0)
        .child(spacer())
        .child(
            Button::new("Abandon")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.submit_plan_confirm(false);
                })
                .build(k)
                .key("plan-abandon-btn"),
        )
        .child(
            Button::new("Execute Plan")
                .icon(&ICON_PLAY)
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut MitsuroUiState| {
                    s.submit_plan_confirm(true);
                })
                .build(k)
                .key("plan-execute-btn"),
        );

    card.child(inner.child(footer))
}

fn build_liquid_glass_composer(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    metrics: LayoutMetrics,
) -> El {
    let compact = metrics.compact;
    let field = text_input(&s.composer, k.ty.body)
        .key("composer-input")
        .grow(1.0)
        .min_w(0.0)
        .min_h(34.0)
        .max_h(160.0)
        .color(m.foreground)
        .placeholder(
            if s.is_streaming {
                match s.follow_up_mode {
                    FollowUpMode::Queue => "Queue a follow-up message…",
                    FollowUpMode::Steer => "Steer the live turn…",
                }
            } else {
                "Ask Mitsuro anything…"
            },
            m.muted_foreground.alpha(0.75),
        )
        .caret(m.pulse, k.selection())
        .on_edit(|s: &mut MitsuroUiState| &mut s.composer)
        .on_input_change(|s: &mut MitsuroUiState, _: &mut Tx| {
            s.sync_local_composer_draft();
        })
        .on_input_key(|s: &mut MitsuroUiState, ev: &KeyEvent, _: &mut Tx| {
            if matches!(ev.key, Key::Enter) && !ev.mods.shift {
                s.submit_composer();
                return true;
            }
            if matches!(ev.key, Key::Escape) {
                if s.thinking_picker_open {
                    s.thinking_picker_open = false;
                    return true;
                }
                if s.model_picker_open {
                    s.model_picker_open = false;
                    return true;
                }
                if s.is_streaming {
                    s.cancel_active_stream();
                    return true;
                }
            }
            false
        });

    let action_btn = if s.is_streaming && s.composer.text.trim().is_empty() {
        row()
            .key("composer-stop-btn")
            .role("button")
            .label("Stop generation")
            .size(44.0, 44.0)
            .radius(16.0)
            .center()
            .fill(m.error)
            .hit()
            .on_press(|s: &mut MitsuroUiState| s.cancel_active_stream())
            .child(icon(&ICON_STOP, 18.0).color(m.on_accent))
    } else {
        let can_send = !s.composer.text.trim().is_empty();
        row()
            .key("composer-send-btn")
            .role("button")
            .label("Send message")
            .size(44.0, 44.0)
            .radius(16.0)
            .center()
            .fill(if can_send { m.accent } else { m.surface_strong })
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
            .child(icon(&ICON_SEND, 19.0).color(if can_send {
                m.on_accent
            } else {
                m.muted_foreground
            }))
    };

    // Lower control strip INSIDE the composer bar — disciplined single row
    let model_label = s.active_model_label();
    let active_model_glyph = s
        .selected_model_option()
        .and_then(|opt| provider_icon(&opt.provider_id).or_else(|| provider_icon(&opt.provider)))
        .unwrap_or(&ICON_MODEL);
    let model_pill = row()
        .key("composer-model-btn")
        .role("button")
        .label(format!("Model: {model_label}"))
        .h(30.0)
        .px(8.0)
        .radius(9.0)
        .gap(5.0)
        .center_y()
        .fill(if s.model_picker_open {
            m.accent_surface
        } else {
            m.surface_elevated.alpha(0.75)
        })
        .border(
            1.0,
            if s.model_picker_open {
                m.pulse.alpha(0.55)
            } else {
                m.glass_border
            },
        )
        .hover(k.c.hover)
        .hit()
        .on_press(|s: &mut MitsuroUiState| {
            s.thinking_picker_open = false;
            s.model_picker_open = !s.model_picker_open;
        })
        .child(icon(active_model_glyph, 14.0).color(m.pulse))
        .child(
            text(model_label)
                .font(k.ty.text_small_medium)
                .color(m.foreground)
                .max_w(140.0)
                .truncate(),
        )
        .child(icon(&ICON_CHEVRON_DOWN, 12.0).color(m.muted_foreground));

    let thinking_active = s.thinking_level != ThinkingLevelUi::Off;
    let thinking_pill = row()
        .key("composer-thinking-btn")
        .role("button")
        .label(format!("Thinking: {}", s.thinking_level.title()))
        .h(30.0)
        .px(7.0)
        .radius(9.0)
        .gap(4.0)
        .center_y()
        .fill(if s.thinking_picker_open || thinking_active {
            m.thinking_bg
        } else {
            rune::Color::TRANSPARENT
        })
        .border(
            1.0,
            if s.thinking_picker_open {
                m.thinking.alpha(0.65)
            } else if thinking_active {
                m.thinking.alpha(0.40)
            } else {
                m.border
            },
        )
        .hover(k.c.hover)
        .hit()
        .on_press(|s: &mut MitsuroUiState| {
            s.model_picker_open = false;
            s.thinking_picker_open = !s.thinking_picker_open;
        })
        .child(icon(&ICON_BRAIN, 14.0).color(if thinking_active {
            m.thinking
        } else {
            m.muted_foreground
        }))
        .child(
            text(s.thinking_level.label())
                .font(k.ty.text_small_medium)
                .color(if thinking_active {
                    m.foreground
                } else {
                    m.muted_foreground
                }),
        )
        .child(icon(&ICON_CHEVRON_DOWN, 12.0).color(m.muted_foreground));

    let work_is_plan = s.work_mode == WorkModeUi::Plan;
    let work_mode_pill = row()
        .key("composer-work-mode-btn")
        .role("button")
        .label(format!("Mode: {}", s.work_mode.label()))
        .h(30.0)
        .px(7.0)
        .radius(9.0)
        .gap(4.0)
        .center_y()
        .fill(if work_is_plan {
            m.accent_surface
        } else {
            rune::Color::TRANSPARENT
        })
        .border(1.0, m.border)
        .hover(k.c.hover)
        .hit()
        .on_press(|s: &mut MitsuroUiState| {
            let next = s.work_mode.toggled();
            s.work_mode = next;
            s.emit(UiCommand::SetWorkMode { mode: next });
        })
        .child(
            icon(if work_is_plan { &ICON_PLAN } else { &ICON_CODE }, 14.0).color(if work_is_plan {
                m.pulse
            } else {
                m.muted_foreground
            }),
        )
        .child(
            text(s.work_mode.label())
                .font(k.ty.text_small_medium)
                .color(m.foreground),
        );

    let is_yolo = s.permission_mode == PermissionModeUi::Autonomous;
    let perm_pill = row()
        .key("composer-permission-btn")
        .role("button")
        .label(format!("Permission: {}", s.permission_mode.label()))
        .h(30.0)
        .px(7.0)
        .radius(9.0)
        .gap(4.0)
        .center_y()
        .fill(if is_yolo {
            m.brass_bg
        } else {
            rune::Color::TRANSPARENT
        })
        .border(
            1.0,
            if is_yolo {
                m.brass.alpha(0.55)
            } else {
                m.border
            },
        )
        .hover(k.c.hover)
        .hit()
        .on_press(|s: &mut MitsuroUiState| {
            let next = s.permission_mode.toggled();
            s.permission_mode = next;
            s.emit(UiCommand::SetPermissionMode { mode: next });
        })
        .child(icon(&ICON_SHIELD, 14.0).color(if is_yolo { m.brass } else { m.muted_foreground }))
        .child(
            text(s.permission_mode.label())
                .font(k.ty.text_small_medium)
                .color(if is_yolo { m.brass } else { m.muted_foreground }),
        );

    let mut controls_bar = row()
        .key("composer-controls-bar")
        .w_full()
        .gap(5.0)
        .center_y()
        .flex_wrap()
        .child(model_pill)
        .child(thinking_pill);

    let supports_fast = s
        .selected_model_option()
        .is_some_and(|opt| opt.supports_fast_mode);
    if supports_fast {
        controls_bar = controls_bar.child(
            row()
                .key("composer-fast-btn")
                .role("button")
                .label("Toggle fast mode")
                .h(30.0)
                .px(7.0)
                .radius(9.0)
                .gap(4.0)
                .center_y()
                .fill(if s.fast_mode {
                    m.brass_bg
                } else {
                    rune::Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if s.fast_mode {
                        m.brass.alpha(0.55)
                    } else {
                        m.border
                    },
                )
                .hover(k.c.hover)
                .hit()
                .on_press(|s: &mut MitsuroUiState| {
                    s.fast_mode = !s.fast_mode;
                    s.emit(UiCommand::SetFastMode {
                        enabled: s.fast_mode,
                    });
                })
                .child(icon(&ICON_BOLT, 14.0).color(if s.fast_mode {
                    m.brass
                } else {
                    m.muted_foreground
                }))
                .child(
                    text("Fast")
                        .font(k.ty.text_small_medium)
                        .color(if s.fast_mode {
                            m.brass
                        } else {
                            m.muted_foreground
                        }),
                ),
        );
    }

    controls_bar = controls_bar.child(work_mode_pill).child(perm_pill);

    if s.is_streaming {
        let is_steer = s.follow_up_mode == FollowUpMode::Steer;
        controls_bar = controls_bar.child(
            row()
                .key("composer-followup-mode-btn")
                .role("button")
                .label(format!("Follow-up mode: {}", s.follow_up_mode.label()))
                .h(30.0)
                .px(7.0)
                .radius(9.0)
                .gap(4.0)
                .center_y()
                .fill(if is_steer {
                    m.accent_surface
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if is_steer {
                        m.pulse.alpha(0.55)
                    } else {
                        m.border
                    },
                )
                .hover(k.c.hover)
                .hit()
                .on_press(|s: &mut MitsuroUiState| {
                    s.follow_up_mode = match s.follow_up_mode {
                        FollowUpMode::Queue => FollowUpMode::Steer,
                        FollowUpMode::Steer => FollowUpMode::Queue,
                    };
                })
                .child(
                    text(if is_steer { "Steer" } else { "Queue" })
                        .font(k.ty.text_small_medium)
                        .color(if is_steer {
                            m.pulse
                        } else {
                            m.muted_foreground
                        }),
                ),
        );
    }

    if !compact {
        controls_bar = controls_bar.child(spacer());
        if let Some(ref typist) = s.remote_typist {
            controls_bar = controls_bar.child(
                row()
                    .key("composer-remote-typist-pill")
                    .h(24.0)
                    .px(8.0)
                    .radius(8.0)
                    .gap(5.0)
                    .center_y()
                    .fill(m.accent_surface)
                    .border(1.0, m.pulse.alpha(0.35))
                    .child(el().size(6.0, 6.0).radius(3.0).fill(m.pulse))
                    .child(
                        text(format!("Live from {typist}"))
                            .font(k.ty.small_medium)
                            .color(m.pulse),
                    ),
            );
        }
        if s.token_count > 0 {
            let ctx_window = s
                .selected_model_option()
                .map(|o| o.context_window)
                .unwrap_or(200_000);
            let ctx_str = if ctx_window >= 1_000_000 {
                format!("{}M", ctx_window / 1_000_000)
            } else {
                format!("{}k", ctx_window / 1_000)
            };
            let used_str = if s.token_count >= 1_000 {
                format!("{:.1}k", s.token_count as f32 / 1000.0)
            } else {
                format!("{}", s.token_count)
            };
            controls_bar = controls_bar.child(
                text(format!("{used_str} / {ctx_str}"))
                    .key("composer-token-meta")
                    .font(k.ty.small)
                    .color(m.muted_foreground),
            );
        }
    }

    let radius = if s.liquid_glass_enabled {
        COMPOSER_CORNER_RADIUS
    } else {
        16.0
    };
    let shell = apply_surface_chrome(
        el().key("composer-liquid-glass")
            .w_full()
            .max_w(metrics.composer_max_w)
            .radius(radius),
        "composer-glass-layer",
        LiquidGlassKind::Bar,
        s.liquid_glass_enabled,
        radius,
        None,
        m,
    );

    shell.child(
        col()
            .key("composer-inner")
            .w_full()
            .px(14.0)
            .pt(14.0)
            .pb(12.0)
            .gap(10.0)
            .child(
                row()
                    .key("composer-input-row")
                    .w_full()
                    .gap(12.0)
                    .items_end()
                    .child(field)
                    .child(action_btn),
            )
            .child(el().w_full().h(1.0).fill(m.glass_border))
            .child(controls_bar),
    )
}
