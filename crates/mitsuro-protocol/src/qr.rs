//! Shared QR code encoding and confirmed device-pairing link helpers for TUI and Rune Desktop.

use qrcode::{Color, EcLevel, QrCode};
use serde::{Deserialize, Serialize};

/// Pairing invitation returned once by `POST /api/device-pairing/invitations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInvitationDto {
    pub id: String,
    pub secret: String,
    pub origin: String,
    pub expires_at: i64,
}

/// Pending phone pairing request awaiting owner confirmation on Desktop or TUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDeviceDto {
    pub id: String,
    pub name: String,
    pub comparison_code: String,
    pub expires_at: i64,
}

/// Approved (or revoked) paired device returned by `GET /api/device-pairing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDeviceDto {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub expires_at: i64,
    #[serde(default)]
    pub revoked_at: Option<i64>,
}

/// Overview payload returned by `GET /api/device-pairing`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PairingOverviewDto {
    #[serde(default)]
    pub pairing_version: u8,
    #[serde(default)]
    pub devices: Vec<PairedDeviceDto>,
    #[serde(default)]
    pub pending: Vec<PendingDeviceDto>,
}

/// Build the canonical `mitsuro://pair#v=1&origin=...&secret=...` URI scanned by Mitsuro Mobile.
///
/// The fragment carries a one-use invitation secret, never an owner credential.
pub fn build_pairing_uri(origin: &str, secret: &str) -> String {
    let clean_origin = origin.trim().trim_end_matches('/');
    let clean_secret = secret.trim();
    format!(
        "mitsuro://pair#v=1&origin={}&secret={}",
        percent_encode_component(clean_origin),
        percent_encode_component(clean_secret),
    )
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for &byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Pre-encoded QR matrix shared by both Rune Desktop (vector rectangles) and TUI (Unicode half-blocks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    /// Row-major `size * size` vector where `true` means dark module.
    pub modules: Vec<bool>,
}

impl QrMatrix {
    /// Encode `data` into a scannable QR matrix using Medium error correction.
    pub fn encode(data: &str) -> Result<Self, String> {
        let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M)
            .map_err(|err| format!("QR encode failed: {err}"))?;
        let size = code.width();
        let modules = code
            .into_colors()
            .into_iter()
            .map(|c| c == Color::Dark)
            .collect();
        Ok(Self { size, modules })
    }

    /// Returns `true` if the module at `(x, y)` is dark. Out-of-bounds coordinates return `false` (light quiet zone).
    pub fn is_dark(&self, x: isize, y: isize) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= self.size || y >= self.size {
            return false;
        }
        self.modules[y * self.size + x]
    }

    /// Render the QR matrix into compact terminal lines using Unicode half-blocks
    /// (`█`, `▀`, `▄`, ` `) with a 2-module light quiet zone on every side.
    ///
    /// Render these lines with **dark foreground on bright white background**
    /// (`fg = Black, bg = White`) so standard phone cameras scan reliably regardless
    /// of terminal color theme.
    pub fn render_unicode_half_blocks(&self) -> Vec<String> {
        let border: isize = 2;
        let total = (self.size as isize) + border * 2;
        let mut lines = Vec::with_capacity((total as usize).div_ceil(2));
        let mut y = -border;
        while y < (self.size as isize) + border {
            let mut line = String::with_capacity(total as usize * 3);
            for x in -border..((self.size as isize) + border) {
                let top = self.is_dark(x, y);
                let bottom = if y + 1 < (self.size as isize) + border {
                    self.is_dark(x, y + 1)
                } else {
                    false
                };
                let ch = match (top, bottom) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                };
                line.push(ch);
            }
            lines.push(line);
            y += 2;
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_canonical_pair_fragment_uri_matching_mobile_parser() {
        let secret = format!("mitsuro_pair_{}", "a".repeat(64));
        let uri = build_pairing_uri("https://honey-1.taila8563f.ts.net:8443/", &secret);
        assert_eq!(
            uri,
            format!(
                "mitsuro://pair#v=1&origin=https%3A%2F%2Fhoney-1.taila8563f.ts.net%3A8443&secret={secret}"
            )
        );
    }

    #[test]
    fn encodes_pairing_uri_to_square_qr_and_half_block_lines() {
        let secret = format!("mitsuro_pair_{}", "0123456789abcdef".repeat(4));
        let uri = build_pairing_uri("https://honey-1.taila8563f.ts.net:8443", &secret);
        let qr = QrMatrix::encode(&uri).expect("pairing URI should encode cleanly");
        assert!(qr.size >= 33);
        assert_eq!(qr.modules.len(), qr.size * qr.size);

        // Top-left finder pattern corner is always dark.
        assert!(qr.is_dark(0, 0));
        // Quiet zone outside bounds is always light.
        assert!(!qr.is_dark(-1, -1));

        let lines = qr.render_unicode_half_blocks();
        let expected_width = qr.size + 4;
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|l| l.chars().count() == expected_width));
        // First row is all quiet zone (spaces).
        assert!(lines[0].chars().all(|c| c == ' '));
    }
}
