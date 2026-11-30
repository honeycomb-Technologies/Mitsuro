//! Quiet service-backed inspectors and the wide workspace dock.

use std::time::{SystemTime, UNIX_EPOCH};

use mitsuro_core::{
    agent::{ChildAgentSnapshot, ChildAgentStatus},
    ai::types::{Content, ModelMessage, Role},
};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::tui_v2::{
    app::state::{PickerUiState, UiState},
    components::{
        primitive::{dock_chrome::paint_dock_panel, text_style::truncate_to_width},
        scrollbars::render_scrollbar_glyphs,
    },
    layout::snapshot::{LayoutRegionId, LayoutSnapshot},
    model::{
        capability::{CapabilityProfile, GlyphMode},
        conversation::ConversationMetadata,
        focus::FocusTarget,
    },
    motion::preference::MotionPreference,
    presentation::{
        symbols::{Symbols, RUNNING_FRAME_INTERVAL_MS},
        theme::{SemanticTheme, ThemeKind},
    },
    services::{ControlSnapshot, ExtensionRow, HomeSnapshot, PlanSnapshot, ProcessRow},
};

fn row<'a>(
    active: bool,
    label: impl Into<Span<'a>>,
    meta: impl Into<Span<'a>>,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            if active {
                if glyph_mode == GlyphMode::Ascii {
                    "> "
                } else {
                    "› "
                }
            } else {
                "  "
            },
            Style::default().fg(theme.identity),
        ),
        label.into().style(
            Style::default()
                .fg(theme.foreground)
                .add_modifier(if active {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
        Span::raw("  "),
        meta.into()
            .style(Style::default().fg(theme.foreground_muted)),
    ])
}

pub fn render_processes(
    frame: &mut Frame,
    area: Rect,
    processes: &[ProcessRow],
    picker: &PickerUiState,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
) {
    let separator = if glyph_mode == GlyphMode::Ascii {
        " | "
    } else {
        " · "
    };
    let mut lines = Vec::new();
    if processes.is_empty() {
        lines.push(Line::styled(
            "No running or recent background processes.",
            Style::default().fg(theme.foreground_muted),
        ));
    } else {
        let available = usize::from(area.height)
            .saturating_sub(usize::from(picker.error.is_some()))
            .max(1);
        let selected = picker.selected.min(processes.len().saturating_sub(1));
        for (index, process) in processes.iter().enumerate().take(available) {
            lines.push(row(
                index == selected,
                process.command.clone(),
                format!("{}{separator}{}s", process.status, process.elapsed_seconds),
                glyph_mode,
                theme,
            ));
        }
    }
    if let Some(error) = picker.error.as_deref() {
        lines.push(Line::styled(error, Style::default().fg(theme.error)));
    }
    paint(frame, area, lines, theme);
}

/// Sectioned Goal / Plan dock using product section lines (`─` / `-`).
///
/// ```text
/// GOAL
/// ────
/// Ship a disposable classic Tetris…
/// ────
/// PLAN  0/5
/// ────
///   ○  Board + piece spawn
///   ○  Controls + gravity
/// ```
///
/// Long body text is width-wrapped. Callers page with `scroll` + viewport height.
fn plan_lines(
    plan: Option<&PlanSnapshot>,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
    width: u16,
) -> Vec<Line<'static>> {
    let symbols = Symbols::for_mode(glyph_mode);
    let content_width = usize::from(width.max(1));
    let rule = section_rule(symbols.divider, width);
    let rule_style = Style::default().fg(theme.border);
    let label_style = Style::default()
        .fg(theme.foreground_muted)
        .add_modifier(Modifier::BOLD);

    let Some(plan) = plan else {
        return vec![
            Line::styled("PLAN", label_style),
            Line::styled(rule, rule_style),
            Line::styled(
                "No active plan",
                Style::default().fg(theme.foreground_muted),
            ),
        ];
    };

    let mut lines = Vec::new();

    // ── GOAL ──────────────────────────────────────────────
    lines.push(Line::styled("GOAL", label_style));
    lines.push(Line::styled(rule.clone(), rule_style));

    let goal_body = {
        let objective = plan.objective.trim();
        if !objective.is_empty() && objective != plan.title.as_str() {
            objective.to_owned()
        } else {
            plan.title.clone()
        }
    };
    let body_style = Style::default().fg(theme.foreground);
    for chunk in wrap_text(&goal_body, content_width) {
        lines.push(Line::styled(chunk, body_style));
    }

    // ── PLAN ──────────────────────────────────────────────
    lines.push(Line::styled(rule.clone(), rule_style));
    lines.push(Line::styled(
        format!("PLAN  {}/{}", plan.completed_steps, plan.total_steps),
        label_style,
    ));
    lines.push(Line::styled(rule, rule_style));

    if plan.steps.is_empty() {
        lines.push(Line::styled(
            "  No steps yet",
            Style::default().fg(theme.foreground_muted),
        ));
    } else {
        for step in &plan.steps {
            let marker = if step.done {
                symbols.success
            } else if step.active {
                if glyph_mode == GlyphMode::Ascii {
                    "*"
                } else {
                    "●"
                }
            } else if glyph_mode == GlyphMode::Ascii {
                "o"
            } else {
                "○"
            };
            let style = if step.active {
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD)
            } else if step.done {
                Style::default().fg(theme.foreground_muted)
            } else {
                Style::default().fg(theme.foreground)
            };
            let prefix = format!("  {marker}  ");
            let prefix_w = UnicodeWidthStr::width(prefix.as_str());
            let hang = " ".repeat(prefix_w);
            let desc_width = content_width.saturating_sub(prefix_w).max(1);
            let wrapped = wrap_text(&step.description, desc_width);
            if wrapped.is_empty() {
                lines.push(Line::styled(prefix, style));
            } else {
                for (index, chunk) in wrapped.into_iter().enumerate() {
                    let text = if index == 0 {
                        format!("{prefix}{chunk}")
                    } else {
                        format!("{hang}{chunk}")
                    };
                    lines.push(Line::styled(text, style));
                }
            }
        }
    }

    lines
}

