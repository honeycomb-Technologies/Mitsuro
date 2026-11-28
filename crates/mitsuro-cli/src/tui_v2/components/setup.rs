//! First-run connection screen and Connections overlay body.
//!
//! Chrome owns the outer title and footer shelf. This module paints only the
//! step body: a short subtitle, a centered left-aligned list, and errors.

use ratatui::{
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::tui_v2::{
    app::state::{SetupStep, UiState},
    model::capability::GlyphMode,
    presentation::theme::SemanticTheme,
    services::SetupSnapshot,
};

const CONTENT_WIDTH: u16 = 56;

pub fn render(
    frame: &mut Frame,
    area: Rect,
    state: &UiState,
    setup: Option<&SetupSnapshot>,
    theme: SemanticTheme,
) {
    if area.is_empty() {
        return;
    }
    // Match overlay surface so the body does not flash a second plate.
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(theme.surface)),
        area,
    );

    let ascii = state.capability.glyph_mode == GlyphMode::Ascii;
    let (pointer, connected, disconnected, separator, up_arrow, down_arrow, mask_char) = if ascii {
        ("> ", "+ ", "o ", " | ", "^", "v", "*")
    } else {
        ("› ", "● ", "○ ", " · ", "↑", "↓", "•")
    };

    let content_width = CONTENT_WIDTH.min(area.width.saturating_sub(2)).max(1);
    let max_text_width = usize::from(content_width);
    let error_lines: Vec<String> = state
        .setup
        .error
        .as_deref()
        .map(|err| {
            let text = if ascii {
                err.replace('…', "...")
            } else {
                err.to_owned()
            };
            wrap_text(&text, max_text_width)
        })
        .unwrap_or_default();
    let reserved_for_error = if error_lines.is_empty() {
        0
    } else {
        1 + error_lines.len()
    };

    let mut lines: Vec<Line<'_>> = Vec::new();
    lines.push(Line::styled(
        step_subtitle(state.setup.step),
        Style::default().fg(theme.foreground_muted),
    ));
    lines.push(Line::default());

    let in_overlay = state.overlay.is_some();

    if let Some(setup) = setup {
        match state.setup.step {
            SetupStep::Provider => {
                // Leave room for subtitle(2) + optional hint(2) + error lines + scroll cues(2).
                let max_list_rows = usize::from(area.height)
                    .saturating_sub(4 + reserved_for_error)
                    .max(3);
                let total = setup.providers.len();
                let selected = state.setup.provider_index.min(total.saturating_sub(1));
                let (start, end) = scroll_window(total, selected, max_list_rows);
                if start > 0 {
                    lines.push(Line::styled(
                        format!("  {up_arrow} {start} more"),
                        Style::default().fg(theme.foreground_muted),
                    ));
                }
                for (index, provider) in setup
                    .providers
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(end - start)
                {
                    let active = index == selected;
                    let status = if provider.connected {
                        if provider.id.is_local() {
                            format!("local{separator}connected")
                        } else {
                            "connected".to_owned()
                        }
                    } else if provider.id.is_local() {
                        format!("local{separator}connect")
                    } else {
                        "authenticate".to_owned()
                    };
                    lines.push(provider_row(
                        if active { pointer } else { "  " },
                        if provider.connected {
                            connected
                        } else {
                            disconnected
                        },
                        provider.connected,
                        &provider.label,
                        &status,
                        active,
                        theme,
                    ));
                }
                if end < total {
                    lines.push(Line::styled(
                        format!("  {down_arrow} {} more", total - end),
                        Style::default().fg(theme.foreground_muted),
                    ));
                }
                if let Some(active_provider) = setup.providers.get(selected) {
                    let hint = if active_provider.connected {
                        if active_provider.id.is_local() {
                            format!("Enter models{separator}e edit{separator}r refresh{separator}d disconnect")
                        } else {
                            format!("Enter models{separator}e re-auth{separator}d disconnect")
                        }
                    } else {
                        "Enter connect".to_owned()
                    };
                    lines.push(Line::default());
                    lines.push(Line::styled(
                        hint,
                        Style::default().fg(theme.foreground_muted),
                    ));
                }
            }
            SetupStep::Credential => {
                if let Some(provider) = setup.providers.get(state.setup.provider_index) {
                    let is_local = provider.id.is_local();
                    if is_local {
                        lines.push(Line::styled(
                            format!("{}{separator}Endpoint URL", provider.label),
                            Style::default()
                                .fg(theme.foreground)
                                .add_modifier(Modifier::BOLD),
                        ));
                        for wrapped in wrap_text(
                            "Enter to connect. Optional: ctx=10240 key=token",
                            max_text_width,
                        ) {
                            lines.push(Line::styled(
                                wrapped,
                                Style::default().fg(theme.foreground_muted),
                            ));
                        }
                    } else {
                        lines.push(Line::styled(
                            format!("{}{separator}API key", provider.label),
                            Style::default()
                                .fg(theme.foreground)
                                .add_modifier(Modifier::BOLD),
                        ));
                        for wrapped in wrap_text(
                            "Paste below. Value is masked and stored securely.",
                            max_text_width,
                        ) {
                            lines.push(Line::styled(
                                wrapped,
                                Style::default().fg(theme.foreground_muted),
                            ));
                        }
                    }
                    if in_overlay {
                        lines.push(Line::default());
                        lines.push(inline_credential_line(
                            state.composer.text(),
                            !is_local,
                            mask_char,
                            max_text_width,
                            theme,
                        ));
                    }
                }
            }
            SetupStep::AuthMethod => {
                if let Some(provider) = setup.providers.get(state.setup.provider_index) {
                    lines.push(Line::styled(
                        provider.label.as_str(),
                        Style::default()
                            .fg(theme.identity)
                            .add_modifier(Modifier::BOLD),
                    ));
                    lines.push(Line::default());
                    for (index, method) in provider.auth_methods.iter().enumerate() {
                        let active = index == state.setup.auth_method_index;
                        lines.push(Line::from(vec![
                            Span::styled(
                                if active { pointer } else { "  " },
                                Style::default().fg(theme.identity),
                            ),
                            Span::styled(
                                method.to_string(),
                                Style::default()
                                    .fg(theme.foreground)
                                    .add_modifier(if active {
                                        Modifier::BOLD
                                    } else {
                                        Modifier::empty()
                                    }),
                            ),
                        ]));
                    }
                }
            }
            SetupStep::OAuthWaiting | SetupStep::OAuthPasteCode | SetupStep::CatalogLoading => {
                if let Some(message) = &state.setup.oauth_message {
                    let display = if ascii {
                        message.replace('…', "...")
                    } else {
                        message.clone()
                    };
                    for wrapped in wrap_text(&display, max_text_width) {
                        lines.push(Line::styled(wrapped, Style::default().fg(theme.foreground)));
                    }
                }
                if let Some(code) = &state.setup.device_code {
                    lines.push(Line::styled(
                        format!("device code{separator}{code}"),
                        Style::default()
                            .fg(theme.identity)
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                if let Some(url) = &state.setup.oauth_url {
                    for wrapped in wrap_text(url, max_text_width) {
                        lines.push(Line::styled(
                            wrapped,
                            Style::default().fg(theme.foreground_muted),
                        ));
                    }
                }
                if in_overlay && state.setup.step == SetupStep::OAuthPasteCode {
                    lines.push(Line::default());
                    lines.push(inline_credential_line(
                        state.composer.text(),
                        true,
                        mask_char,
                        max_text_width,
                        theme,
                    ));
                }
            }
            SetupStep::Model => {
                if let Some(provider) = setup.providers.get(state.setup.provider_index) {
                    lines.push(Line::styled(
                        provider.label.as_str(),
                        Style::default()
                            .fg(theme.identity)
                            .add_modifier(Modifier::BOLD),
                    ));
                    lines.push(Line::default());
                    if provider.models.is_empty() {
                        let empty_msg = if provider.id.is_local() {
                            "No models loaded yet. Press r to refresh or e to edit."
                        } else {
                            "No models available yet. Press r to refresh."
                        };
                        for wrapped in wrap_text(empty_msg, max_text_width) {
                            lines.push(Line::styled(
                                wrapped,
                                Style::default().fg(theme.foreground_muted),
                            ));
                        }
                    } else {
                        let max_list_rows = usize::from(area.height)
                            .saturating_sub(6 + reserved_for_error)
                            .max(3);
                        let total = provider.models.len();
                        let selected = state.setup.model_index.min(total.saturating_sub(1));
                        let (start, end) = scroll_window(total, selected, max_list_rows);
                        if start > 0 {
                            lines.push(Line::styled(
                                format!("  {up_arrow} {start} more"),
                                Style::default().fg(theme.foreground_muted),
                            ));
                        }
                        for (index, model) in provider
                            .models
                            .iter()
                            .enumerate()
                            .skip(start)
                            .take(end - start)
                        {
                            let active = index == selected;
                            lines.push(Line::from(vec![
                                Span::styled(
                                    if active { pointer } else { "  " },
                                    Style::default().fg(theme.identity),
                                ),
                                Span::styled(
                                    model.label.as_str(),
                                    Style::default()
                                        .fg(theme.foreground)
                                        .add_modifier(if active {
                                            Modifier::BOLD
                                        } else {
                                            Modifier::empty()
                                        }),
                                ),
                            ]));
                        }
                        if end < total {
                            lines.push(Line::styled(
                                format!("  {down_arrow} {} more", total - end),
                                Style::default().fg(theme.foreground_muted),
                            ));
                        }
                    }
                    lines.push(Line::default());
                    lines.push(Line::styled(
                        format!("Enter select{separator}r refresh{separator}e edit"),
                        Style::default().fg(theme.foreground_muted),
                    ));
                }
            }
        }
    }

    if !error_lines.is_empty() {
        lines.push(Line::default());
        for err_line in error_lines {
            lines.push(Line::styled(err_line, Style::default().fg(theme.error)));
        }
    }

    let content_height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .min(area.height);
    let content = Rect::new(
        area.x
            .saturating_add(area.width.saturating_sub(content_width) / 2),
        area.y
            .saturating_add(area.height.saturating_sub(content_height) / 2),
        content_width,
        content_height,
    );
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Left)
            .style(Style::default().bg(theme.surface)),
        content,
    );
}

