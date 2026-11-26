//! Floating WGSL Liquid Glass composer bar, Model/Provider Popover, and Approval card.
//!
//! All active turn controls live directly inside the floating message bar (matching
//! Mitsuro's iOS/Expo ChatBar): Model picker, Thinking effort cycle, Fast mode toggle,
//! Build/Plan work mode, Supervised/YOLO permission mode, and workspace/token status.

use rune::{El, Key, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, icon, row, spacer, text, text_input};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, TextInput};

use crate::brand::{
    ICON_BOLT, ICON_BRAIN, ICON_CHECK, ICON_CHEVRON_DOWN, ICON_CODE, ICON_GIT, ICON_MODEL,
    ICON_PLAN, ICON_REFRESH, ICON_SEND, ICON_SHIELD, ICON_STOP,
};
use crate::liquid_glass::{
    COMPOSER_CORNER_RADIUS, LiquidGlassKind, liquid_glass_backdrop, pulse_beam_ring,
};
use crate::state::{
    FollowUpMode, MitsuroUiState, ModelOption, PendingApprovalView, PermissionModeUi,
    ThinkingLevelUi, UiCommand, WorkModeUi,
};
use crate::tokens::MitsuroTokens;

/// Build the floating bottom dock (error banner, approval card, model popover, and
/// two-tier WGSL Liquid Glass composer bar).
pub(super) fn build_composer_dock(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    compact: bool,
    side_pad: f32,
) -> El {
    let mut dock = col()
        .key("floating-composer-dock")
        .pin(Some(side_pad), None, Some(side_pad), Some(24.0))
        .items_center()
        .gap(12.0);

    if let Some(ref banner) = s.status_banner {
        dock = dock.child(
            row()
                .key("status-banner")
                .w_full()
                .max_w(860.0)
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

    if let Some(ref approval) = s.pending_approval {
        dock = dock.child(build_approval_glass_card(approval, k, m, s.liquid_glass_enabled));
    }

    if s.model_picker_open {
        dock = dock.child(build_model_picker_popover(s, k, m));
    } else if s.thinking_picker_open {
        dock = dock.child(build_thinking_picker_popover(s, k, m));
    }

    dock.child(build_liquid_glass_composer(s, k, m, compact))
}

fn build_thinking_picker_popover(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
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
                                .font(if is_active {
                                    k.ty.ui_medium
                                } else {
                                    k.ty.ui
                                })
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

    let mut popover = el()
        .key("thinking-picker-popover")
        .w_full()
        .max_w(460.0)
        .radius(20.0);

    if s.liquid_glass_enabled {
        popover = popover.child(liquid_glass_backdrop(
            "thinking-picker-glass",
            LiquidGlassKind::Card,
            m.dark,
            20.0,
        ));
    } else {
        popover = popover
            .fill(m.surface_elevated)
            .border(1.0, m.glass_border_light);
    }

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

fn build_model_picker_popover(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let providers = s.model_providers();
    let total_configured = s.configured_models().len();
    let filtered = s.filtered_models();
    let active_id = s.active_model.as_deref();
    let active_key = s.active_model_key.as_ref();

    let mut provider_pills = row().key("model-provider-pills").w_full().gap(6.0).flex_wrap();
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
        provider_pills = provider_pills.child(
            Button::new(prov.clone())
                .variant(if selected {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::GhostMuted
                })
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.model_provider_filter = Some(p_clone.clone());
                })
                .build(k)
                .key(format!("provider-filter-{prov}")),
        );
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
            row()
                .w_full()
                .py(18.0)
                .center()
                .child(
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

    let mut card = el()
        .key("model-picker-popover")
        .w_full()
        .max_w(860.0)
        .radius(COMPOSER_CORNER_RADIUS);

    if s.liquid_glass_enabled {
        card = card.child(liquid_glass_backdrop(
            "model-popover-glass",
            LiquidGlassKind::Card,
            m.dark,
            COMPOSER_CORNER_RADIUS,
        ));
    } else {
        card = card
            .fill(m.surface_elevated)
            .border(1.0, m.glass_border_light);
    }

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
                    .scroll(ScrollSpec { stick_bottom: false })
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
    let supported_levels = model.supported_reasoning_levels.clone();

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
            if !supports_fast {
                s.fast_mode = false;
            }
            if !supported_levels.is_empty() && !supported_levels.contains(&s.thinking_level) {
                s.thinking_level = supported_levels[0];
            }
            s.model_picker_open = false;
            s.emit(UiCommand::SelectModel {
                model_id: model_id.clone(),
                model_key: model_key.clone(),
            });
        })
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
        row_el = row_el.child(
            Badge::new(ctx_label)
                .variant(BadgeVariant::Subtle)
                .build(k),
        );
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

    let mut card = el()
        .key("approval-glass-card")
        .w_full()
        .max_w(860.0)
        .radius(16.0);

    if glass_enabled {
        card = card.child(liquid_glass_backdrop(
            "approval-glass-bg",
            LiquidGlassKind::Card,
            m.dark,
            16.0,
        ));
    } else {
        card = card.fill(m.surface_elevated).border(1.0, m.brass);
    }

    card.child(
        row()
            .w_full()
            .px(18.0)
            .py(14.0)
            .gap(14.0)
            .center_y()
            .child(icon(&ICON_SHIELD, 20.0).color(m.brass))
            .child(
                col()
                    .grow(1.0)
                    .gap(3.0)
                    .child(
                        text(format!("Approval required: {}", approval.tool_name))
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
                    .control_size(ControlSize::Large)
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
                    .control_size(ControlSize::Large)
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

fn build_liquid_glass_composer(
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
    compact: bool,
) -> El {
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
                    if let Some(sid) = s.active_thread_id.clone() {
                        s.emit(UiCommand::CancelStream { session_id: sid });
                    }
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
            .on_press(|s: &mut MitsuroUiState| {
                if let Some(sid) = s.active_thread_id.clone() {
                    s.emit(UiCommand::CancelStream { session_id: sid });
                }
            })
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

    // Lower control strip INSIDE the Liquid Glass message bar
    let model_label = s.active_model_label();
    let model_pill = row()
        .key("composer-model-btn")
        .role("button")
        .label(format!("Model: {model_label}"))
        .h(32.0)
        .px(11.0)
        .radius(10.0)
        .gap(6.0)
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
        .child(icon(&ICON_MODEL, 15.0).color(m.pulse))
        .child(
            text(model_label)
                .font(k.ty.text_small_medium)
                .color(m.foreground)
                .truncate(),
        )
        .child(icon(&ICON_CHEVRON_DOWN, 13.0).color(m.muted_foreground));

    let thinking_active = s.thinking_level != ThinkingLevelUi::Off;
    let thinking_pill = row()
        .key("composer-thinking-btn")
        .role("button")
        .label(format!("Thinking: {}", s.thinking_level.title()))
        .h(32.0)
        .px(10.0)
        .radius(10.0)
        .gap(5.0)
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
        .child(icon(&ICON_BRAIN, 15.0).color(if thinking_active {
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
        .child(icon(&ICON_CHEVRON_DOWN, 13.0).color(m.muted_foreground));

    let work_is_plan = s.work_mode == WorkModeUi::Plan;
    let work_mode_pill = row()
        .key("composer-work-mode-btn")
        .role("button")
        .label(format!("Mode: {}", s.work_mode.label()))
        .h(32.0)
        .px(10.0)
        .radius(10.0)
        .gap(5.0)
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
        .child(icon(
            if work_is_plan { &ICON_PLAN } else { &ICON_CODE },
            15.0,
        )
        .color(if work_is_plan { m.pulse } else { m.muted_foreground }))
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
        .h(32.0)
        .px(10.0)
        .radius(10.0)
        .gap(5.0)
        .center_y()
        .fill(if is_yolo {
            m.brass_bg
        } else {
            rune::Color::TRANSPARENT
        })
        .border(1.0, if is_yolo { m.brass.alpha(0.55) } else { m.border })
        .hover(k.c.hover)
        .hit()
        .on_press(|s: &mut MitsuroUiState| {
            let next = s.permission_mode.toggled();
            s.permission_mode = next;
            s.emit(UiCommand::SetPermissionMode { mode: next });
        })
        .child(icon(&ICON_SHIELD, 15.0).color(if is_yolo {
            m.brass
        } else {
            m.muted_foreground
        }))
        .child(
            text(s.permission_mode.label())
                .font(k.ty.text_small_medium)
                .color(if is_yolo { m.brass } else { m.muted_foreground }),
        );

    let mut controls_bar = row()
        .key("composer-controls-bar")
        .w_full()
        .gap(8.0)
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
                .h(32.0)
                .px(10.0)
                .radius(10.0)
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

    if !compact {
        controls_bar = controls_bar.child(spacer());
        if let Some(ref branch) = s.git.branch {
            controls_bar = controls_bar.child(
                row()
                    .key("composer-branch-meta")
                    .gap(5.0)
                    .center_y()
                    .child(icon(&ICON_GIT, 14.0).color(m.muted_foreground))
                    .child(
                        text(branch.clone())
                            .font(TextStyle::new(k.ty.small.size, 560.0))
                            .color(m.muted_foreground)
                            .truncate(),
                    ),
            );
        }
        if s.token_count > 0 {
            let ctx_k = s
                .selected_model_option()
                .map(|o| o.context_window / 1_000)
                .unwrap_or(200);
            let tok_str = if s.token_count >= 1_000 {
                format!("{:.1}k / {ctx_k}k", s.token_count as f32 / 1000.0)
            } else {
                format!("{} / {ctx_k}k", s.token_count)
            };
            controls_bar = controls_bar.child(
                text(tok_str)
                    .key("composer-token-meta")
                    .font(k.ty.small)
                    .color(m.muted_foreground),
            );
        }
    }

    let mut shell = el()
        .key("composer-liquid-glass")
        .w_full()
        .max_w(860.0)
        .radius(COMPOSER_CORNER_RADIUS);

    if s.liquid_glass_enabled {
        shell = shell.child(liquid_glass_backdrop(
            "composer-glass-layer",
            LiquidGlassKind::Bar,
            m.dark,
            COMPOSER_CORNER_RADIUS,
        ));
    } else {
        shell = shell
            .fill(m.surface_elevated)
            .border(1.0, m.glass_border_light);
    }

    if s.is_streaming {
        shell = shell.child(pulse_beam_ring(
            "composer-pulse-beam",
            COMPOSER_CORNER_RADIUS,
            1.15,
        ));
    }

    shell.child(
        col()
            .key("composer-inner")
            .w_full()
            .px(16.0)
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