fn section_rule(divider: &str, width: u16) -> String {
    let cell = if divider.is_empty() { "─" } else { divider };
    cell.repeat(usize::from(width.max(1)))
}

/// Width-aware wrap that breaks on spaces when possible.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_w = 0usize;
        for word in raw.split_whitespace() {
            let word_w = UnicodeWidthStr::width(word);
            if current.is_empty() {
                if word_w <= width {
                    current.push_str(word);
                    current_w = word_w;
                } else {
                    // Hard-break overlong tokens.
                    for ch in word.chars() {
                        let ch_w = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if current_w + ch_w > width && !current.is_empty() {
                            lines.push(std::mem::take(&mut current));
                            current_w = 0;
                        }
                        current.push(ch);
                        current_w = current_w.saturating_add(ch_w);
                    }
                }
                continue;
            }
            if current_w + 1 + word_w <= width {
                current.push(' ');
                current.push_str(word);
                current_w = current_w.saturating_add(1 + word_w);
            } else {
                lines.push(std::mem::take(&mut current));
                if word_w <= width {
                    current.push_str(word);
                    current_w = word_w;
                } else {
                    current_w = 0;
                    for ch in word.chars() {
                        let ch_w = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if current_w + ch_w > width && !current.is_empty() {
                            lines.push(std::mem::take(&mut current));
                            current_w = 0;
                        }
                        current.push(ch);
                        current_w = current_w.saturating_add(ch_w);
                    }
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn render_plan(
    frame: &mut Frame,
    area: Rect,
    plan: Option<&PlanSnapshot>,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
) {
    let lines = plan_lines(plan, glyph_mode, theme, area.width);
    paint(frame, area, lines, theme);
}

/// Inputs for the OpenCode/Codex-style general-purpose Session dock (top sidebar).
pub struct SessionDockData<'a> {
    pub home: Option<&'a HomeSnapshot>,
    pub controls: &'a ControlSnapshot,
    pub metadata: Option<&'a ConversationMetadata>,
    pub plan: Option<&'a PlanSnapshot>,
    pub subagents: &'a [ChildAgentSnapshot],
}

struct SessionDockRow {
    line: Line<'static>,
    subagent_id: Option<String>,
}

fn compact_tokens(tokens: usize) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.0}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn format_elapsed_ms(started_at_ms: u64, finished_at_ms: Option<u64>) -> String {
    let end = finished_at_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(started_at_ms)
    });
    let secs = end.saturating_sub(started_at_ms) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

fn spinner_glyph(state: &UiState, glyph_mode: GlyphMode, salt_key: &str) -> &'static str {
    let symbols = Symbols::for_mode(glyph_mode);
    if !matches!(state.appearance.motion.preference, MotionPreference::Full) {
        return symbols.pulse_frames[0];
    }
    let frames = symbols.pulse_frames.len().max(1);
    let base = state
        .appearance
        .motion
        .clock
        .frame(frames, RUNNING_FRAME_INTERVAL_MS);
    let salt = salt_key.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    symbols.pulse_frames[base.wrapping_add(salt) % frames]
}

