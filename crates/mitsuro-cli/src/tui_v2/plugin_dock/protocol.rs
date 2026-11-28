//! Universal out-of-process dock plugin IPC protocol and manifest discovery.
//!
//! Any language (Rust, Python, Node/Bun, Go, Zig) can power the Mitsuro bottom
//! plugin dock by speaking newline-delimited JSON on stdin/stdout, or using the
//! binary pixel-frame fast path for 60fps games and emulators.

use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

/// Magic 4-byte prefix marking a binary pixel frame on plugin stdout.
/// Format:
/// - `[0..4]`: `b"\x00MDF"` (Mitsuro Dock Frame)
/// - `[4..8]`: `u32` little-endian payload length (bytes following header)
/// - `[8..12]`: `u32` little-endian width (pixels)
/// - `[12..16]`: `u32` little-endian height (pixels)
/// - `[16]`: `u8` encoding (`0` = raw RGBA, `1` = zlib-compressed RGBA)
/// - `[17..17+payload_len]`: pixel payload
pub const BINARY_FRAME_MAGIC: &[u8; 4] = b"\x00MDF";
pub const BINARY_ENCODING_RAW_RGBA: u8 = 0;
pub const BINARY_ENCODING_ZLIB_RGBA: u8 = 1;
/// Hard cap on a single plugin frame payload (8 MiB) to guard against runaway plugins.
pub const MAX_FRAME_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap on decoded RGBA frame dimensions.
pub const MAX_FRAME_DIMENSION: u32 = 2048;

/// Control messages sent from Mitsuro host to a dock plugin (NDJSON over stdin).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    Init {
        cols: u16,
        rows: u16,
        pixel_width: u32,
        pixel_height: u32,
    },
    Resize {
        cols: u16,
        rows: u16,
        pixel_width: u32,
        pixel_height: u32,
    },
    Focus {
        focused: bool,
    },
    Tick {
        dt_ms: u32,
    },
    Key {
        code: String,
        #[serde(default)]
        modifiers: Vec<String>,
        #[serde(default = "default_true")]
        pressed: bool,
    },
    Gamepad {
        button: String,
        pressed: bool,
    },
    Action {
        name: String,
    },
    Shutdown,
}

fn default_true() -> bool {
    true
}

/// A styled text row emitted by text-based dock plugins.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StyledTextLine {
    pub text: String,
    #[serde(default)]
    pub tone: TextTone,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextTone {
    #[default]
    Normal,
    Muted,
    Accent,
    Success,
    Warning,
    Error,
}

/// Messages emitted by a dock plugin on stdout (either NDJSON or binary frame).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginMessage {
    TextFrame {
        lines: Vec<StyledTextLine>,
        #[serde(default)]
        status: Option<String>,
    },
    PixelFrame {
        width: u32,
        height: u32,
        rgba_base64: String,
        #[serde(default)]
        status: Option<String>,
    },
    Status {
        text: String,
    },
    Log {
        message: String,
    },
}

/// Decoded event read from a plugin stdout stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedPluginOutput {
    TextFrame {
        lines: Vec<StyledTextLine>,
        status: Option<String>,
    },
    PixelFrame {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        status: Option<String>,
    },
    Status(String),
    Log(String),
}

/// Encode a binary pixel frame (raw or zlib-compressed RGBA) to `writer`.
pub fn write_binary_pixel_frame<W: io::Write>(
    writer: &mut W,
    width: u32,
    height: u32,
    payload: &[u8],
    encoding: u8,
) -> io::Result<()> {
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame payload exceeds u32"))?;
    writer.write_all(BINARY_FRAME_MAGIC)?;
    writer.write_all(&payload_len.to_le_bytes())?;
    writer.write_all(&width.to_le_bytes())?;
    writer.write_all(&height.to_le_bytes())?;
    writer.write_all(&[encoding])?;
    writer.write_all(payload)?;
    writer.flush()
}