fn scroll_window(total: usize, selected: usize, capacity: usize) -> (usize, usize) {
    if total <= capacity || capacity == 0 {
        return (0, total);
    }
    // Reserve up to 2 rows when scroll indicators appear.
    let visible = capacity.saturating_sub(2).max(1);
    let start = selected
        .saturating_sub(visible / 2)
        .min(total.saturating_sub(visible));
    let end = (start + visible).min(total);
    (start, end)
}

fn inline_credential_line<'a>(
    raw: &str,
    masked: bool,
    mask_char: &str,
    max_width: usize,
    theme: SemanticTheme,
) -> Line<'a> {
    let display = if raw.is_empty() {
        if masked {
            "(paste value, then press Enter)".to_owned()
        } else {
            "(enter URL, then press Enter)".to_owned()
        }
    } else if masked {
        mask_char.repeat(raw.chars().count().min(max_width.saturating_sub(4)))
    } else {
        let budget = max_width.saturating_sub(4).max(1);
        let width = UnicodeWidthStr::width(raw);
        if width <= budget {
            raw.to_owned()
        } else {
            // Keep the trailing end visible while typing long URLs.
            let mut tail = String::new();
            let mut acc = 0usize;
            for ch in raw.chars().rev() {
                let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
                if acc + w > budget {
                    break;
                }
                acc += w;
                tail.push(ch);
            }
            tail.chars().rev().collect()
        }
    };
    Line::from(vec![
        Span::styled(
            "> ",
            Style::default()
                .fg(theme.identity)
                .bg(theme.selection_surface),
        ),
        Span::styled(
            display,
            Style::default()
                .fg(if raw.is_empty() {
                    theme.foreground_muted
                } else {
                    theme.foreground
                })
                .bg(theme.selection_surface),
        ),
        Span::styled(" ", Style::default().bg(theme.selection_surface)),
    ])
}

fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
    let width = max_width.max(8);
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        let mut current = String::new();
        for word in raw_line.split_whitespace() {
            let word_w = UnicodeWidthStr::width(word);
            let cur_w = UnicodeWidthStr::width(current.as_str());
            if !current.is_empty() && cur_w + 1 + word_w > width {
                lines.push(std::mem::take(&mut current));
            }
            if word_w > width && current.is_empty() {
                let mut chunk = String::new();
                let mut chunk_w = 0usize;
                for ch in word.chars() {
                    let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
                    if chunk_w + cw > width && !chunk.is_empty() {
                        lines.push(std::mem::take(&mut chunk));
                        chunk_w = 0;
                    }
                    chunk.push(ch);
                    chunk_w += cw;
                }
                if !chunk.is_empty() {
                    current = chunk;
                }
            } else {
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(word);
            }
        }
        if !current.is_empty() || lines.is_empty() {
            lines.push(current);
        }
    }
    lines
}

fn step_subtitle(step: SetupStep) -> &'static str {
    match step {
        SetupStep::Provider => "Choose a provider",
        SetupStep::AuthMethod => "Choose how to authenticate",
        SetupStep::Credential => "Enter credential",
        SetupStep::OAuthWaiting => "Complete in browser",
        SetupStep::OAuthPasteCode => "Paste authorization code",
        SetupStep::CatalogLoading => "Refreshing model catalog",
        SetupStep::Model => "Choose a model",
    }
}