fn session_dock_rows(
    data: &SessionDockData<'_>,
    state: &UiState,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
    width: u16,
) -> Vec<SessionDockRow> {
    let symbols = Symbols::for_mode(glyph_mode);
    let content_width = usize::from(width.max(1));
    let rule = section_rule(symbols.divider, width);
    let rule_style = Style::default().fg(theme.border);
    let label_style = Style::default()
        .fg(theme.foreground_muted)
        .add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(theme.foreground_muted);
    let body_style = Style::default().fg(theme.foreground);
    let sep = if glyph_mode == GlyphMode::Ascii {
        " | "
    } else {
        " · "
    };

    let mut rows: Vec<SessionDockRow> = Vec::new();
    let push_plain = |rows: &mut Vec<SessionDockRow>, line: Line<'static>| {
        rows.push(SessionDockRow {
            line,
            subagent_id: None,
        });
    };

    // ── SESSION ────────────────────────────────────────────────
    let mut session_meta_rows: Vec<Line<'static>> = Vec::new();
    if let Some(model) = data.home.and_then(|home| home.model.as_deref()) {
        let mut model_line = model.to_owned();
        if let Some(reasoning) = data
            .controls
            .reasoning
            .as_deref()
            .map(str::trim)
            .filter(|r| {
                !r.is_empty() && !r.eq_ignore_ascii_case("off") && !r.eq_ignore_ascii_case("none")
            })
        {
            let short = reasoning.strip_prefix("reasoning ").unwrap_or(reasoning);
            model_line.push_str(sep);
            model_line.push_str(&short.to_ascii_lowercase());
        }
        session_meta_rows.push(Line::from(vec![
            Span::styled("Model   ", muted),
            Span::styled(
                truncate_to_width(&model_line, content_width.saturating_sub(8), "…"),
                body_style,
            ),
        ]));
    }

    let used = state.workspace.context_used;
    let max = state.workspace.context_max;
    if max > 0 || used > 0 {
        let mut ctx_str = if max > 0 {
            let pct = ((used as f64 / max as f64) * 100.0).round() as u32;
            format!(
                "{} / {} ({pct}%)",
                compact_tokens(used),
                compact_tokens(max)
            )
        } else {
            format!("{} tok", compact_tokens(used))
        };
        if let Some(usage) = data.metadata.and_then(|m| m.usage.as_ref()) {
            let denom = usage.input_tokens.max(usage.prompt_tokens);
            if denom > 0 && usage.cache_read_input_tokens > 0 {
                let cache_pct = ((usage.cache_read_input_tokens as f64 / denom as f64) * 100.0)
                    .min(100.0)
                    .round() as u32;
                ctx_str.push_str(sep);
                ctx_str.push_str(&format!("{cache_pct}% cache"));
            }
        }
        let ctx_color = if max > 0 && used * 100 / max > 80 {
            theme.error
        } else if max > 0 && used * 100 / max > 60 {
            theme.warning
        } else {
            theme.foreground
        };
        session_meta_rows.push(Line::from(vec![
            Span::styled("Context ", muted),
            Span::styled(
                truncate_to_width(&ctx_str, content_width.saturating_sub(8), "…"),
                Style::default().fg(ctx_color),
            ),
        ]));
    }

    let branch = data.home.and_then(|home| home.branch.as_deref());
    let has_diff = state.workspace.has_git_diff();
    if branch.is_some() || has_diff {
        let mut spans = vec![Span::styled("Branch  ", muted)];
        let mut avail = content_width.saturating_sub(8);
        if let Some(branch) = branch {
            let shown = truncate_to_width(branch, avail.min(20), "…");
            avail = avail.saturating_sub(UnicodeWidthStr::width(shown.as_str()));
            spans.push(Span::styled(shown, body_style));
            if has_diff && avail > 4 {
                spans.push(Span::raw(" "));
                avail = avail.saturating_sub(1);
            }
        }
        if has_diff && avail > 2 {
            spans.push(Span::styled(
                format!("+{}", state.workspace.git_additions),
                Style::default().fg(theme.diff_add),
            ));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                format!("−{}", state.workspace.git_deletions),
                Style::default().fg(theme.diff_remove),
            ));
        }
        session_meta_rows.push(Line::from(spans));
    }

    if !session_meta_rows.is_empty() || data.plan.is_none() {
        let perm = data.controls.permission.trim().to_ascii_lowercase();
        let header = if !perm.is_empty() {
            format!("SESSION{sep}{perm}")
        } else {
            "SESSION".to_owned()
        };
        push_plain(&mut rows, Line::styled(header, label_style));
        if !session_meta_rows.is_empty() {
            push_plain(&mut rows, Line::styled(rule.clone(), rule_style));
            for line in session_meta_rows {
                push_plain(&mut rows, line);
            }
        }
    }

    // ── SUBAGENTS ──────────────────────────────────────────────
    if !data.subagents.is_empty() {
        let running = data
            .subagents
            .iter()
            .filter(|s| s.status.is_active())
            .count();
        let header = if running > 0 {
            format!("SUBAGENTS  {running} running")
        } else {
            format!("SUBAGENTS  {}", data.subagents.len())
        };
        push_plain(&mut rows, Line::styled(rule.clone(), rule_style));
        push_plain(&mut rows, Line::styled(header, label_style));
        push_plain(&mut rows, Line::styled(rule.clone(), rule_style));

        for snap in data.subagents {
            let (glyph, glyph_color) = match snap.status {
                ChildAgentStatus::Running => (
                    spinner_glyph(state, glyph_mode, &snap.child_session_id),
                    theme.thinking,
                ),
                ChildAgentStatus::Completed => (symbols.success, theme.success),
                ChildAgentStatus::Failed => (symbols.failure, theme.error),
                ChildAgentStatus::Cancelled => (symbols.failure, theme.foreground_muted),
            };
            let tag = if snap.model == mitsuro_core::agent::SpawnAgentModel::Inherit {
                snap.mode.as_str().to_owned()
            } else {
                format!("{}/{}", snap.mode.as_str(), snap.model.as_str())
            };
            let display_title = if !snap.title.trim().is_empty() {
                snap.title.trim()
            } else {
                snap.task.lines().next().unwrap_or(&snap.task).trim()
            };
            let prefix_len =
                2 + UnicodeWidthStr::width(glyph) + 1 + UnicodeWidthStr::width(tag.as_str()) + 2;
            let task_room = content_width.saturating_sub(prefix_len).max(4);
            let title = truncate_to_width(display_title, task_room, "…");
            rows.push(SessionDockRow {
                line: Line::from(vec![
                    Span::raw("  "),
                    Span::styled(glyph, Style::default().fg(glyph_color)),
                    Span::raw(" "),
                    Span::styled(
                        tag,
                        Style::default()
                            .fg(theme.identity)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  "),
                    Span::styled(
                        title,
                        if snap.status.is_active() {
                            body_style.add_modifier(Modifier::BOLD)
                        } else {
                            body_style
                        },
                    ),
                ]),
                subagent_id: Some(snap.child_session_id.clone()),
            });

            let elapsed = format_elapsed_ms(snap.started_at_ms, snap.finished_at_ms);
            let detail = match snap.status {
                ChildAgentStatus::Running => {
                    if let Some(ref tool) = snap.current_tool {
                        let arrow = if glyph_mode == GlyphMode::Ascii {
                            "> "
                        } else {
                            "▸ "
                        };
                        format!("{arrow}{tool}{sep}{}t{sep}{elapsed}", snap.tool_calls)
                    } else {
                        format!("starting{sep}{elapsed}")
                    }
                }
                _ => format!("{}t{sep}{elapsed}{sep}click", snap.tool_calls),
            };
            let detail_text =
                truncate_to_width(&detail, content_width.saturating_sub(4).max(4), "…");
            rows.push(SessionDockRow {
                line: Line::styled(format!("    {detail_text}"), muted),
                subagent_id: Some(snap.child_session_id.clone()),
            });
        }
    }

    // ── GOAL / PLAN (only when an active plan exists) ──────────
    if let Some(plan) = data.plan {
        if !rows.is_empty() {
            push_plain(&mut rows, Line::styled(rule, rule_style));
        }
        for line in plan_lines(Some(plan), glyph_mode, theme, width) {
            push_plain(&mut rows, line);
        }
    }

    rows
}

