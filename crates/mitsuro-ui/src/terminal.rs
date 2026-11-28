//! Pure-Rust VT100/VT220/Xterm-256color/TrueColor terminal emulator and Rune key encoder.
//!
//! Designed to pair with Mitsuro's persistent server PTY WebSocket (`/api/terminals/:id/stream`)
//! or a local `portable-pty` shell fallback, rendering directly inside Rune's GPU text pipeline
//! with Graphite Brass ANSI colors, alternate screen support (`vim`, `htop`, `less`, `mitsuro`),
//! scroll regions (`DECSTBM`), OSC live titles, and a 2,000-line scrollback ring buffer.

use std::collections::VecDeque;

use rune::color::srgb_decode;
use rune::{text::Span, Color, Key, KeyEvent};

#[inline]
fn srgb_u8(r: u8, g: u8, b: u8) -> Color {
    Color {
        r: srgb_decode(r as f32 / 255.0),
        g: srgb_decode(g as f32 / 255.0),
        b: srgb_decode(b as f32 / 255.0),
        a: 1.0,
    }
}

#[inline]
fn srgb_f32(r: f32, g: f32, b: f32) -> Color {
    Color {
        r: srgb_decode(r),
        g: srgb_decode(g),
        b: srgb_decode(b),
        a: 1.0,
    }
}

const MAX_SCROLLBACK: usize = 2_000;

/// Resolved terminal cell color specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TermColor {
    #[default]
    DefaultFg,
    DefaultBg,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Visual attributes attached to a single terminal grid cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellAttrs {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub invisible: bool,
}

/// One monospace cell in the terminal screen buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermCell {
    pub ch: char,
    pub fg: TermColor,
    pub bg: TermColor,
    pub attrs: CellAttrs,
}

impl Default for TermCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: TermColor::DefaultFg,
            bg: TermColor::DefaultBg,
            attrs: CellAttrs::default(),
        }
    }
}

/// Cursor metadata for a rendered terminal line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderedCursor {
    pub col: usize,
    pub ch: char,
}

/// Pre-styled single terminal row ready for `rune::rich` rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedTerminalRow {
    pub text: String,
    pub spans: Vec<Span>,
    pub cursor: Option<RenderedCursor>,
}

/// Raw 16-byte cell unpacked from `libghostty-vt` (`ghostty_render_state_get_viewport` /
/// `ghostty_terminal_get_scrollback_line`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GhosttyCell {
    pub codepoint: u32,
    pub fg_rgb: [u8; 3],
    pub bg_rgb: [u8; 3],
    /// Bitmask matching `libghostty-vt` WASM flags:
    /// `1=BOLD, 2=ITALIC, 4=UNDERLINE, 8=STRIKETHROUGH, 16=INVERSE, 32=INVISIBLE, 64=BLINK, 128=FAINT`.
    pub flags: u8,
    pub width: u8,
}

/// Renderable viewport snapshot produced by `libghostty-vt` (or demo seed) for one terminal tab.
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalViewportSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cursor_visible: bool,
    pub in_alternate: bool,
    pub app_cursor_keys: bool,
    pub bracketed_paste: bool,
    pub scrollback_len: usize,
    pub scroll_offset: usize,
    pub title: Option<String>,
    pub engine_label: String,
    pub render_rev: u64,
    pub rendered_rows: Vec<RenderedTerminalRow>,
}

impl Default for TerminalViewportSnapshot {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
            in_alternate: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            scrollback_len: 0,
            scroll_offset: 0,
            title: None,
            engine_label: "libghostty-vt".to_string(),
            render_rev: 0,
            rendered_rows: Vec::new(),
        }
    }
}

/// Convert one row of unpacked `libghostty-vt` cells into a run-merged `RenderedTerminalRow`.
pub fn render_ghostty_row_spans(
    cells: &[GhosttyCell],
    default_fg_rgb: [u8; 3],
    default_bg_rgb: [u8; 3],
    cursor_col: Option<usize>,
    dark: bool,
) -> RenderedTerminalRow {
    const FLAG_BOLD: u8 = 1;
    const FLAG_ITALIC: u8 = 2;
    const FLAG_UNDERLINE: u8 = 4;
    const FLAG_INVERSE: u8 = 16;
    const FLAG_INVISIBLE: u8 = 32;
    const FLAG_FAINT: u8 = 128;

    let mut last_interesting = 0usize;
    for (idx, cell) in cells.iter().enumerate() {
        let ch = char::from_u32(cell.codepoint).unwrap_or(' ');
        let non_blank = ch != '\0' && ch != ' ';
        let styled =
            cell.bg_rgb != default_bg_rgb || (cell.flags & (FLAG_INVERSE | FLAG_UNDERLINE)) != 0;
        if non_blank || styled || cursor_col == Some(idx) {
            last_interesting = idx + 1;
        }
    }
    if let Some(cc) = cursor_col {
        last_interesting = last_interesting.max((cc + 1).min(cells.len()));
    }
    if last_interesting == 0 {
        return RenderedTerminalRow {
            text: " ".to_string(),
            spans: Vec::new(),
            cursor: None,
        };
    }

    let slice = &cells[..last_interesting];
    let mut text = String::with_capacity(slice.len());
    let mut spans: Vec<Span> = Vec::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct StyleKey {
        fg: [u8; 3],
        bg: [u8; 3],
        has_bg: bool,
        bold: bool,
        faint: bool,
        italic: bool,
        underline: bool,
        is_cursor: bool,
    }

    let mut run_start = 0usize;
    let mut run_style: Option<StyleKey> = None;
    let mut rendered_cursor = None;

    let push_run = |spans: &mut Vec<Span>, start: usize, end: usize, style: StyleKey| {
        if start >= end {
            return;
        }
        let is_default = !style.is_cursor
            && style.fg == default_fg_rgb
            && !style.has_bg
            && !style.bold
            && !style.faint
            && !style.italic
            && !style.underline;
        if is_default {
            return;
        }
        let mut span = Span::new(start, end).mono();
        if style.is_cursor {
            let cursor_bg = if dark {
                srgb_f32(0.616, 0.451, 1.0)
            } else {
                srgb_f32(0.459, 0.345, 0.659)
            };
            let cursor_fg = srgb_f32(0.98, 0.975, 0.99);
            span = span.color(cursor_fg).bg(cursor_bg, 0.5);
        } else {
            let mut fg = srgb_u8(style.fg[0], style.fg[1], style.fg[2]);
            if style.faint {
                fg = fg.alpha(0.62);
            }
            if style.fg != default_fg_rgb || style.faint {
                span = span.color(fg);
            }
            if style.has_bg {
                let bg = srgb_u8(style.bg[0], style.bg[1], style.bg[2]);
                span = span.bg(bg, 0.5);
            }
            if style.bold {
                span = span.bold();
            }
            if style.italic {
                span = span.italic();
            }
            if style.underline {
                span = span.underline(fg);
            }
        }
        spans.push(span);
    };

    for (idx, cell) in slice.iter().enumerate() {
        // Wide-char trailing spacer cell (width == 0 with NUL codepoint): skip to keep alignment clean.
        if cell.width == 0 && cell.codepoint == 0 {
            continue;
        }
        let is_cursor = cursor_col == Some(idx);
        let raw_ch = if cell.codepoint == 0 || (cell.flags & FLAG_INVISIBLE) != 0 {
            ' '
        } else {
            char::from_u32(cell.codepoint).unwrap_or(' ')
        };
        if is_cursor {
            rendered_cursor = Some(RenderedCursor {
                col: idx,
                ch: raw_ch,
            });
        }
        let inverse = (cell.flags & FLAG_INVERSE) != 0;
        let (fg, bg) = if inverse {
            (cell.bg_rgb, cell.fg_rgb)
        } else {
            (cell.fg_rgb, cell.bg_rgb)
        };
        let key = StyleKey {
            fg,
            bg,
            has_bg: bg != default_bg_rgb || inverse,
            bold: (cell.flags & FLAG_BOLD) != 0,
            faint: (cell.flags & FLAG_FAINT) != 0,
            italic: (cell.flags & FLAG_ITALIC) != 0,
            underline: (cell.flags & FLAG_UNDERLINE) != 0,
            is_cursor,
        };
        let byte_pos = text.len();
        match run_style {
            Some(prev) if prev == key => {}
            Some(prev) => {
                push_run(&mut spans, run_start, byte_pos, prev);
                run_start = byte_pos;
                run_style = Some(key);
            }
            None => {
                run_start = byte_pos;
                run_style = Some(key);
            }
        }
        text.push(raw_ch);
    }

    if let Some(prev) = run_style {
        push_run(&mut spans, run_start, text.len(), prev);
    }

    RenderedTerminalRow {
        text,
        spans,
        cursor: rendered_cursor,
    }
}