fn provider_row<'a>(
    pointer: &'a str,
    glyph: &'a str,
    connected: bool,
    label: &'a str,
    status: &str,
    active: bool,
    theme: SemanticTheme,
) -> Line<'a> {
    // Fixed columns so the centered block stays a clean vertical list:
    // pointer(2) + glyph(2) + label padded + status
    let label_width = 18usize;
    let mut padded = label.to_owned();
    let width = UnicodeWidthStr::width(padded.as_str());
    if width < label_width {
        padded.push_str(&" ".repeat(label_width - width));
    }
    Line::from(vec![
        Span::styled(pointer, Style::default().fg(theme.identity)),
        Span::styled(
            glyph,
            Style::default().fg(if connected {
                theme.success
            } else {
                theme.foreground_muted
            }),
        ),
        Span::styled(
            padded,
            Style::default()
                .fg(theme.foreground)
                .add_modifier(if active {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
        Span::styled(
            format!("  {status}"),
            Style::default().fg(theme.foreground_muted),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use mitsuro_core::ai::providers::ProviderId;
    use ratatui::{backend::TestBackend, Terminal};

    use crate::tui_v2::{
        app::state::UiState,
        model::{
            capability::{CapabilityProfile, ColorDepth, GlyphMode},
            overlay::OverlayKind,
        },
        presentation::theme::{SemanticTheme, ThemeKind},
        services::{SetupProvider, SetupSnapshot},
    };

    use super::*;

    #[test]
    fn subtitles_are_short_and_step_specific() {
        assert_eq!(step_subtitle(SetupStep::Provider), "Choose a provider");
        assert_eq!(
            step_subtitle(SetupStep::AuthMethod),
            "Choose how to authenticate"
        );
        assert_eq!(step_subtitle(SetupStep::Model), "Choose a model");
    }

    #[test]
    fn provider_list_scrolls_and_stays_ascii_clean_for_all_twelve_providers() {
        let setup = SetupSnapshot {
            providers: ProviderId::all()
                .iter()
                .copied()
                .map(|id| SetupProvider {
                    id,
                    label: id.to_string(),
                    connected: id == ProviderId::Exo,
                    auth_methods: id.auth_methods(),
                    models: Vec::new(),
                })
                .collect(),
            selected_model: None,
        };
        let mut state = UiState::preview(CapabilityProfile {
            glyph_mode: GlyphMode::Ascii,
            color_depth: ColorDepth::Monochrome,
        });
        state.setup.step = SetupStep::Provider;
        state.setup.provider_index = setup.providers.len() - 1;
        let theme = SemanticTheme::resolve(ThemeKind::MitsuroDark, ColorDepth::Monochrome);

        let mut terminal = Terminal::new(TestBackend::new(64, 14)).expect("terminal");
        terminal
            .draw(|frame| render(frame, frame.area(), &state, Some(&setup), theme))
            .expect("render");
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered.is_ascii(),
            "ASCII setup render leaked Unicode glyphs: {rendered}"
        );
        assert!(
            rendered.contains("OpenAI-Compatible"),
            "scrolled provider list must reveal bottom local provider: {rendered}"
        );
    }

    #[test]
    fn overlay_credential_renders_inline_input_and_masks_api_keys() {
        let setup = SetupSnapshot {
            providers: vec![
                SetupProvider {
                    id: ProviderId::Exo,
                    label: "Exo".to_owned(),
                    connected: false,
                    auth_methods: ProviderId::Exo.auth_methods(),
                    models: Vec::new(),
                },
                SetupProvider {
                    id: ProviderId::OpenAI,
                    label: "OpenAI".to_owned(),
                    connected: false,
                    auth_methods: ProviderId::OpenAI.auth_methods(),
                    models: Vec::new(),
                },
            ],
            selected_model: None,
        };
        let theme = SemanticTheme::resolve(ThemeKind::MitsuroDark, ColorDepth::TrueColor);

        // Local provider shows plaintext URL inline inside Connections overlay.
        let mut state = UiState::preview(CapabilityProfile {
            glyph_mode: GlyphMode::Unicode,
            color_depth: ColorDepth::TrueColor,
        });
        state.overlay = Some(crate::tui_v2::model::overlay::OverlayState {
            id: crate::tui_v2::model::overlay::OverlayId::from_sequence(1),
            kind: OverlayKind::Connections,
            phase: crate::tui_v2::model::overlay::OverlayPhase::Ready,
            return_focus: crate::tui_v2::model::focus::FocusTarget::Composer,
        });
        state.setup.step = SetupStep::Credential;
        state.setup.provider_index = 0;
        state.composer.insert("http://127.0.0.1:52415 ctx=10240");
        let mut terminal = Terminal::new(TestBackend::new(64, 14)).expect("terminal");
        terminal
            .draw(|frame| render(frame, frame.area(), &state, Some(&setup), theme))
            .expect("render local");
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("http://127.0.0.1:52415 ctx=10240"));

        // Cloud API key stays masked inside Connections overlay.
        state.setup.provider_index = 1;
        state.composer.clear_all();
        state.composer.insert("sk-never-render-inline");
        terminal
            .draw(|frame| render(frame, frame.area(), &state, Some(&setup), theme))
            .expect("render cloud");
        let rendered_cloud: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!rendered_cloud.contains("sk-never-render-inline"));
        assert!(rendered_cloud.contains("••••"));
    }

    #[test]
    fn wrap_text_splits_long_error_messages_cleanly() {
        let wrapped = wrap_text(
            "Connected to Exo at http://127.0.0.1:52415, but no model instance is loaded yet.",
            30,
        );
        assert!(wrapped.len() >= 3);
        assert!(wrapped.iter().all(|line| line.len() <= 30));
    }
}