/// Total session-dock content rows for a given width (for scroll clamping).
pub fn session_dock_content_rows(
    data: &SessionDockData<'_>,
    state: &UiState,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
    width: u16,
) -> u16 {
    let rows = session_dock_rows(data, state, glyph_mode, theme, width);
    u16::try_from(rows.len()).unwrap_or(u16::MAX)
}

/// Hit-test a screen Y coordinate inside the top session dock for a clickable subagent row.
pub fn session_dock_hit_subagent(
    area: Rect,
    screen_y: u16,
    scroll: u16,
    data: &SessionDockData<'_>,
    state: &UiState,
    capability: CapabilityProfile,
    theme: SemanticTheme,
) -> Option<String> {
    if area.width < 3 || area.height < 3 {
        return None;
    }
    let inner_y = area.y.saturating_add(1);
    let inner_h = area.height.saturating_sub(2);
    let inner_w = area.width.saturating_sub(2);
    if screen_y < inner_y || screen_y >= inner_y.saturating_add(inner_h) {
        return None;
    }
    let provisional = session_dock_rows(data, state, capability.glyph_mode, theme, inner_w);
    let visible = usize::from(inner_h).max(1);
    let needs_scroll = provisional.len() > visible;
    let content_width = if needs_scroll {
        inner_w.saturating_sub(1).max(1)
    } else {
        inner_w
    };
    let rows = if content_width == inner_w {
        provisional
    } else {
        session_dock_rows(data, state, capability.glyph_mode, theme, content_width)
    };
    let max_scroll = rows.len().saturating_sub(visible);
    let offset = usize::from(scroll).min(max_scroll);
    let idx = offset.saturating_add(usize::from(screen_y.saturating_sub(inner_y)));
    rows.get(idx).and_then(|row| row.subagent_id.clone())
}