/// Mitsuro Graphite Brass dark/light ANSI 16-color palette as `0x00RRGGBB` values for `libghostty-vt`.
pub fn ghostty_palette_rgb(dark: bool) -> ([u8; 3], [u8; 3], [u8; 3], [[u8; 3]; 16]) {
    if dark {
        (
            [237, 234, 230], // fg #edeae6
            [14, 14, 17],    // bg #0e0e11
            [157, 115, 255], // cursor #9d73ff
            [
                [24, 24, 30],
                [214, 98, 110],
                [106, 186, 134],
                [196, 166, 108],
                [120, 162, 214],
                [168, 134, 226],
                [108, 184, 188],
                [218, 214, 208],
                [96, 94, 108],
                [236, 128, 138],
                [134, 212, 162],
                [220, 192, 134],
                [150, 188, 236],
                [194, 162, 246],
                [138, 210, 214],
                [246, 244, 240],
            ],
        )
    } else {
        (
            [30, 29, 36],    // fg #1e1d24
            [246, 243, 238], // bg #f6f3ee
            [117, 88, 168],  // cursor
            [
                [34, 32, 40],
                [184, 54, 68],
                [42, 128, 76],
                [146, 112, 44],
                [46, 98, 168],
                [114, 72, 178],
                [36, 124, 132],
                [226, 220, 212],
                [116, 112, 126],
                [206, 72, 86],
                [56, 152, 92],
                [168, 130, 52],
                [68, 120, 194],
                [138, 92, 206],
                [48, 146, 156],
                [248, 246, 242],
            ],
        )
    }
}

/// Graphite Brass dark and warm alabaster light ANSI 16-color terminal palettes.
pub fn resolve_term_color(color: TermColor, is_bg: bool, dark: bool) -> Color {
    let default_fg = if dark {
        srgb_f32(0.929, 0.918, 0.902) // #edeae6 warm ivory
    } else {
        srgb_f32(0.118, 0.114, 0.141) // #1e1d24 deep graphite
    };
    let default_bg = if dark {
        srgb_f32(0.055, 0.055, 0.067) // #0e0e11 obsidian
    } else {
        srgb_f32(0.965, 0.953, 0.933) // #f6f3ee alabaster
    };

    match color {
        TermColor::DefaultFg => default_fg,
        TermColor::DefaultBg => default_bg,
        TermColor::Rgb(r, g, b) => srgb_u8(r, g, b),
        TermColor::Indexed(idx) => {
            indexed_color(idx, dark, if is_bg { default_bg } else { default_fg })
        }
    }
}

fn indexed_color(idx: u8, dark: bool, _fallback: Color) -> Color {
    // 0..15 ANSI standard + bright colors tuned to Mitsuro Graphite Brass
    let ansi_dark: [(u8, u8, u8); 16] = [
        (24, 24, 30),    // 0 black
        (214, 98, 110),  // 1 red
        (106, 186, 134), // 2 green
        (196, 166, 108), // 3 yellow (brass)
        (120, 162, 214), // 4 blue
        (168, 134, 226), // 5 magenta (mineral violet / pulse)
        (108, 184, 188), // 6 cyan
        (218, 214, 208), // 7 white
        (96, 94, 108),   // 8 bright black
        (236, 128, 138), // 9 bright red
        (134, 212, 162), // 10 bright green
        (220, 192, 134), // 11 bright yellow
        (150, 188, 236), // 12 bright blue
        (194, 162, 246), // 13 bright magenta
        (138, 210, 214), // 14 bright cyan
        (246, 244, 240), // 15 bright white
    ];
    let ansi_light: [(u8, u8, u8); 16] = [
        (34, 32, 40),    // 0 black
        (184, 54, 68),   // 1 red
        (42, 128, 76),   // 2 green
        (146, 112, 44),  // 3 yellow (deep brass)
        (46, 98, 168),   // 4 blue
        (114, 72, 178),  // 5 magenta (deep violet)
        (36, 124, 132),  // 6 cyan
        (226, 220, 212), // 7 white
        (116, 112, 126), // 8 bright black
        (206, 72, 86),   // 9 bright red
        (56, 152, 92),   // 10 bright green
        (168, 130, 52),  // 11 bright yellow
        (68, 120, 194),  // 12 bright blue
        (138, 92, 206),  // 13 bright magenta
        (48, 146, 156),  // 14 bright cyan
        (248, 246, 242), // 15 bright white
    ];

    if idx < 16 {
        let (r, g, b) = if dark {
            ansi_dark[idx as usize]
        } else {
            ansi_light[idx as usize]
        };
        return srgb_u8(r, g, b);
    }

    if idx < 232 {
        let c = idx - 16;
        let r = c / 36;
        let g = (c % 36) / 6;
        let b = c % 6;
        let scale = |v: u8| {
            if v == 0 {
                0.0
            } else {
                (55.0 + 40.0 * v as f32) / 255.0
            }
        };
        return srgb_f32(scale(r), scale(g), scale(b));
    }

    let gray = (8.0 + 10.0 * (idx - 232) as f32) / 255.0;
    srgb_f32(gray, gray, gray)
}

