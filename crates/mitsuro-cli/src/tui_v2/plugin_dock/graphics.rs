//! Dual-mode pixel graphics renderer for the Mitsuro plugin dock:
//! - Tear-free 60fps Kitty Graphics Protocol (flushed inside DEC Mode 2026 sync update)
//! - Crisp truecolor Unicode half-block (`▀`) fallback for all non-Kitty terminals.

use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};

/// Dedicated Kitty image IDs for double-buffering the plugin dock.
/// Chosen high so they never collide with `ratatui-image` attachment previews.
const KITTY_DOCK_ID_A: u32 = 9001;
const KITTY_DOCK_ID_B: u32 = 9002;

static NEXT_FRAME_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_frame_id() -> u64 {
    NEXT_FRAME_ID.fetch_add(1, Ordering::Relaxed)
}

/// Zero-copy RGBA pixel framebuffer emitted by dock plugins and emulators.
#[derive(Debug, Clone)]
pub struct PluginFrame {
    pub frame_id: u64,
    pub pixels: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

impl PluginFrame {
    pub fn from_rgba(pixels: Vec<u8>, width: u32, height: u32) -> Self {
        debug_assert_eq!(pixels.len(), (width as usize) * (height as usize) * 4);
        Self {
            frame_id: next_frame_id(),
            pixels: Arc::new(pixels),
            width,
            height,
        }
    }

    pub fn bump_id(&mut self) {
        self.frame_id = next_frame_id();
    }
}

/// Active pixel graphics backend for the plugin dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsMode {
    Kitty,
    HalfBlock,
}

/// Pending Kitty graphics write to execute inside `TerminalSession`'s DEC 2026 block.
#[derive(Debug, Clone)]
pub enum KittyFlushAction {
    Draw {
        frame: PluginFrame,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
    },
    Clear,
}

/// Double-buffered Kitty graphics encoder with reusable buffers (zero per-frame allocs).
pub struct KittyGraphics {
    active_id: u32,
    mode: GraphicsMode,
    cell_width: u16,
    cell_height: u16,
    rgb_buffer: Vec<u8>,
    compressed_buffer: Vec<u8>,
}

impl Default for KittyGraphics {
    fn default() -> Self {
        Self::detect()
    }
}