/// Wide workspace dock: general-purpose Session / Subagents / Plan box over plugin well.
pub fn render_workspace_sidebar(
    frame: &mut Frame,
    layout: &LayoutSnapshot,
    state: &UiState,
    session_dock: &SessionDockData<'_>,
    plugin_dock: Option<&mut crate::tui_v2::plugin_dock::PluginDockManager>,
    capability: CapabilityProfile,
    theme: SemanticTheme,
) {
    let Some(inspector) = layout.region(LayoutRegionId::Inspector) else {
        if let Some(dock) = plugin_dock {
            dock.suppress_kitty_overlay();
        }
        return;
    };
    if inspector.is_empty() {
        if let Some(dock) = plugin_dock {
            dock.suppress_kitty_overlay();
        }
        return;
    }

    let plan_area = layout.region(LayoutRegionId::PlanDock).unwrap_or(inspector);
    let plugin_area = layout.region(LayoutRegionId::PluginDock);
    let plugin_focused =
        state.dock.plugin_focused || matches!(state.focus, FocusTarget::PluginDock);

    render_session_dock(
        frame,
        plan_area,
        session_dock,
        state,
        capability,
        theme,
        matches!(state.focus, FocusTarget::PlanDock) || !plugin_focused,
    );

    if let Some(plugin) = plugin_area.filter(|area| area.height > 0) {
        render_plugin_dock(
            frame,
            plugin,
            plugin_focused,
            state.overlay.is_some(),
            plugin_dock,
            capability,
            theme,
        );
    } else if let Some(dock) = plugin_dock {
        dock.suppress_kitty_overlay();
    }
}

fn render_session_dock(
    frame: &mut Frame,
    area: Rect,
    data: &SessionDockData<'_>,
    state: &UiState,
    capability: CapabilityProfile,
    theme: SemanticTheme,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let inner = paint_dock_panel(frame, area, focused, theme, capability);
    if inner.is_empty() {
        return;
    }

    // Measure with full width first; reserve a scrollbar column when overflowing.
    let full_rows = session_dock_rows(data, state, capability.glyph_mode, theme, inner.width);
    let visible = usize::from(inner.height).max(1);
    let needs_scroll = full_rows.len() > visible;
    let content_width = if needs_scroll {
        inner.width.saturating_sub(1).max(1)
    } else {
        inner.width
    };
    let rows = if content_width == inner.width {
        full_rows
    } else {
        session_dock_rows(data, state, capability.glyph_mode, theme, content_width)
    };
    let total = rows.len();
    let max_scroll = total.saturating_sub(visible);
    let offset = usize::from(state.dock.plan_scroll).min(max_scroll);
    let window: Vec<Line<'static>> = rows
        .into_iter()
        .skip(offset)
        .take(visible)
        .map(|row| row.line)
        .collect();

    let text_area = if needs_scroll {
        Rect::new(inner.x, inner.y, content_width, inner.height)
    } else {
        inner
    };
    frame.render_widget(
        Paragraph::new(window).style(Style::default().fg(theme.foreground).bg(theme.surface)),
        text_area,
    );

    if needs_scroll {
        let sb = Rect::new(inner.right().saturating_sub(1), inner.y, 1, inner.height);
        render_scrollbar_glyphs(
            frame,
            sb,
            offset as u32,
            total as u32,
            visible as u32,
            theme,
            focused,
            capability.glyph_mode == GlyphMode::Ascii,
        );
    }
}