/// Read the next NDJSON or binary frame from a plugin's buffered stdout.
/// Returns `Ok(None)` cleanly on EOF.
pub fn read_next_plugin_output<R: BufRead>(
    reader: &mut R,
) -> io::Result<Option<DecodedPluginOutput>> {
    loop {
        let peek = reader.fill_buf()?;
        if peek.is_empty() {
            return Ok(None);
        }

        // Binary frame fast path starts with NUL byte (`\x00MDF`).
        if peek[0] == BINARY_FRAME_MAGIC[0] {
            let mut header = [0u8; 17];
            reader.read_exact(&mut header)?;
            if &header[0..4] != BINARY_FRAME_MAGIC {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid binary dock frame magic",
                ));
            }
            let payload_len =
                u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
            let width = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
            let height = u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
            let encoding = header[16];

            if payload_len > MAX_FRAME_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("frame payload too large: {payload_len} bytes"),
                ));
            }
            if width == 0
                || height == 0
                || width > MAX_FRAME_DIMENSION
                || height > MAX_FRAME_DIMENSION
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid frame dimensions: {width}x{height}"),
                ));
            }

            let mut payload = vec![0u8; payload_len];
            reader.read_exact(&mut payload)?;

            let expected_rgba = (width as usize)
                .checked_mul(height as usize)
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame size overflow"))?;

            let rgba = match encoding {
                BINARY_ENCODING_RAW_RGBA => payload,
                BINARY_ENCODING_ZLIB_RGBA => {
                    let decoder = ZlibDecoder::new(payload.as_slice());
                    let mut out = Vec::with_capacity(expected_rgba.min(MAX_FRAME_PAYLOAD_BYTES));
                    decoder
                        .take((expected_rgba as u64).saturating_add(1))
                        .read_to_end(&mut out)?;
                    out
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unsupported binary frame encoding: {other}"),
                    ));
                }
            };

            if rgba.len() != expected_rgba {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "decoded RGBA size mismatch: got {} bytes for {}x{} (expected {})",
                        rgba.len(),
                        width,
                        height,
                        expected_rgba
                    ),
                ));
            }

            return Ok(Some(DecodedPluginOutput::PixelFrame {
                width,
                height,
                rgba,
                status: None,
            }));
        }

        // Otherwise read a newline-delimited JSON line.
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.starts_with('{') {
            // Treat stray plain-text lines as non-fatal log output.
            return Ok(Some(DecodedPluginOutput::Log(trimmed.to_owned())));
        }
        let msg: PluginMessage = serde_json::from_str(trimmed).map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid plugin JSON message: {err}"),
            )
        })?;
        match msg {
            PluginMessage::TextFrame { lines, status } => {
                return Ok(Some(DecodedPluginOutput::TextFrame { lines, status }));
            }
            PluginMessage::PixelFrame {
                width,
                height,
                rgba_base64,
                status,
            } => {
                if width == 0
                    || height == 0
                    || width > MAX_FRAME_DIMENSION
                    || height > MAX_FRAME_DIMENSION
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid JSON pixel frame dimensions: {width}x{height}"),
                    ));
                }
                let rgba = BASE64.decode(rgba_base64.as_bytes()).map_err(|err| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("invalid base64: {err}"))
                })?;
                let expected = (width as usize) * (height as usize) * 4;
                if rgba.len() != expected {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "JSON pixel frame size mismatch: got {} for {}x{}",
                            rgba.len(),
                            width,
                            height
                        ),
                    ));
                }
                return Ok(Some(DecodedPluginOutput::PixelFrame {
                    width,
                    height,
                    rgba,
                    status,
                }));
            }
            PluginMessage::Status { text } => {
                return Ok(Some(DecodedPluginOutput::Status(text)));
            }
            PluginMessage::Log { message } => {
                return Ok(Some(DecodedPluginOutput::Log(message)));
            }
        }
    }
}

/// Manifest describing an external community dock plugin (`dock.toml` or `plugin.toml`).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DockPluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_plugin_fps")]
    pub fps: u16,
    #[serde(skip)]
    pub root_dir: PathBuf,
}

fn default_plugin_fps() -> u16 {
    30
}