#[derive(Debug, Clone)]
struct ScreenBuffer {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<TermCell>>,
    scrollback: VecDeque<Vec<TermCell>>,
    cursor_col: usize,
    cursor_row: usize,
    saved_cursor: (usize, usize),
    scroll_top: usize,
    scroll_bottom: usize,
    pending_wrap: bool,
}

impl ScreenBuffer {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(2);
        Self {
            cols,
            rows,
            cells: vec![vec![TermCell::default(); cols]; rows],
            scrollback: VecDeque::new(),
            cursor_col: 0,
            cursor_row: 0,
            saved_cursor: (0, 0),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            pending_wrap: false,
        }
    }

    fn clear_all(&mut self, blank: TermCell) {
        for row in &mut self.cells {
            row.fill(blank);
        }
        self.pending_wrap = false;
    }

    fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.max(2);
        let new_rows = new_rows.max(2);
        if new_cols == self.cols && new_rows == self.rows {
            return;
        }
        for row in &mut self.cells {
            row.resize(new_cols, TermCell::default());
        }
        if new_rows > self.rows {
            let extra = new_rows - self.rows;
            for _ in 0..extra {
                self.cells.push(vec![TermCell::default(); new_cols]);
            }
        } else if new_rows < self.rows {
            let drop_count = self.rows - new_rows;
            // Push top overflow lines into scrollback if cursor is near bottom.
            let lines_to_scroll = self.cursor_row.saturating_sub(new_rows - 1).min(drop_count);
            for _ in 0..lines_to_scroll {
                if !self.cells.is_empty() {
                    let evicted = self.cells.remove(0);
                    self.push_scrollback(evicted);
                }
            }
            self.cells.truncate(new_rows);
            self.cursor_row = self.cursor_row.saturating_sub(lines_to_scroll);
        }
        self.cols = new_cols;
        self.rows = new_rows;
        self.cursor_col = self.cursor_col.min(self.cols - 1);
        self.cursor_row = self.cursor_row.min(self.rows - 1);
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.pending_wrap = false;
    }

    fn push_scrollback(&mut self, line: Vec<TermCell>) {
        if self.scrollback.len() >= MAX_SCROLLBACK {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(line);
    }

    fn scroll_up(&mut self, count: usize, record_scrollback: bool, blank: TermCell) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let region_len = bottom - top + 1;
        let n = count.min(region_len);
        for _ in 0..n {
            let removed = self.cells.remove(top);
            if record_scrollback && top == 0 && bottom == self.rows - 1 {
                self.push_scrollback(removed);
            }
            self.cells.insert(bottom, vec![blank; self.cols]);
        }
    }

    fn scroll_down(&mut self, count: usize, blank: TermCell) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let region_len = bottom - top + 1;
        let n = count.min(region_len);
        for _ in 0..n {
            self.cells.remove(bottom);
            self.cells.insert(top, vec![blank; self.cols]);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiParam,
    OscString,
    OscEscape,
    DcsIgnore,
    DcsEscape,
}

/// Complete VT100/VT220/Xterm-256color/TrueColor terminal emulator.
#[derive(Debug, Clone)]
pub struct TerminalEmulator {
    primary: ScreenBuffer,
    alternate: ScreenBuffer,
    in_alternate: bool,
    fg: TermColor,
    bg: TermColor,
    attrs: CellAttrs,
    pub cursor_visible: bool,
    pub app_cursor_keys: bool,
    pub bracketed_paste: bool,
    autowrap: bool,
    pub title: Option<String>,
    pub scroll_offset: usize,
    state: ParserState,
    csi_private: Option<u8>,
    csi_params: Vec<u16>,
    csi_current: Option<u16>,
    osc_buf: Vec<u8>,
    utf8_buf: Vec<u8>,
    utf8_expected: usize,
}

impl TerminalEmulator {
    pub fn new(cols: u16, rows: u16) -> Self {
        let c = cols.max(2) as usize;
        let r = rows.max(2) as usize;
        Self {
            primary: ScreenBuffer::new(c, r),
            alternate: ScreenBuffer::new(c, r),
            in_alternate: false,
            fg: TermColor::DefaultFg,
            bg: TermColor::DefaultBg,
            attrs: CellAttrs::default(),
            cursor_visible: true,
            app_cursor_keys: false,
            bracketed_paste: false,
            autowrap: true,
            title: None,
            scroll_offset: 0,
            state: ParserState::Ground,
            csi_private: None,
            csi_params: Vec::new(),
            csi_current: None,
            osc_buf: Vec::new(),
            utf8_buf: Vec::new(),
            utf8_expected: 0,
        }
    }

    pub fn cols(&self) -> u16 {
        self.active().cols as u16
    }

    pub fn rows(&self) -> u16 {
        self.active().rows as u16
    }

    pub fn in_alternate_screen(&self) -> bool {
        self.in_alternate
    }

    pub fn cursor_position(&self) -> (usize, usize) {
        let buf = self.active();
        (buf.cursor_col, buf.cursor_row)
    }

    pub fn scrollback_len(&self) -> usize {
        if self.in_alternate {
            0
        } else {
            self.primary.scrollback.len()
        }
    }

    pub fn scroll_lines(&mut self, delta_up: i32) {
        if self.in_alternate {
            self.scroll_offset = 0;
            return;
        }
        let max = self.primary.scrollback.len();
        if delta_up > 0 {
            self.scroll_offset = (self.scroll_offset + delta_up as usize).min(max);
        } else {
            self.scroll_offset = self
                .scroll_offset
                .saturating_sub(delta_up.unsigned_abs() as usize);
        }
    }