impl KittyGraphics {
    pub fn detect() -> Self {
        let mode = detect_graphics_mode();
        let (cell_width, cell_height) = query_cell_size().unwrap_or((8, 16));
        Self {
            active_id: KITTY_DOCK_ID_A,
            mode,
            cell_width,
            cell_height,
            rgb_buffer: Vec::new(),
            compressed_buffer: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn with_mode(mode: GraphicsMode) -> Self {
        Self {
            active_id: KITTY_DOCK_ID_A,
            mode,
            cell_width: 8,
            cell_height: 16,
            rgb_buffer: Vec::new(),
            compressed_buffer: Vec::new(),
        }
    }

    pub fn mode(&self) -> GraphicsMode {
        self.mode
    }

    #[cfg(test)]
    pub fn set_mode(&mut self, mode: GraphicsMode) {
        self.mode = mode;
    }

    pub fn toggle_mode(&mut self) -> GraphicsMode {
        self.mode = match self.mode {
            GraphicsMode::Kitty => GraphicsMode::HalfBlock,
            GraphicsMode::HalfBlock => GraphicsMode::Kitty,
        };
        self.mode
    }

    pub fn refresh_cell_size(&mut self) {
        if let Some((w, h)) = query_cell_size() {
            self.cell_width = w;
            self.cell_height = h;
        }
    }

    pub fn pixels_for_cells(&self, cols: u16, rows: u16) -> (u32, u32) {
        let cw = u32::from(self.cell_width.max(1));
        let ch = u32::from(self.cell_height.max(1));
        (u32::from(cols) * cw, u32::from(rows) * ch)
    }

    /// Compute an aspect-ratio-preserving sub-rect centered inside `area`.
    pub fn fit_rect(&self, area: Rect, frame_w: u32, frame_h: u32) -> Rect {
        if area.is_empty() || frame_w == 0 || frame_h == 0 {
            return area;
        }
        let cw = f64::from(self.cell_width.max(1));
        let ch = f64::from(self.cell_height.max(1));
        let avail_px_w = f64::from(area.width) * cw;
        let avail_px_h = f64::from(area.height) * ch;
        let scale = (avail_px_w / f64::from(frame_w)).min(avail_px_h / f64::from(frame_h));
        let target_cols = ((f64::from(frame_w) * scale / cw).round() as u16).clamp(1, area.width);
        let target_rows = ((f64::from(frame_h) * scale / ch).round() as u16).clamp(1, area.height);
        let x = area.x + area.width.saturating_sub(target_cols) / 2;
        let y = area.y + area.height.saturating_sub(target_rows) / 2;
        Rect::new(x, y, target_cols, target_rows)
    }

    /// Transmit and display `frame` via Kitty graphics protocol using double-buffering.
    /// Does NOT call `flush()` so the caller can flush atomically with `EndSynchronizedUpdate`.
    pub fn write_frame<W: Write>(
        &mut self,
        writer: &mut W,
        frame: &PluginFrame,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
    ) -> io::Result<()> {
        if frame.width == 0 || frame.height == 0 || cols == 0 || rows == 0 {
            return Ok(());
        }
        let expected = (frame.width as usize) * (frame.height as usize) * 4;
        if frame.pixels.len() < expected {
            return Ok(());
        }

        let old_id = self.active_id;
        let new_id = if old_id == KITTY_DOCK_ID_A {
            KITTY_DOCK_ID_B
        } else {
            KITTY_DOCK_ID_A
        };
        self.active_id = new_id;

        // Save cursor, move to placement origin, draw new image, delete previous, restore cursor.
        write!(writer, "\x1b[s\x1b[{};{}H", row + 1, col + 1)?;
        self.transmit_and_place(writer, frame, new_id, cols, rows)?;
        write!(writer, "\x1b_Ga=d,d=i,i={old_id},q=2\x1b\\\x1b[u")?;
        Ok(())
    }

    /// Delete both double-buffer image IDs from the terminal.
    pub fn write_clear<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        write!(
            writer,
            "\x1b_Ga=d,d=i,i={KITTY_DOCK_ID_A},q=2\x1b\\\x1b_Ga=d,d=i,i={KITTY_DOCK_ID_B},q=2\x1b\\"
        )
    }

    fn transmit_and_place<W: Write>(
        &mut self,
        writer: &mut W,
        frame: &PluginFrame,
        id: u32,
        cols: u16,
        rows: u16,
    ) -> io::Result<()> {
        let all_opaque = frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[3] == 255);

        let (pixel_bytes, format): (&[u8], u32) = if all_opaque {
            self.rgb_buffer.clear();
            self.rgb_buffer
                .reserve((frame.width as usize) * (frame.height as usize) * 3);
            for px in frame.pixels.as_chunks::<4>().0 {
                self.rgb_buffer.push(px[0]);
                self.rgb_buffer.push(px[1]);
                self.rgb_buffer.push(px[2]);
            }
            (&self.rgb_buffer, 24)
        } else {
            (&frame.pixels, 32)
        };

        self.compressed_buffer.clear();
        {
            let mut encoder = ZlibEncoder::new(&mut self.compressed_buffer, Compression::fast());
            encoder.write_all(pixel_bytes)?;
            encoder.finish()?;
        }

        let encoded = BASE64.encode(&self.compressed_buffer);
        const CHUNK_SIZE: usize = 4096;
        let bytes = encoded.as_bytes();
        let chunk_count = bytes.chunks(CHUNK_SIZE).len().max(1);

        for (index, chunk) in bytes.chunks(CHUNK_SIZE).enumerate() {
            let chunk_str = std::str::from_utf8(chunk).unwrap_or("");
            let more = u8::from(index + 1 < chunk_count);
            if index == 0 {
                write!(
                    writer,
                    "\x1b_Ga=T,q=2,f={format},o=z,s={},v={},i={id},c={cols},r={rows},t=d,C=1,m={more};{chunk_str}\x1b\\",
                    frame.width, frame.height,
                )?;
            } else {
                write!(writer, "\x1b_Gq=2,m={more};{chunk_str}\x1b\\")?;
            }
        }
        Ok(())
    }
}