/// Live & persisted conversation viewer for a clicked subagent.
pub fn render_subagent_inspector(
    frame: &mut Frame,
    area: Rect,
    snapshot: Option<&ChildAgentSnapshot>,
    messages: &[ModelMessage],
    state: &UiState,
    capability: CapabilityProfile,
    theme: SemanticTheme,
) {
    if area.is_empty() {
        return;
    }
    let glyph_mode = capability.glyph_mode;
    let symbols = Symbols::for_mode(glyph_mode);
    let sep = if glyph_mode == GlyphMode::Ascii {
        " | "
    } else {
        " · "
    };
    let muted = Style::default().fg(theme.foreground_muted);
    let body_style = Style::default().fg(theme.foreground);
    let width = usize::from(area.width.saturating_sub(2).max(1));
    let mut lines: Vec<Line<'static>> = Vec::new();

    if let Some(snap) = snapshot {
        let (glyph, color) = match snap.status {
            ChildAgentStatus::Running => (
                spinner_glyph(state, glyph_mode, &snap.child_session_id),
                theme.thinking,
            ),
            ChildAgentStatus::Completed => (symbols.success, theme.success),
            ChildAgentStatus::Failed => (symbols.failure, theme.error),
            ChildAgentStatus::Cancelled => (symbols.failure, theme.foreground_muted),
        };
        let elapsed = format_elapsed_ms(snap.started_at_ms, snap.finished_at_ms);
        lines.push(Line::from(vec![
            Span::styled(glyph, Style::default().fg(color)),
            Span::raw(" "),
            Span::styled(
                format!("{}/{}", snap.mode.as_str(), snap.model.as_str()),
                Style::default()
                    .fg(theme.identity)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "{sep}{}{sep}{} tools{sep}{} tok{sep}{elapsed}",
                    snap.status.as_str(),
                    snap.tool_calls,
                    compact_tokens(snap.tokens_used),
                ),
                muted,
            ),
        ]));
        if let Some(ref current_tool) = snap.current_tool {
            lines.push(Line::styled(
                format!("▸ {current_tool}"),
                Style::default().fg(theme.thinking),
            ));
        }
        lines.push(Line::default());
        if !snap.title.trim().is_empty() && snap.title.trim() != snap.task.trim() {
            for chunk in wrap_text(snap.title.trim(), width) {
                lines.push(Line::styled(chunk, body_style.add_modifier(Modifier::BOLD)));
            }
            for chunk in wrap_text(&snap.task, width) {
                lines.push(Line::styled(chunk, muted));
            }
        } else {
            for chunk in wrap_text(&snap.task, width) {
                lines.push(Line::styled(chunk, body_style.add_modifier(Modifier::BOLD)));
            }
        }
        lines.push(Line::styled(
            section_rule(symbols.divider, area.width.saturating_sub(1).max(1)),
            Style::default().fg(theme.border),
        ));
    }

    if !messages.is_empty() {
        for message in messages {
            match message.role {
                Role::System => {}
                Role::User => {
                    for content in &message.content {
                        if let Content::Text { text, .. } = content {
                            if !text.trim().is_empty() {
                                lines
                                    .push(Line::styled("Task", muted.add_modifier(Modifier::BOLD)));
                                for chunk in wrap_text(text.trim(), width) {
                                    lines.push(Line::styled(chunk, muted));
                                }
                                lines.push(Line::default());
                            }
                        }
                    }
                }
                Role::Assistant => {
                    for content in &message.content {
                        match content {
                            Content::Text { text, .. } if !text.trim().is_empty() => {
                                for chunk in wrap_text(text.trim(), width) {
                                    lines.push(Line::styled(chunk, body_style));
                                }
                                lines.push(Line::default());
                            }
                            Content::ToolUse { name, input, .. } => {
                                let preview = input
                                    .get("command")
                                    .or_else(|| input.get("file_path"))
                                    .or_else(|| input.get("path"))
                                    .or_else(|| input.get("pattern"))
                                    .and_then(|v| v.as_str())
                                    .map(|s| format!(" {s}"))
                                    .unwrap_or_default();
                                let line =
                                    truncate_to_width(&format!("▸ {name}{preview}"), width, "…");
                                lines.push(Line::styled(line, Style::default().fg(theme.thinking)));
                            }
                            _ => {}
                        }
                    }
                }
                Role::Tool => {}
            }
        }
    }

    if let Some(snap) = snapshot {
        if messages.is_empty() || snap.status.is_active() {
            if !snap.recent_activity.is_empty() {
                if !messages.is_empty() {
                    lines.push(Line::styled(
                        "Live activity",
                        muted.add_modifier(Modifier::BOLD),
                    ));
                }
                for entry in &snap.recent_activity {
                    let style = if entry.starts_with('✓') {
                        Style::default().fg(theme.success)
                    } else if entry.starts_with('×') {
                        Style::default().fg(theme.error)
                    } else if entry.starts_with('▸') {
                        Style::default().fg(theme.thinking)
                    } else {
                        body_style
                    };
                    for chunk in wrap_text(entry, width) {
                        lines.push(Line::styled(chunk, style));
                    }
                }
            } else if snap.status.is_active() {
                lines.push(Line::styled("Waiting for subagent activity…", muted));
            }
        }
        if let Some(ref summary) = snap.summary {
            if messages.is_empty() {
                lines.push(Line::default());
                lines.push(Line::styled("Result", muted.add_modifier(Modifier::BOLD)));
                for chunk in wrap_text(summary, width) {
                    lines.push(Line::styled(chunk, body_style));
                }
            }
        }
    } else if messages.is_empty() {
        lines.push(Line::styled("Subagent transcript unavailable.", muted));
    }

    let visible = usize::from(area.height).max(1);
    let total = lines.len();
    let needs_scroll = total > visible;
    let max_scroll = total.saturating_sub(visible);
    let offset = usize::from(state.dock.subagent_scroll).min(max_scroll);
    let window: Vec<Line<'static>> = lines.into_iter().skip(offset).take(visible).collect();
    let text_area = if needs_scroll && area.width > 2 {
        Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height)
    } else {
        area
    };
    frame.render_widget(
        Paragraph::new(window).style(Style::default().fg(theme.foreground).bg(theme.surface)),
        text_area,
    );
    if needs_scroll && area.width > 2 {
        let sb = Rect::new(area.right().saturating_sub(1), area.y, 1, area.height);
        render_scrollbar_glyphs(
            frame,
            sb,
            offset as u32,
            total as u32,
            visible as u32,
            theme,
            true,
            glyph_mode == GlyphMode::Ascii,
        );
    }
}

fn render_plugin_dock(
    frame: &mut Frame,
    area: Rect,
    focused: bool,
    overlay_open: bool,
    plugin_dock: Option<&mut crate::tui_v2::plugin_dock::PluginDockManager>,
    capability: CapabilityProfile,
    theme: SemanticTheme,
) {
    if area.is_empty() {
        if let Some(dock) = plugin_dock {
            dock.suppress_kitty_overlay();
        }
        return;
    }
    let inner = paint_dock_panel(frame, area, focused, theme, capability);
    if inner.is_empty() {
        if let Some(dock) = plugin_dock {
            dock.suppress_kitty_overlay();
        }
        return;
    }

    if let Some(dock) = plugin_dock {
        dock.render_inner(frame, inner, focused, overlay_open, capability, theme);
        return;
    }

    let lines = vec![
        Line::styled(
            "No plugin loaded",
            Style::default().fg(theme.foreground_muted),
        ),
        Line::default(),
        Line::styled(
            "/dock  ·  /extensions",
            Style::default().fg(theme.foreground_muted),
        ),
    ];

    let content_height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .min(inner.height);
    let content = Rect::new(
        inner.x,
        inner
            .y
            .saturating_add(inner.height.saturating_sub(content_height) / 2),
        inner.width,
        content_height,
    );
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme.foreground).bg(theme.surface)),
        content,
    );
}