/// Discover community dock plugin manifests from `~/.mitsuro/dock-plugins` and
/// optional workspace `.mitsuro/dock-plugins`.
pub fn discover_external_plugins(working_dir: Option<&Path>) -> Vec<DockPluginManifest> {
    let mut roots = Vec::new();
    if let Some(cwd) = working_dir {
        roots.push(cwd.join(".mitsuro").join("dock-plugins"));
    }
    roots.push(mitsuro_core::paths::config_dir().join("dock-plugins"));

    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let manifest_path = ["dock.toml", "plugin.toml"]
                .iter()
                .map(|name| dir.join(name))
                .find(|p| p.is_file());
            let Some(manifest_path) = manifest_path else {
                continue;
            };
            let Ok(content) = std::fs::read_to_string(&manifest_path) else {
                continue;
            };
            if content.len() > 64 * 1024 {
                continue;
            }
            let Ok(mut manifest) = toml::from_str::<DockPluginManifest>(&content) else {
                continue;
            };
            manifest.id = manifest.id.trim().to_ascii_lowercase();
            if manifest.id.is_empty()
                || manifest.command.trim().is_empty()
                || !seen.insert(manifest.id.clone())
            {
                continue;
            }
            manifest.fps = manifest.fps.clamp(1, 60);
            manifest.root_dir = dir;
            found.push(manifest);
        }
    }

    found.sort_by_key(|manifest| manifest.name.to_ascii_lowercase());
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::{BufReader, Write};

    #[test]
    fn binary_zlib_frame_roundtrips_cleanly() {
        let rgba = vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 1, 2, 3, 255,
        ];
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&rgba).unwrap();
        let compressed = encoder.finish().unwrap();

        let mut wire = Vec::new();
        write_binary_pixel_frame(&mut wire, 2, 2, &compressed, BINARY_ENCODING_ZLIB_RGBA).unwrap();

        let mut reader = BufReader::new(wire.as_slice());
        let decoded = read_next_plugin_output(&mut reader).unwrap().unwrap();
        assert_eq!(
            decoded,
            DecodedPluginOutput::PixelFrame {
                width: 2,
                height: 2,
                rgba,
                status: None,
            }
        );
        assert_eq!(read_next_plugin_output(&mut reader).unwrap(), None);
    }

    #[test]
    fn ndjson_text_and_pixel_messages_parse_cleanly() {
        let rgba = vec![255, 0, 0, 255];
        let b64 = BASE64.encode(&rgba);
        let wire = format!(
            "{{\"type\":\"text_frame\",\"lines\":[{{\"text\":\"hello\",\"tone\":\"accent\"}}],\"status\":\"ok\"}}\n\
             {{\"type\":\"pixel_frame\",\"width\":1,\"height\":1,\"rgba_base64\":\"{b64}\"}}\n"
        );
        let mut reader = BufReader::new(wire.as_bytes());

        let first = read_next_plugin_output(&mut reader).unwrap().unwrap();
        assert_eq!(
            first,
            DecodedPluginOutput::TextFrame {
                lines: vec![StyledTextLine {
                    text: "hello".to_owned(),
                    tone: TextTone::Accent,
                }],
                status: Some("ok".to_owned()),
            }
        );
        let second = read_next_plugin_output(&mut reader).unwrap().unwrap();
        assert_eq!(
            second,
            DecodedPluginOutput::PixelFrame {
                width: 1,
                height: 1,
                rgba,
                status: None,
            }
        );
    }

    #[test]
    fn discovers_external_dock_plugin_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join(".mitsuro/dock-plugins/demo");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("dock.toml"),
            r#"
id = "demo-clock"
name = "Demo Clock"
description = "Test widget"
command = "python3"
args = ["clock.py"]
fps = 10
"#,
        )
        .unwrap();

        let found = discover_external_plugins(Some(dir.path()));
        let demo = found
            .iter()
            .find(|p| p.id == "demo-clock")
            .expect("manifest");
        assert_eq!(demo.name, "Demo Clock");
        assert_eq!(demo.fps, 10);
        assert_eq!(demo.command, "python3");
    }
}
