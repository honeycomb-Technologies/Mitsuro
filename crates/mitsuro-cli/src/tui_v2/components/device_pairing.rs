//! Confirmed QR code & comparison-code mobile pairing overlay (`/pair`).

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use crate::tui_v2::{app::state::DevicePairingTuiState, presentation::theme::SemanticTheme};

pub fn render_device_pairing(
    frame: &mut Frame,
    area: Rect,
    pairing: &DevicePairingTuiState,
    theme: SemanticTheme,
) {
    if area.is_empty() {
        return;
    }

    let qr_width = pairing
        .qr_lines
        .first()
        .map(|line| line.chars().count() as u16)
        .unwrap_or(0);
    let side_by_side = qr_width > 0 && area.width >= qr_width.saturating_add(34);

    if side_by_side {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(qr_width.saturating_add(2)),
                Constraint::Min(28),
            ])
            .split(area);
        render_qr_block(frame, chunks[0], pairing, theme);
        render_details(frame, chunks[1], pairing, theme);
    } else {
        let qr_rows = pairing.qr_lines.len() as u16;
        let max_qr_rows = area.height.saturating_sub(8).min(qr_rows);
        if max_qr_rows > 0 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(max_qr_rows + 1), Constraint::Min(6)])
                .split(area);
            render_qr_block(frame, chunks[0], pairing, theme);
            render_details(frame, chunks[1], pairing, theme);
        } else {
            render_details(frame, area, pairing, theme);
        }
    }
}

fn render_qr_block(
    frame: &mut Frame,
    area: Rect,
    pairing: &DevicePairingTuiState,
    theme: SemanticTheme,
) {
    if pairing.qr_lines.is_empty() {
        let msg = if pairing.loading {
            "Generating 2-minute QR invitation…"
        } else {
            "Press [r] to generate a fresh pairing QR code."
        };
        frame.render_widget(
            Paragraph::new(msg)
                .style(Style::default().fg(theme.foreground_muted))
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }

    // High-contrast dark modules on solid white background so phone cameras scan
    // cleanly regardless of terminal theme or transparency.
    let qr_style = Style::default().fg(Color::Black).bg(Color::White);
    let lines: Vec<Line<'static>> = pairing
        .qr_lines
        .iter()
        .map(|row| Line::from(Span::styled(row.clone(), qr_style)))
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_details(
    frame: &mut Frame,
    area: Rect,
    pairing: &DevicePairingTuiState,
    theme: SemanticTheme,
) {
    let mut lines: Vec<Line<'static>> = Vec::new();

    if let Some(ref origin) = pairing.origin {
        lines.push(Line::from(vec![
            Span::styled("Server: ", Style::default().fg(theme.foreground_muted)),
            Span::styled(
                origin.clone(),
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "1. Open Mitsuro Mobile -> Pair using a QR code",
        Style::default().fg(theme.foreground),
    )));
    lines.push(Line::from(Span::styled(
        "2. Scan this QR and tap Request pairing",
        Style::default().fg(theme.foreground),
    )));
    lines.push(Line::from(Span::styled(
        "3. Match the code below, then press [a] Approve",
        Style::default().fg(theme.foreground),
    )));

    if let Some(ref notice) = pairing.notice {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            notice.clone(),
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD),
        )));
    }

    if let Some(ref err) = pairing.error {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            err.clone(),
            Style::default().fg(theme.error),
        )));
    }

    lines.push(Line::default());
    if pairing.pending.is_empty() {
        lines.push(Line::from(Span::styled(
            if pairing.qr_lines.is_empty() {
                "No pending pairing requests."
            } else {
                "Waiting for phone scan… (valid 2 min)"
            },
            Style::default().fg(theme.foreground_muted),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "PENDING APPROVAL",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
        for pending in &pairing.pending {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {}  ", pending.name),
                    Style::default()
                        .fg(theme.foreground)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" CODE: {} ", pending.comparison_code),
                    Style::default()
                        .fg(Color::Black)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        lines.push(Line::from(Span::styled(
            "  Press [a] Approve  ·  [d] Deny",
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD),
        )));
    }

    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "PAIRED DEVICES",
        Style::default()
            .fg(theme.foreground_muted)
            .add_modifier(Modifier::BOLD),
    )));

    let active_devices: Vec<_> = pairing
        .devices
        .iter()
        .filter(|d| d.revoked_at.is_none())
        .collect();
    if active_devices.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No paired devices yet.",
            Style::default().fg(theme.foreground_muted),
        )));
    } else {
        for (idx, device) in active_devices.iter().enumerate() {
            let selected = idx == pairing.selected_device.min(active_devices.len() - 1);
            let marker = if selected { "> " } else { "  " };
            let style = if selected {
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground_muted)
            };
            lines.push(Line::from(Span::styled(
                format!(
                    "{}{}  ({})",
                    marker,
                    device.name,
                    &device.id[..device.id.len().min(10)]
                ),
                style,
            )));
        }
        lines.push(Line::from(Span::styled(
            "  ↑/↓ select  ·  [x] Revoke selected device",
            Style::default().fg(theme.foreground_muted),
        )));
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, Terminal};

    use super::*;
    use crate::tui_v2::{
        model::capability::ColorDepth,
        presentation::theme::{SemanticTheme, ThemeKind},
    };

    #[test]
    fn renders_qr_pending_confirmation_code_and_paired_devices() {
        let secret = format!("mitsuro_pair_{}", "a".repeat(64));
        let uri =
            mitsuro_protocol::build_pairing_uri("https://honey-1.example.ts.net:8443", &secret);
        let qr = mitsuro_protocol::QrMatrix::encode(&uri).expect("qr");
        let state = DevicePairingTuiState {
            loading: false,
            origin: Some("https://honey-1.example.ts.net:8443".to_owned()),
            invitation_id: Some("inv-1".to_owned()),
            pair_uri: Some(uri),
            qr_lines: qr.render_unicode_half_blocks(),
            expires_at: Some(9_999_999_999),
            pending: vec![mitsuro_protocol::PendingDeviceDto {
                id: "inv-1".to_owned(),
                name: "Galaxy Z Fold".to_owned(),
                comparison_code: "AB12-CD34".to_owned(),
                expires_at: 9_999_999_999,
            }],
            devices: vec![mitsuro_protocol::PairedDeviceDto {
                id: "dev_1234567890".to_owned(),
                name: "iPhone".to_owned(),
                created_at: 100,
                expires_at: 9_999_999_999,
                revoked_at: None,
            }],
            selected_device: 0,
            notice: None,
            error: None,
        };
        let theme = SemanticTheme::resolve(ThemeKind::MitsuroDark, ColorDepth::TrueColor);
        let backend = TestBackend::new(100, 32);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_device_pairing(frame, area, &state, theme);
            })
            .expect("draw");
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(rendered.contains("CODE: AB12-CD34"));
        assert!(rendered.contains("Galaxy Z Fold"));
        assert!(rendered.contains("iPhone"));
    }
}