    pub fn clear_screen_and_scrollback(&mut self) {
        let blank = self.blank_cell();
        self.primary.clear_all(blank);
        self.primary.scrollback.clear();
        self.primary.cursor_col = 0;
        self.primary.cursor_row = 0;
        self.alternate.clear_all(blank);
        self.alternate.cursor_col = 0;
        self.alternate.cursor_row = 0;
        self.scroll_offset = 0;
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let c = cols.max(2) as usize;
        let r = rows.max(2) as usize;
        self.primary.resize(c, r);
        self.alternate.resize(c, r);
        self.scroll_offset = self.scroll_offset.min(self.scrollback_len());
    }

    /// Feed raw PTY output bytes into the VT state machine.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    fn active(&self) -> &ScreenBuffer {
        if self.in_alternate {
            &self.alternate
        } else {
            &self.primary
        }
    }

    fn active_mut(&mut self) -> &mut ScreenBuffer {
        if self.in_alternate {
            &mut self.alternate
        } else {
            &mut self.primary
        }
    }

    fn blank_cell(&self) -> TermCell {
        TermCell {
            ch: ' ',
            fg: TermColor::DefaultFg,
            bg: self.bg,
            attrs: CellAttrs::default(),
        }
    }

    fn feed_byte(&mut self, b: u8) {
        if self.state == ParserState::Ground && self.utf8_expected > 0 {
            if (b & 0xC0) == 0x80 {
                self.utf8_buf.push(b);
                if self.utf8_buf.len() == self.utf8_expected {
                    let ch = std::str::from_utf8(&self.utf8_buf)
                        .ok()
                        .and_then(|s| s.chars().next())
                        .unwrap_or('\u{FFFD}');
                    self.utf8_buf.clear();
                    self.utf8_expected = 0;
                    self.put_char(ch);
                }
                return;
            } else {
                // Invalid continuation byte: flush replacement char and reprocess `b`.
                self.utf8_buf.clear();
                self.utf8_expected = 0;
                self.put_char('\u{FFFD}');
            }
        }

        match self.state {
            ParserState::Ground => match b {
                0x1B => self.state = ParserState::Escape,
                0x07 => {} // BEL
                0x08 => self.backspace(),
                0x09 => self.tab(),
                0x0A..=0x0C => self.line_feed(),
                0x0D => self.carriage_return(),
                0x00..=0x1F | 0x7F => {}
                0x20..=0x7E => self.put_char(b as char),
                0xC2..=0xDF => {
                    self.utf8_buf.clear();
                    self.utf8_buf.push(b);
                    self.utf8_expected = 2;
                }
                0xE0..=0xEF => {
                    self.utf8_buf.clear();
                    self.utf8_buf.push(b);
                    self.utf8_expected = 3;
                }
                0xF0..=0xF4 => {
                    self.utf8_buf.clear();
                    self.utf8_buf.push(b);
                    self.utf8_expected = 4;
                }
                _ => self.put_char('\u{FFFD}'),
            },
            ParserState::Escape => match b {
                b'[' => {
                    self.csi_private = None;
                    self.csi_params.clear();
                    self.csi_current = None;
                    self.state = ParserState::CsiParam;
                }
                b']' => {
                    self.osc_buf.clear();
                    self.state = ParserState::OscString;
                }
                b'P' | b'^' | b'_' => {
                    self.state = ParserState::DcsIgnore;
                }
                b'(' | b')' | b'*' | b'+' | b'#' | b' ' => {
                    self.state = ParserState::EscapeIntermediate;
                }
                b'7' => {
                    let buf = self.active_mut();
                    buf.saved_cursor = (buf.cursor_col, buf.cursor_row);
                    self.state = ParserState::Ground;
                }
                b'8' => {
                    let buf = self.active_mut();
                    buf.cursor_col = buf.saved_cursor.0.min(buf.cols - 1);
                    buf.cursor_row = buf.saved_cursor.1.min(buf.rows - 1);
                    buf.pending_wrap = false;
                    self.state = ParserState::Ground;
                }
                b'D' => {
                    self.line_feed();
                    self.state = ParserState::Ground;
                }
                b'E' => {
                    self.carriage_return();
                    self.line_feed();
                    self.state = ParserState::Ground;
                }
                b'M' => {
                    self.reverse_index();
                    self.state = ParserState::Ground;
                }
                b'c' => {
                    let cols = self.cols();
                    let rows = self.rows();
                    *self = Self::new(cols, rows);
                }
                _ => self.state = ParserState::Ground,
            },
            ParserState::EscapeIntermediate => {
                if (0x30..=0x7E).contains(&b) {
                    self.state = ParserState::Ground;
                }
            }
            ParserState::CsiParam => match b {
                b'?' | b'>' | b'<' | b'=' => {
                    if self.csi_params.is_empty() && self.csi_current.is_none() {
                        self.csi_private = Some(b);
                    }
                }
                b'0'..=b'9' => {
                    let digit = (b - b'0') as u16;
                    let cur = self.csi_current.unwrap_or(0);
                    self.csi_current = Some(cur.saturating_mul(10).saturating_add(digit));
                }
                b';' | b':' => {
                    self.csi_params.push(self.csi_current.unwrap_or(0));
                    self.csi_current = None;
                }
                0x20..=0x2F => {
                    // Intermediate bytes (e.g., space in DECSCUSR); ignore safely.
                }
                0x40..=0x7E => {
                    if self.csi_current.is_some() || !self.csi_params.is_empty() {
                        self.csi_params.push(self.csi_current.unwrap_or(0));
                    }
                    self.dispatch_csi(b);
                    self.state = ParserState::Ground;
                }
                0x1B => self.state = ParserState::Escape,
                _ => self.state = ParserState::Ground,
            },
            ParserState::OscString => match b {
                0x07 => {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                }
                0x1B => self.state = ParserState::OscEscape,
                _ => {
                    if self.osc_buf.len() < 512 {
                        self.osc_buf.push(b);
                    }
                }
            },
            ParserState::OscEscape => {
                if b == b'\\' {
                    self.finish_osc();
                }
                self.state = ParserState::Ground;
            }
            ParserState::DcsIgnore => {
                if b == 0x1B {
                    self.state = ParserState::DcsEscape;
                } else if b == 0x07 {
                    self.state = ParserState::Ground;
                }
            }
            ParserState::DcsEscape => {
                if b == b'\\' {
                    self.state = ParserState::Ground;
                } else {
                    self.state = ParserState::DcsIgnore;
                }
            }
        }
    }

    fn finish_osc(&mut self) {
        if let Ok(text) = std::str::from_utf8(&self.osc_buf) {
            if let Some((code, value)) = text.split_once(';') {
                if matches!(code, "0" | "2") {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        self.title = Some(trimmed.to_string());
                    }
                }
            }
        }
        self.osc_buf.clear();
    }

    fn put_char(&mut self, ch: char) {
        let blank = self.blank_cell();
        let record_scrollback = !self.in_alternate;
        let cell = TermCell {
            ch,
            fg: self.fg,
            bg: self.bg,
            attrs: self.attrs,
        };
        let autowrap = self.autowrap;
        let buf = self.active_mut();
        if buf.pending_wrap {
            if autowrap {
                buf.cursor_col = 0;
                if buf.cursor_row == buf.scroll_bottom {
                    buf.scroll_up(1, record_scrollback, blank);
                } else if buf.cursor_row + 1 < buf.rows {
                    buf.cursor_row += 1;
                }
            }
            buf.pending_wrap = false;
        }
        let col = buf.cursor_col.min(buf.cols - 1);
        let row = buf.cursor_row.min(buf.rows - 1);
        buf.cells[row][col] = cell;
        if col + 1 >= buf.cols {
            buf.pending_wrap = true;
        } else {
            buf.cursor_col = col + 1;
        }
    }

    fn backspace(&mut self) {
        let buf = self.active_mut();
        buf.pending_wrap = false;
        buf.cursor_col = buf.cursor_col.saturating_sub(1);
    }

    fn carriage_return(&mut self) {
        let buf = self.active_mut();
        buf.pending_wrap = false;
        buf.cursor_col = 0;
    }

    fn tab(&mut self) {
        let buf = self.active_mut();
        buf.pending_wrap = false;
        let next = ((buf.cursor_col / 8) + 1) * 8;
        buf.cursor_col = next.min(buf.cols - 1);
    }

    fn line_feed(&mut self) {
        let blank = self.blank_cell();
        let record_scrollback = !self.in_alternate;
        let buf = self.active_mut();
        buf.pending_wrap = false;
        if buf.cursor_row == buf.scroll_bottom {
            buf.scroll_up(1, record_scrollback, blank);
        } else if buf.cursor_row + 1 < buf.rows {
            buf.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        let blank = self.blank_cell();
        let buf = self.active_mut();
        buf.pending_wrap = false;
        if buf.cursor_row == buf.scroll_top {
            buf.scroll_down(1, blank);
        } else {
            buf.cursor_row = buf.cursor_row.saturating_sub(1);
        }
    }

    fn param(&self, idx: usize, default: usize) -> usize {
        match self.csi_params.get(idx).copied() {
            Some(0) | None => default,
            Some(v) => v as usize,
        }
    }

    fn param_zero(&self, idx: usize) -> usize {
        self.csi_params.get(idx).copied().unwrap_or(0) as usize
    }

    fn dispatch_csi(&mut self, final_byte: u8) {
        if self.csi_private == Some(b'?') {
            self.dispatch_dec_private(final_byte);
            return;
        }
        if self.csi_private.is_some() {
            return;
        }

        let blank = self.blank_cell();
        match final_byte {
            b'A' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_row = buf.cursor_row.saturating_sub(n).max(buf.scroll_top);
            }
            b'B' | b'e' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_row = (buf.cursor_row + n).min(buf.scroll_bottom);
            }
            b'C' | b'a' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_col = (buf.cursor_col + n).min(buf.cols - 1);
            }
            b'D' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_col = buf.cursor_col.saturating_sub(n);
            }
            b'E' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_col = 0;
                buf.cursor_row = (buf.cursor_row + n).min(buf.rows - 1);
            }
            b'F' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_col = 0;
                buf.cursor_row = buf.cursor_row.saturating_sub(n);
            }
            b'G' | b'`' => {
                let col = self.param(0, 1).saturating_sub(1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_col = col.min(buf.cols - 1);
            }
            b'd' => {
                let row = self.param(0, 1).saturating_sub(1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_row = row.min(buf.rows - 1);
            }
            b'H' | b'f' => {
                let row = self.param(0, 1).saturating_sub(1);
                let col = self.param(1, 1).saturating_sub(1);
                let buf = self.active_mut();
                buf.pending_wrap = false;
                buf.cursor_row = row.min(buf.rows - 1);
                buf.cursor_col = col.min(buf.cols - 1);
            }
            b'J' => {
                let mode = self.param_zero(0);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                let c = buf.cursor_col;
                match mode {
                    0 => {
                        for cell in &mut buf.cells[r][c..] {
                            *cell = blank;
                        }
                        for row in &mut buf.cells[(r + 1)..] {
                            row.fill(blank);
                        }
                    }
                    1 => {
                        for row in &mut buf.cells[..r] {
                            row.fill(blank);
                        }
                        let end = (c + 1).min(buf.cols);
                        for cell in &mut buf.cells[r][..end] {
                            *cell = blank;
                        }
                    }
                    2 => buf.clear_all(blank),
                    3 => {
                        buf.clear_all(blank);
                        buf.scrollback.clear();
                    }
                    _ => {}
                }
            }
            b'K' => {
                let mode = self.param_zero(0);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                let c = buf.cursor_col;
                match mode {
                    0 => buf.cells[r][c..].fill(blank),
                    1 => {
                        let end = (c + 1).min(buf.cols);
                        buf.cells[r][..end].fill(blank);
                    }
                    2 => buf.cells[r].fill(blank),
                    _ => {}
                }
            }
            b'X' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                let c = buf.cursor_col;
                let end = (c + n).min(buf.cols);
                buf.cells[r][c..end].fill(blank);
            }
            b'@' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                let c = buf.cursor_col;
                let count = n.min(buf.cols - c);
                for _ in 0..count {
                    buf.cells[r].pop();
                    buf.cells[r].insert(c, blank);
                }
            }
            b'P' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                let c = buf.cursor_col;
                let count = n.min(buf.cols - c);
                for _ in 0..count {
                    buf.cells[r].remove(c);
                    buf.cells[r].push(blank);
                }
            }
            b'L' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                if r >= buf.scroll_top && r <= buf.scroll_bottom {
                    let count = n.min(buf.scroll_bottom - r + 1);
                    for _ in 0..count {
                        buf.cells.remove(buf.scroll_bottom);
                        buf.cells.insert(r, vec![blank; buf.cols]);
                    }
                }
            }
            b'M' => {
                let n = self.param(0, 1);
                let buf = self.active_mut();
                let r = buf.cursor_row;
                if r >= buf.scroll_top && r <= buf.scroll_bottom {
                    let count = n.min(buf.scroll_bottom - r + 1);
                    for _ in 0..count {
                        buf.cells.remove(r);
                        buf.cells.insert(buf.scroll_bottom, vec![blank; buf.cols]);
                    }
                }
            }
            b'S' => {
                let n = self.param(0, 1);
                let record_scrollback = !self.in_alternate;
                self.active_mut().scroll_up(n, record_scrollback, blank);
            }
            b'T' => {
                let n = self.param(0, 1);
                self.active_mut().scroll_down(n, blank);
            }
            b'r' => {
                let rows = self.active().rows;
                let top = self.param(0, 1).saturating_sub(1);
                let bottom = self.param(1, rows).saturating_sub(1).min(rows - 1);
                if top < bottom {
                    let buf = self.active_mut();
                    buf.scroll_top = top;
                    buf.scroll_bottom = bottom;
                    buf.cursor_col = 0;
                    buf.cursor_row = 0;
                    buf.pending_wrap = false;
                }
            }
            b's' => {
                let buf = self.active_mut();
                buf.saved_cursor = (buf.cursor_col, buf.cursor_row);
            }
            b'u' => {
                let buf = self.active_mut();
                buf.cursor_col = buf.saved_cursor.0.min(buf.cols - 1);
                buf.cursor_row = buf.saved_cursor.1.min(buf.rows - 1);
                buf.pending_wrap = false;
            }
            b'm' => self.dispatch_sgr(),
            _ => {}
        }
    }

    fn dispatch_dec_private(&mut self, final_byte: u8) {
        let enable = match final_byte {
            b'h' => true,
            b'l' => false,
            _ => return,
        };
        let params = self.csi_params.clone();
        for mode in params {
            match mode {
                1 => self.app_cursor_keys = enable,
                7 => self.autowrap = enable,
                25 => self.cursor_visible = enable,
                47 | 1047 | 1049 => {
                    if enable && !self.in_alternate {
                        if mode == 1049 {
                            self.primary.saved_cursor =
                                (self.primary.cursor_col, self.primary.cursor_row);
                        }
                        self.in_alternate = true;
                        self.scroll_offset = 0;
                        let blank = self.blank_cell();
                        self.alternate.clear_all(blank);
                        self.alternate.cursor_col = 0;
                        self.alternate.cursor_row = 0;
                        self.alternate.scroll_top = 0;
                        self.alternate.scroll_bottom = self.alternate.rows - 1;
                    } else if !enable && self.in_alternate {
                        self.in_alternate = false;
                        if mode == 1049 {
                            self.primary.cursor_col =
                                self.primary.saved_cursor.0.min(self.primary.cols - 1);
                            self.primary.cursor_row =
                                self.primary.saved_cursor.1.min(self.primary.rows - 1);
                            self.primary.pending_wrap = false;
                        }
                    }
                }
                2004 => self.bracketed_paste = enable,
                _ => {}
            }
        }
    }

    fn dispatch_sgr(&mut self) {
        if self.csi_params.is_empty() {
            self.reset_sgr();
            return;
        }
        let params = self.csi_params.clone();
        let mut i = 0;
        while i < params.len() {
            match params[i] {
                0 => self.reset_sgr(),
                1 => self.attrs.bold = true,
                2 => self.attrs.dim = true,
                3 => self.attrs.italic = true,
                4 => self.attrs.underline = true,
                7 => self.attrs.inverse = true,
                8 => self.attrs.invisible = true,
                21 | 22 => {
                    self.attrs.bold = false;
                    self.attrs.dim = false;
                }
                23 => self.attrs.italic = false,
                24 => self.attrs.underline = false,
                27 => self.attrs.inverse = false,
                28 => self.attrs.invisible = false,
                30..=37 => self.fg = TermColor::Indexed((params[i] - 30) as u8),
                38 => {
                    if let Some((color, consumed)) = parse_extended_color(&params[i + 1..]) {
                        self.fg = color;
                        i += consumed;
                    }
                }
                39 => self.fg = TermColor::DefaultFg,
                40..=47 => self.bg = TermColor::Indexed((params[i] - 40) as u8),
                48 => {
                    if let Some((color, consumed)) = parse_extended_color(&params[i + 1..]) {
                        self.bg = color;
                        i += consumed;
                    }
                }
                49 => self.bg = TermColor::DefaultBg,
                90..=97 => self.fg = TermColor::Indexed((params[i] - 90 + 8) as u8),
                100..=107 => self.bg = TermColor::Indexed((params[i] - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    fn reset_sgr(&mut self) {
        self.fg = TermColor::DefaultFg;
        self.bg = TermColor::DefaultBg;
        self.attrs = CellAttrs::default();
    }

    /// Snapshot the currently visible viewport rows into run-merged `rune::text::Span` rows.
    pub fn visible_rows(&self, dark: bool) -> Vec<RenderedTerminalRow> {
        let buf = self.active();
        let scroll = if self.in_alternate {
            0
        } else {
            self.scroll_offset.min(buf.scrollback.len())
        };
        let total_sb = if self.in_alternate {
            0
        } else {
            buf.scrollback.len()
        };
        let start_global = total_sb.saturating_sub(scroll);
        let mut out = Vec::with_capacity(buf.rows);

        for view_row in 0..buf.rows {
            let global_idx = start_global + view_row;
            let row_cells: &[TermCell] = if global_idx < total_sb {
                &buf.scrollback[global_idx]
            } else {
                let screen_row = global_idx - total_sb;
                if screen_row < buf.cells.len() {
                    &buf.cells[screen_row]
                } else {
                    continue;
                }
            };

            let cursor_col = if scroll == 0 && self.cursor_visible && view_row == buf.cursor_row {
                Some(buf.cursor_col.min(buf.cols.saturating_sub(1)))
            } else {
                None
            };

            out.push(render_row_spans(row_cells, cursor_col, dark));
        }
        out
    }

    /// Plain-text dump of the currently visible screen (useful for tests & copy-all).
    pub fn visible_plain_text(&self) -> String {
        let buf = self.active();
        buf.cells
            .iter()
            .map(|row| {
                let s: String = row.iter().map(|c| c.ch).collect();
                s.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn parse_extended_color(rest: &[u16]) -> Option<(TermColor, usize)> {
    match rest.first().copied()? {
        5 => {
            let idx = *rest.get(1)?;
            Some((TermColor::Indexed(idx.min(255) as u8), 2))
        }
        2 => {
            let r = (*rest.get(1)?).min(255) as u8;
            let g = (*rest.get(2)?).min(255) as u8;
            let b = (*rest.get(3)?).min(255) as u8;
            Some((TermColor::Rgb(r, g, b), 4))
        }
        _ => None,
    }
}

fn render_row_spans(
    cells: &[TermCell],
    cursor_col: Option<usize>,
    dark: bool,
) -> RenderedTerminalRow {
    // Trim trailing completely default blank cells while still covering cursor column.
    let mut last_interesting = 0usize;
    for (idx, cell) in cells.iter().enumerate() {
        let styled = cell.bg != TermColor::DefaultBg || cell.attrs.inverse || cell.attrs.underline;
        if cell.ch != ' ' || styled || cursor_col == Some(idx) {
            last_interesting = idx + 1;
        }
    }
    if let Some(cc) = cursor_col {
        last_interesting = last_interesting.max((cc + 1).min(cells.len()));
    }

    if last_interesting == 0 {
        return RenderedTerminalRow {
            text: " ".to_string(),
            spans: Vec::new(),
            cursor: None,
        };
    }

    let slice = &cells[..last_interesting];
    let mut text = String::with_capacity(slice.len());
    let mut spans: Vec<Span> = Vec::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct StyleKey {
        fg: TermColor,
        bg: TermColor,
        bold: bool,
        dim: bool,
        italic: bool,
        underline: bool,
        is_cursor: bool,
    }

    let mut run_start = 0usize;
    let mut run_style: Option<StyleKey> = None;

    let push_run = |spans: &mut Vec<Span>, start: usize, end: usize, style: StyleKey| {
        if start >= end {
            return;
        }
        let default_style = !style.is_cursor
            && style.fg == TermColor::DefaultFg
            && style.bg == TermColor::DefaultBg
            && !style.bold
            && !style.dim
            && !style.italic
            && !style.underline;
        if default_style {
            return;
        }

        let mut span = Span::new(start, end).mono();
        if style.is_cursor {
            let cursor_bg = if dark {
                srgb_f32(0.616, 0.451, 1.0) // Mitsuro Pulse violet cursor
            } else {
                srgb_f32(0.459, 0.345, 0.659)
            };
            let cursor_fg = srgb_f32(0.98, 0.975, 0.99);
            span = span.color(cursor_fg).bg(cursor_bg, 0.5);
        } else {
            let mut fg = resolve_term_color(style.fg, false, dark);
            if style.dim {
                fg = fg.alpha(0.62);
            }
            if style.fg != TermColor::DefaultFg || style.dim {
                span = span.color(fg);
            }
            if style.bg != TermColor::DefaultBg {
                span = span.bg(resolve_term_color(style.bg, true, dark), 0.5);
            }
            if style.bold {
                span = span.bold();
            }
            if style.italic {
                span = span.italic();
            }
            if style.underline {
                span = span.underline(fg);
            }
        }
        spans.push(span);
    };

    let mut rendered_cursor = None;

    for (idx, cell) in slice.iter().enumerate() {
        let is_cursor = cursor_col == Some(idx);
        let ch = if cell.attrs.invisible { ' ' } else { cell.ch };
        if is_cursor {
            rendered_cursor = Some(RenderedCursor { col: idx, ch });
        }
        let (eff_fg, eff_bg) = if cell.attrs.inverse {
            (
                if cell.bg == TermColor::DefaultBg {
                    TermColor::DefaultBg
                } else {
                    cell.bg
                },
                if cell.fg == TermColor::DefaultFg {
                    TermColor::DefaultFg
                } else {
                    cell.fg
                },
            )
        } else {
            (cell.fg, cell.bg)
        };
        let key = StyleKey {
            fg: eff_fg,
            bg: eff_bg,
            bold: cell.attrs.bold,
            dim: cell.attrs.dim,
            italic: cell.attrs.italic,
            underline: cell.attrs.underline,
            is_cursor,
        };
        let byte_pos = text.len();
        match run_style {
            Some(prev) if prev == key => {}
            Some(prev) => {
                push_run(&mut spans, run_start, byte_pos, prev);
                run_start = byte_pos;
                run_style = Some(key);
            }
            None => {
                run_start = byte_pos;
                run_style = Some(key);
            }
        }
        text.push(ch);
    }

    if let Some(prev) = run_style {
        push_run(&mut spans, run_start, text.len(), prev);
    }

    RenderedTerminalRow {
        text,
        spans,
        cursor: rendered_cursor,
    }
}

/// Encode a Rune `KeyEvent` into authentic xterm/VT PTY input bytes.
pub fn key_event_to_pty_bytes(ev: &KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let mod_code = xterm_modifier_code(ev.mods.shift, ev.mods.alt, ev.mods.ctrl);

    match &ev.key {
        Key::Enter => Some(if ev.mods.alt {
            b"\x1b\r".to_vec()
        } else {
            b"\r".to_vec()
        }),
        Key::Backspace => Some(if ev.mods.alt {
            b"\x1b\x7f".to_vec()
        } else if ev.mods.ctrl {
            b"\x08".to_vec()
        } else {
            b"\x7f".to_vec()
        }),
        Key::Tab => Some(if ev.mods.shift {
            b"\x1b[Z".to_vec()
        } else {
            b"\t".to_vec()
        }),
        Key::Escape => Some(b"\x1b".to_vec()),
        Key::Up => Some(encode_cursor_key(b'A', app_cursor, mod_code)),
        Key::Down => Some(encode_cursor_key(b'B', app_cursor, mod_code)),
        Key::Right => Some(encode_cursor_key(b'C', app_cursor, mod_code)),
        Key::Left => Some(encode_cursor_key(b'D', app_cursor, mod_code)),
        Key::Home => Some(encode_cursor_key(b'H', app_cursor, mod_code)),
        Key::End => Some(encode_cursor_key(b'F', app_cursor, mod_code)),
        Key::Insert => Some(encode_tilde_key(2, mod_code)),
        Key::Delete => Some(encode_tilde_key(3, mod_code)),
        Key::PageUp => Some(encode_tilde_key(5, mod_code)),
        Key::PageDown => Some(encode_tilde_key(6, mod_code)),
        Key::Function(n) => encode_function_key(*n, mod_code),
        Key::Command(ch) => {
            // On Linux/Windows `Ctrl+key` arrives as `Key::Command(ch)` with `mods.ctrl == true`.
            if !ev.mods.ctrl {
                return None;
            }
            ctrl_char_to_bytes(*ch, ev.mods.alt)
        }
        Key::Text(s) => {
            if s.is_empty() {
                return None;
            }
            if ev.mods.ctrl && s.len() == 1 {
                let ch = s.chars().next()?;
                return ctrl_char_to_bytes(ch, ev.mods.alt);
            }
            if ev.mods.alt {
                let mut out = Vec::with_capacity(s.len() + 1);
                out.push(0x1B);
                out.extend_from_slice(s.as_bytes());
                Some(out)
            } else {
                Some(s.as_bytes().to_vec())
            }
        }
        _ => None,
    }
}

/// Encode pasted clipboard text respecting DECSET 2004 bracketed paste mode.
pub fn paste_to_pty_bytes(text: &str, bracketed_paste: bool) -> Vec<u8> {
    if bracketed_paste {
        let mut out = Vec::with_capacity(text.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.as_bytes().to_vec()
    }
}

fn xterm_modifier_code(shift: bool, alt: bool, ctrl: bool) -> Option<u8> {
    let mut code = 1u8;
    if shift {
        code += 1;
    }
    if alt {
        code += 2;
    }
    if ctrl {
        code += 4;
    }
    (code > 1).then_some(code)
}

fn encode_cursor_key(letter: u8, app_cursor: bool, mod_code: Option<u8>) -> Vec<u8> {
    if let Some(m) = mod_code {
        format!("\x1b[1;{m}{}", letter as char).into_bytes()
    } else if app_cursor {
        vec![0x1B, b'O', letter]
    } else {
        vec![0x1B, b'[', letter]
    }
}

fn encode_tilde_key(num: u8, mod_code: Option<u8>) -> Vec<u8> {
    if let Some(m) = mod_code {
        format!("\x1b[{num};{m}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

fn encode_function_key(n: u8, mod_code: Option<u8>) -> Option<Vec<u8>> {
    match n {
        1 => Some(match mod_code {
            Some(m) => format!("\x1b[1;{m}P").into_bytes(),
            None => b"\x1bOP".to_vec(),
        }),
        2 => Some(match mod_code {
            Some(m) => format!("\x1b[1;{m}Q").into_bytes(),
            None => b"\x1bOQ".to_vec(),
        }),
        3 => Some(match mod_code {
            Some(m) => format!("\x1b[1;{m}R").into_bytes(),
            None => b"\x1bOR".to_vec(),
        }),
        4 => Some(match mod_code {
            Some(m) => format!("\x1b[1;{m}S").into_bytes(),
            None => b"\x1bOS".to_vec(),
        }),
        5 => Some(encode_tilde_key(15, mod_code)),
        6 => Some(encode_tilde_key(17, mod_code)),
        7 => Some(encode_tilde_key(18, mod_code)),
        8 => Some(encode_tilde_key(19, mod_code)),
        9 => Some(encode_tilde_key(20, mod_code)),
        10 => Some(encode_tilde_key(21, mod_code)),
        11 => Some(encode_tilde_key(23, mod_code)),
        12 => Some(encode_tilde_key(24, mod_code)),
        _ => None,
    }
}

fn ctrl_char_to_bytes(ch: char, alt: bool) -> Option<Vec<u8>> {
    let lower = ch.to_ascii_lowercase();
    let byte = match lower {
        'a'..='z' => (lower as u8) - b'a' + 1,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1B,
        '\\' | '4' => 0x1C,
        ']' | '5' => 0x1D,
        '^' | '6' => 0x1E,
        '_' | '7' | '/' => 0x1F,
        _ => return None,
    };
    Some(if alt { vec![0x1B, byte] } else { vec![byte] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    #[test]
    fn emulator_parses_truecolor_sgr_and_osc_title() {
        let mut emu = TerminalEmulator::new(40, 6);
        emu.feed(b"\x1b]2;zsh - Mitsuro\x07\x1b[1;38;2;184;154;97mhello\x1b[0m world\r\n");
        assert_eq!(emu.title.as_deref(), Some("zsh - Mitsuro"));
        let rows = emu.visible_rows(true);
        assert_eq!(rows[0].text, "hello world");
        assert!(!rows[0].spans.is_empty());
        assert_eq!(emu.cursor_position(), (0, 1));
    }

    #[test]
    fn emulator_handles_alternate_screen_and_restores_primary() {
        let mut emu = TerminalEmulator::new(20, 4);
        emu.feed(b"main shell prompt");
        emu.feed(b"\x1b[?1049h\x1b[2J\x1b[Hvim buffer");
        assert!(emu.in_alternate_screen());
        assert!(emu.visible_plain_text().starts_with("vim buffer"));
        emu.feed(b"\x1b[?1049l");
        assert!(!emu.in_alternate_screen());
        assert!(emu.visible_plain_text().starts_with("main shell prompt"));
    }

    #[test]
    fn emulator_scroll_regions_preserve_fixed_headers() {
        let mut emu = TerminalEmulator::new(20, 4);
        emu.feed(b"HEADER\r\nline1\r\nline2\r\nline3");
        emu.feed(b"\x1b[2;4r\x1b[4;1H\nline4");
        let lines: Vec<String> = emu
            .visible_plain_text()
            .lines()
            .map(ToOwned::to_owned)
            .collect();
        assert_eq!(lines[0], "HEADER");
        assert_eq!(lines[1], "line2");
        assert_eq!(lines[2], "line3");
        assert_eq!(lines[3], "line4");
    }

    #[test]
    fn key_encoder_maps_ctrl_c_and_application_arrows() {
        let ctrl_c = KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                ctrl: true,
                cmd: true,
                ..Mods::default()
            },
        };
        assert_eq!(key_event_to_pty_bytes(&ctrl_c, false), Some(vec![0x03]));

        let up = KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        };
        assert_eq!(key_event_to_pty_bytes(&up, false), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_event_to_pty_bytes(&up, true), Some(b"\x1bOA".to_vec()));
    }
}