/// Render an RGBA pixel frame directly into a Ratatui buffer using truecolor
/// Unicode upper-half-block (`▀`) cells (2 vertical pixels per terminal cell).
pub fn render_half_block(frame: &PluginFrame, area: Rect, buf: &mut Buffer, fallback_bg: Color) {
    if area.is_empty() || frame.width == 0 || frame.height == 0 {
        return;
    }
    let expected = (frame.width as usize) * (frame.height as usize) * 4;
    if frame.pixels.len() < expected {
        return;
    }

    let grid_w = u32::from(area.width);
    let grid_h = u32::from(area.height) * 2;
    let scale = (f64::from(grid_w) / f64::from(frame.width))
        .min(f64::from(grid_h) / f64::from(frame.height));
    let draw_w = ((f64::from(frame.width) * scale).round() as u32).clamp(1, grid_w);
    let draw_h = ((f64::from(frame.height) * scale).round() as u32).clamp(2, grid_h);
    let draw_h = (draw_h / 2).max(1) * 2;

    let offset_x = (grid_w.saturating_sub(draw_w)) / 2;
    let offset_y_cells = (area.height.saturating_sub((draw_h / 2) as u16)) / 2;
    let draw_rows = ((draw_h / 2) as u16).min(area.height);

    let sample = |gx: u32, gy: u32| -> Color {
        let sx = ((gx as u64 * frame.width as u64) / draw_w as u64).min((frame.width - 1) as u64)
            as usize;
        let sy = ((gy as u64 * frame.height as u64) / draw_h as u64).min((frame.height - 1) as u64)
            as usize;
        let idx = (sy * frame.width as usize + sx) * 4;
        let r = frame.pixels[idx];
        let g = frame.pixels[idx + 1];
        let b = frame.pixels[idx + 2];
        let a = frame.pixels[idx + 3];
        if a < 16 {
            fallback_bg
        } else {
            Color::Rgb(r, g, b)
        }
    };

    for row in 0..draw_rows {
        let buf_y = area.y + offset_y_cells + row;
        if buf_y >= area.bottom() {
            break;
        }
        let top_py = u32::from(row) * 2;
        let bot_py = top_py + 1;
        for col in 0..draw_w {
            let buf_x = area.x + (offset_x + col) as u16;
            if buf_x >= area.right() {
                break;
            }
            let top = sample(col, top_py);
            let bot = sample(col, bot_py);
            if let Some(cell) = buf.cell_mut((buf_x, buf_y)) {
                cell.set_symbol("▀")
                    .set_style(Style::default().fg(top).bg(bot));
            }
        }
    }
}

/// Detect whether the active terminal supports Kitty graphics protocol.
pub fn detect_graphics_mode() -> GraphicsMode {
    if let Ok(override_mode) = std::env::var("MITSURO_DOCK_GRAPHICS") {
        let lower = override_mode.trim().to_ascii_lowercase();
        if lower == "halfblock" || lower == "ascii" || lower == "fallback" {
            return GraphicsMode::HalfBlock;
        }
        if lower == "kitty" {
            return GraphicsMode::Kitty;
        }
    }
    if std::env::var_os("TMUX").is_some() || std::env::var_os("STY").is_some() {
        return GraphicsMode::HalfBlock;
    }
    if std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
    {
        return GraphicsMode::Kitty;
    }
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let term_program = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if term.contains("kitty")
        || term.contains("ghostty")
        || term.contains("wezterm")
        || term_program.contains("kitty")
        || term_program.contains("ghostty")
        || term_program.contains("wezterm")
    {
        GraphicsMode::Kitty
    } else {
        GraphicsMode::HalfBlock
    }
}

/// Query terminal pixel cell dimensions via `TIOCGWINSZ` on Unix.
pub fn query_cell_size() -> Option<(u16, u16)> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;

        #[repr(C)]
        struct Winsize {
            ws_row: u16,
            ws_col: u16,
            ws_xpixel: u16,
            ws_ypixel: u16,
        }

        let mut ws = Winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let fd = std::io::stdout().as_raw_fd();
        let rc = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) };
        if rc == 0 && ws.ws_xpixel > 0 && ws.ws_ypixel > 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            let cw = ws.ws_xpixel / ws.ws_col;
            let ch = ws.ws_ypixel / ws.ws_row;
            if cw > 0 && ch > 0 {
                return Some((cw, ch));
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(w: u32, h: u32, r: u8, g: u8, b: u8, a: u8) -> PluginFrame {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            px.extend_from_slice(&[r, g, b, a]);
        }
        PluginFrame::from_rgba(px, w, h)
    }

    #[test]
    fn kitty_graphics_emits_double_buffered_compressed_rgb_sequence() {
        let mut kg = KittyGraphics::with_mode(GraphicsMode::Kitty);
        let frame = solid_frame(4, 4, 240, 180, 60, 255);
        let mut out = Vec::new();
        kg.write_frame(&mut out, &frame, 10, 5, 20, 10).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("\x1b[6;11H"), "cursor move expected");
        assert!(text.contains("\x1b_Ga=T,q=2,f=24,o=z,s=4,v=4,i=9002,c=20,r=10,t=d,C=1,m=0;"));
        assert!(text.contains("\x1b_Ga=d,d=i,i=9001,q=2\x1b\\"));
    }

    #[test]
    fn half_block_fallback_paints_upper_and_lower_pixel_colors() {
        let frame = PluginFrame::from_rgba(vec![255, 0, 0, 255, 0, 0, 255, 255], 1, 2);
        let area = Rect::new(0, 0, 4, 1);
        let mut buf = Buffer::empty(area);
        render_half_block(&frame, area, &mut buf, Color::Black);

        let painted = buf
            .content()
            .iter()
            .find(|cell| cell.symbol() == "▀")
            .expect("half-block cell should be painted");
        assert_eq!(painted.fg, Color::Rgb(255, 0, 0));
        assert_eq!(painted.bg, Color::Rgb(0, 0, 255));
    }
}