pub fn filtered_extensions<'a>(
    extensions: &'a [ExtensionRow],
    query: &str,
) -> Vec<&'a ExtensionRow> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return extensions.iter().collect();
    }
    extensions
        .iter()
        .filter(|ext| {
            ext.name.to_ascii_lowercase().contains(&q)
                || ext.origin.to_ascii_lowercase().contains(&q)
                || ext.category.to_ascii_lowercase().contains(&q)
                || ext.description.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

pub fn filtered_registry<'a>(
    entries: &'a [mitsuro_core::skills::RemoteSkillEntry],
    query: &str,
) -> Vec<&'a mitsuro_core::skills::RemoteSkillEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|entry| {
            entry.name.to_ascii_lowercase().contains(&q)
                || entry.description.to_ascii_lowercase().contains(&q)
                || entry.repo.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn render_extensions(
    frame: &mut Frame,
    area: Rect,
    extensions: &[ExtensionRow],
    origins: &[mitsuro_core::skills::SkillOriginSummary],
    registry: &[mitsuro_core::skills::RemoteSkillEntry],
    picker: &PickerUiState,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
) {
    use crate::tui_v2::app::state::ExtensionsTab;
    use crate::tui_v2::components::primitive::list_window::visible_range;

    if area.is_empty() {
        return;
    }
    let separator = if glyph_mode == GlyphMode::Ascii {
        " | "
    } else {
        " · "
    };
    let muted = Style::default().fg(theme.foreground_muted);
    let active_tab_style = Style::default()
        .fg(theme.identity)
        .add_modifier(Modifier::BOLD);

    let total_skills = extensions.iter().filter(|e| e.category == "Skill").count();
    let enabled_skills = extensions
        .iter()
        .filter(|e| e.category == "Skill" && e.enabled)
        .count();

    let tab_span = |label: &'static str, active: bool| -> Span<'static> {
        if active {
            Span::styled(format!("[{label}]"), active_tab_style)
        } else {
            Span::styled(format!(" {label} "), muted)
        }
    };
    let header_line = Line::from(vec![
        tab_span(
            "Installed",
            picker.extensions_tab == ExtensionsTab::Installed,
        ),
        Span::raw(" "),
        tab_span("Roots", picker.extensions_tab == ExtensionsTab::Roots),
        Span::raw(" "),
        tab_span("Registry", picker.extensions_tab == ExtensionsTab::Registry),
        Span::styled(
            format!("  ({enabled_skills}/{total_skills} skills active)"),
            muted,
        ),
    ]);
    let filter_line = if picker.query.is_empty() {
        Line::styled("Filter: (type to search)", muted)
    } else {
        Line::from(vec![
            Span::styled("Filter: ", muted),
            Span::styled(
                picker.query.clone(),
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    };

    let footer_rows = usize::from(picker.error.is_some() || picker.status_notice.is_some());
    let header_rows = 2usize;
    let list_height = usize::from(area.height)
        .saturating_sub(header_rows + footer_rows)
        .max(1);
    let width = usize::from(area.width.saturating_sub(2).max(16));

    let mut body_lines: Vec<Line<'static>> = vec![header_line, filter_line];
    let mut total_items = 0usize;
    let mut window_start = 0usize;

    match picker.extensions_tab {
        ExtensionsTab::Installed => {
            let filtered = filtered_extensions(extensions, &picker.query);
            total_items = filtered.len();
            if filtered.is_empty() {
                body_lines.push(Line::styled(
                    if extensions.is_empty() {
                        "No MCP servers, skills, or hooks configured."
                    } else {
                        "No installed extensions match the filter."
                    },
                    muted,
                ));
            } else {
                let selected = picker.selected.min(filtered.len().saturating_sub(1));
                let window = visible_range(filtered.len(), selected, list_height);
                window_start = window.start;
                for (index, extension) in filtered
                    .iter()
                    .enumerate()
                    .skip(window.start)
                    .take(window.len())
                {
                    let origin_tag = if extension.origin.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", extension.origin)
                    };
                    let label = format!(
                        "{}{separator}{}{origin_tag}",
                        extension.category, extension.name
                    );
                    let label = truncate_to_width(&label, width.saturating_sub(12).max(10), "…");
                    body_lines.push(row(
                        index == selected,
                        label,
                        extension.status.clone(),
                        glyph_mode,
                        theme,
                    ));
                }
            }
        }
        ExtensionsTab::Roots => {
            total_items = origins.len();
            if origins.is_empty() {
                body_lines.push(Line::styled("No skill discovery roots configured.", muted));
            } else {
                let selected = picker.selected.min(origins.len().saturating_sub(1));
                let window = visible_range(origins.len(), selected, list_height);
                window_start = window.start;
                for (index, origin) in origins
                    .iter()
                    .enumerate()
                    .skip(window.start)
                    .take(window.len())
                {
                    let state = if origin.root_enabled {
                        "active"
                    } else {
                        "muted"
                    };
                    body_lines.push(row(
                        index == selected,
                        format!("Root{separator}{}", origin.origin),
                        format!(
                            "{}/{} enabled{separator}{state}",
                            origin.enabled_skills, origin.total_skills
                        ),
                        glyph_mode,
                        theme,
                    ));
                }
            }
        }
        ExtensionsTab::Registry => {
            if picker.registry_loading {
                body_lines.push(Line::styled(
                    "Loading open Agent Skills catalog (openai/skills)…",
                    Style::default().fg(theme.thinking),
                ));
            } else {
                let filtered = filtered_registry(registry, &picker.query);
                total_items = filtered.len();
                if filtered.is_empty() {
                    body_lines.push(Line::styled(
                        if registry.is_empty() {
                            "No remote skills loaded yet. Press Tab or use `/skills install <name>`."
                        } else {
                            "No registry skills match the filter."
                        },
                        muted,
                    ));
                } else {
                    let selected = picker.selected.min(filtered.len().saturating_sub(1));
                    let window = visible_range(filtered.len(), selected, list_height);
                    window_start = window.start;
                    for (index, entry) in filtered
                        .iter()
                        .enumerate()
                        .skip(window.start)
                        .take(window.len())
                    {
                        let status = if entry.installed {
                            "installed"
                        } else {
                            "Enter to install"
                        };
                        let label = truncate_to_width(
                            &format!("{}  [{}]", entry.name, entry.repo),
                            width.saturating_sub(18).max(10),
                            "…",
                        );
                        body_lines.push(row(
                            index == selected,
                            label,
                            status.to_owned(),
                            glyph_mode,
                            theme,
                        ));
                    }
                }
            }
        }
    }

    if let Some(error) = picker.error.as_deref() {
        body_lines.push(Line::styled(
            truncate_to_width(error, width, "…"),
            Style::default().fg(theme.error),
        ));
    } else if let Some(notice) = picker.status_notice.as_deref() {
        body_lines.push(Line::styled(
            truncate_to_width(notice, width, "…"),
            Style::default().fg(theme.success),
        ));
    }

    let need_scrollbar = total_items > list_height && area.width > 2;
    let text_area = if need_scrollbar {
        Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height)
    } else {
        area
    };
    paint(frame, text_area, body_lines, theme);
    if need_scrollbar {
        let sb_y = area.y.saturating_add(header_rows as u16);
        let sb_h = u16::try_from(list_height)
            .unwrap_or(1)
            .min(area.bottom().saturating_sub(sb_y));
        if sb_h > 0 {
            let sb = Rect::new(area.right().saturating_sub(1), sb_y, 1, sb_h);
            render_scrollbar_glyphs(
                frame,
                sb,
                window_start as u32,
                total_items as u32,
                list_height as u32,
                theme,
                true,
                glyph_mode == GlyphMode::Ascii,
            );
        }
    }
}

pub const THEMES: [ThemeKind; 4] = [
    ThemeKind::MitsuroDark,
    ThemeKind::MitsuroLight,
    ThemeKind::TerminalAdaptive,
    ThemeKind::HighContrast,
];
pub const MOTION: [MotionPreference; 3] = [
    MotionPreference::Full,
    MotionPreference::Reduced,
    MotionPreference::Off,
];

pub fn render_appearance(
    frame: &mut Frame,
    area: Rect,
    picker: &PickerUiState,
    selected_theme: ThemeKind,
    selected_motion: MotionPreference,
    glyph_mode: GlyphMode,
    theme: SemanticTheme,
) {
    let mut lines = vec![Line::styled(
        "theme",
        Style::default().fg(theme.foreground_muted),
    )];
    for (index, value) in THEMES.iter().enumerate() {
        lines.push(row(
            picker.selected == index,
            format!("{value:?}"),
            if *value == selected_theme {
                "selected"
            } else {
                ""
            }
            .to_owned(),
            glyph_mode,
            theme,
        ));
    }
    lines.push(Line::default());
    lines.push(Line::styled(
        "motion",
        Style::default().fg(theme.foreground_muted),
    ));
    for (index, value) in MOTION.iter().enumerate() {
        lines.push(row(
            picker.selected == THEMES.len() + index,
            format!("{value:?}"),
            if *value == selected_motion {
                "selected"
            } else {
                ""
            }
            .to_owned(),
            glyph_mode,
            theme,
        ));
    }
    paint(frame, area, lines, theme);
}

fn paint(frame: &mut Frame, area: Rect, lines: Vec<Line<'_>>, theme: SemanticTheme) {
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().fg(theme.foreground).bg(theme.surface)),
        area,
    );
}
