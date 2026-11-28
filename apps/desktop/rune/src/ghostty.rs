//! Native-speed `libghostty-vt` terminal emulation engine via `wasmtime` Cranelift JIT.
//!
//! Embeds the MIT-licensed official `libghostty-vt` WebAssembly module (`assets/ghostty-vt.wasm`),
//! compiling it once per process into native machine code. Every terminal tab owns an isolated
//! `GhosttyVtTerminal` instance supporting TrueColor/256-color SGR, alternate screen buffers
//! (`vim`, `htop`, `less`, `mitsuro` TUI), scrollback history, grapheme clusters, DEC modes
//! (DECCKM, bracketed paste, synchronized output), and live VT query responses back to the PTY.

use std::sync::OnceLock;

use anyhow::{anyhow, Context, Result};
use mitsuro_ui::{
    ghostty_palette_rgb, render_ghostty_row_spans, GhosttyCell, TerminalViewportSnapshot,
};
use wasmtime::{Caller, Config, Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

static GHOSTTY_VT_WASM: &[u8] = include_bytes!("../assets/ghostty-vt.wasm");

const GHOSTTY_CONFIG_BYTES: u32 = 80;
const GHOSTTY_CELL_BYTES: usize = 16;

struct CompiledGhostty {
    engine: Engine,
    module: Module,
}

static COMPILED: OnceLock<std::result::Result<CompiledGhostty, String>> = OnceLock::new();

/// Pre-compile `ghostty-vt.wasm` with Cranelift on a background thread at app startup
/// so opening the first Terminal tab instantiates in under 1 ms.
pub fn prewarm() {
    let _ = compiled_module();
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn ghostty_aot_cache_path() -> Option<std::path::PathBuf> {
    let mut dir = dirs::cache_dir()?;
    dir.push("mitsuro");
    dir.push(format!(
        "ghostty-vt-wt29-{}-{}-{:016x}.cwasm",
        std::env::consts::OS,
        std::env::consts::ARCH,
        fnv1a_64(GHOSTTY_VT_WASM),
    ));
    Some(dir)
}

fn compiled_module() -> Result<&'static CompiledGhostty> {
    let res = COMPILED.get_or_init(|| {
        let mut cfg = Config::new();
        cfg.cranelift_opt_level(wasmtime::OptLevel::Speed);
        let engine = Engine::new(&cfg).map_err(|e| format!("wasmtime engine init: {e}"))?;
        let cache_path = ghostty_aot_cache_path();

        if let Some(ref path) = cache_path {
            if let Ok(bytes) = std::fs::read(path) {
                // SAFETY: Cache artifact is atomically written by this exact wasmtime version and
                // keyed by OS, architecture, and a 64-bit hash of the embedded WASM bytes.
                // Wasmtime also validates its internal engine/ISA header during deserialization.
                if let Ok(module) = unsafe { Module::deserialize(&engine, &bytes) } {
                    return Ok(CompiledGhostty { engine, module });
                }
            }
        }

        let module = Module::from_binary(&engine, GHOSTTY_VT_WASM)
            .map_err(|e| format!("compile libghostty-vt wasm: {e}"))?;

        if let Some(path) = cache_path {
            if let Ok(serialized) = module.serialize() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let tmp = path.with_extension(format!("cwasm.{}.tmp", std::process::id()));
                if std::fs::write(&tmp, &serialized).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
        }

        Ok(CompiledGhostty { engine, module })
    });
    res.as_ref().map_err(|e| anyhow!("{e}"))
}

/// Live `libghostty-vt` terminal state for one desktop terminal tab.
pub struct GhosttyVtTerminal {
    store: Store<()>,
    memory: Memory,
    handle: i32,
    cols: u16,
    rows: u16,
    dark: bool,
    scroll_offset: usize,
    render_rev: u64,
    title: Option<String>,
    osc_state: OscScanState,
    osc_buf: Vec<u8>,
    viewport_ptr: i32,
    viewport_cap: i32,

    // Cached typed exports
    fn_alloc_u8_array: TypedFunc<i32, i32>,
    fn_free_u8_array: TypedFunc<(i32, i32), ()>,
    fn_terminal_free: TypedFunc<i32, ()>,
    fn_terminal_resize: TypedFunc<(i32, i32, i32), ()>,
    fn_terminal_write: TypedFunc<(i32, i32, i32), ()>,
    fn_render_update: TypedFunc<i32, i32>,
    fn_cursor_x: TypedFunc<i32, i32>,
    fn_cursor_y: TypedFunc<i32, i32>,
    fn_cursor_visible: TypedFunc<i32, i32>,
    fn_get_viewport: TypedFunc<(i32, i32, i32), i32>,
    fn_is_alt_screen: TypedFunc<i32, i32>,
    fn_get_mode: TypedFunc<(i32, i32, i32), i32>,
    fn_scrollback_len: TypedFunc<i32, i32>,
    fn_scrollback_line: TypedFunc<(i32, i32, i32, i32), i32>,
    fn_has_response: TypedFunc<i32, i32>,
    fn_read_response: TypedFunc<(i32, i32, i32), i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OscScanState {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

impl GhosttyVtTerminal {
    pub fn new(cols: u16, rows: u16, dark: bool) -> Result<Self> {
        let cols = cols.max(2);
        let rows = rows.max(2);
        let compiled = compiled_module()?;
        let mut store = Store::new(&compiled.engine, ());
        let mut linker = Linker::new(&compiled.engine);
        linker.func_wrap(
            "env",
            "log",
            |_caller: Caller<'_, ()>, _ptr: i32, _len: i32| {},
        )?;
        let instance: Instance = linker.instantiate(&mut store, &compiled.module)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| anyhow!("libghostty-vt wasm missing linear memory"))?;

        let fn_alloc_u8_array =
            instance.get_typed_func::<i32, i32>(&mut store, "ghostty_wasm_alloc_u8_array")?;
        let fn_free_u8_array =
            instance.get_typed_func::<(i32, i32), ()>(&mut store, "ghostty_wasm_free_u8_array")?;
        let fn_new_cfg = instance.get_typed_func::<(i32, i32, i32), i32>(
            &mut store,
            "ghostty_terminal_new_with_config",
        )?;
        let fn_terminal_free =
            instance.get_typed_func::<i32, ()>(&mut store, "ghostty_terminal_free")?;
        let fn_terminal_resize = instance
            .get_typed_func::<(i32, i32, i32), ()>(&mut store, "ghostty_terminal_resize")?;
        let fn_terminal_write =
            instance.get_typed_func::<(i32, i32, i32), ()>(&mut store, "ghostty_terminal_write")?;
        let fn_render_update =
            instance.get_typed_func::<i32, i32>(&mut store, "ghostty_render_state_update")?;
        let fn_cursor_x =
            instance.get_typed_func::<i32, i32>(&mut store, "ghostty_render_state_get_cursor_x")?;
        let fn_cursor_y =
            instance.get_typed_func::<i32, i32>(&mut store, "ghostty_render_state_get_cursor_y")?;
        let fn_cursor_visible = instance
            .get_typed_func::<i32, i32>(&mut store, "ghostty_render_state_get_cursor_visible")?;
        let fn_get_viewport = instance.get_typed_func::<(i32, i32, i32), i32>(
            &mut store,
            "ghostty_render_state_get_viewport",
        )?;
        let fn_is_alt_screen = instance
            .get_typed_func::<i32, i32>(&mut store, "ghostty_terminal_is_alternate_screen")?;
        let fn_get_mode = instance
            .get_typed_func::<(i32, i32, i32), i32>(&mut store, "ghostty_terminal_get_mode")?;
        let fn_scrollback_len = instance
            .get_typed_func::<i32, i32>(&mut store, "ghostty_terminal_get_scrollback_length")?;
        let fn_scrollback_line = instance.get_typed_func::<(i32, i32, i32, i32), i32>(
            &mut store,
            "ghostty_terminal_get_scrollback_line",
        )?;
        let fn_has_response =
            instance.get_typed_func::<i32, i32>(&mut store, "ghostty_terminal_has_response")?;
        let fn_read_response = instance
            .get_typed_func::<(i32, i32, i32), i32>(&mut store, "ghostty_terminal_read_response")?;

        // Write 80-byte GhosttyConfig (scrollback_limit, fg, bg, cursor, 16-color palette).
        let cfg_ptr = fn_alloc_u8_array.call(&mut store, GHOSTTY_CONFIG_BYTES as i32)?;
        if cfg_ptr == 0 {
            return Err(anyhow!("libghostty-vt failed to allocate config buffer"));
        }
        let (fg, bg, cursor, palette) = ghostty_palette_rgb(dark);
        let mut cfg_bytes = [0u8; GHOSTTY_CONFIG_BYTES as usize];
        cfg_bytes[0..4].copy_from_slice(&5_000u32.to_le_bytes());
        cfg_bytes[4..8].copy_from_slice(&rgb_u32(fg).to_le_bytes());
        cfg_bytes[8..12].copy_from_slice(&rgb_u32(bg).to_le_bytes());
        cfg_bytes[12..16].copy_from_slice(&rgb_u32(cursor).to_le_bytes());
        for (i, color) in palette.iter().enumerate() {
            let off = 16 + i * 4;
            cfg_bytes[off..off + 4].copy_from_slice(&rgb_u32(*color).to_le_bytes());
        }
        memory.write(&mut store, cfg_ptr as usize, &cfg_bytes)?;
        let handle = fn_new_cfg.call(&mut store, (cols as i32, rows as i32, cfg_ptr))?;
        let _ = fn_free_u8_array.call(&mut store, (cfg_ptr, GHOSTTY_CONFIG_BYTES as i32));
        if handle == 0 {
            return Err(anyhow!(
                "ghostty_terminal_new_with_config returned null handle"
            ));
        }

        Ok(Self {
            store,
            memory,
            handle,
            cols,
            rows,
            dark,
            scroll_offset: 0,
            render_rev: 0,
            title: None,
            osc_state: OscScanState::Ground,
            osc_buf: Vec::new(),
            viewport_ptr: 0,
            viewport_cap: 0,
            fn_alloc_u8_array,
            fn_free_u8_array,
            fn_terminal_free,
            fn_terminal_resize,
            fn_terminal_write,
            fn_render_update,
            fn_cursor_x,
            fn_cursor_y,
            fn_cursor_visible,
            fn_get_viewport,
            fn_is_alt_screen,
            fn_get_mode,
            fn_scrollback_len,
            fn_scrollback_line,
            fn_has_response,
            fn_read_response,
        })
    }

    /// Feed raw PTY output bytes into `libghostty-vt` and return any query response bytes
    /// (e.g., DSR/DA replies) that should be written back to the PTY.
    pub fn write(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        self.scan_osc_titles(data);

        let len = data.len() as i32;
        let ptr = self.fn_alloc_u8_array.call(&mut self.store, len)?;
        if ptr == 0 {
            return Err(anyhow!("libghostty-vt alloc failed for {len} bytes"));
        }
        self.memory
            .write(&mut self.store, ptr as usize, data)
            .context("write PTY bytes into libghostty-vt memory")?;
        let write_res = self
            .fn_terminal_write
            .call(&mut self.store, (self.handle, ptr, len));
        let _ = self.fn_free_u8_array.call(&mut self.store, (ptr, len));
        write_res?;

        // Drain any VT query responses generated by libghostty-vt.
        let mut responses = Vec::new();
        while self.fn_has_response.call(&mut self.store, self.handle)? != 0 {
            let cap = 256i32;
            let rptr = self.fn_alloc_u8_array.call(&mut self.store, cap)?;
            if rptr == 0 {
                break;
            }
            let n = self
                .fn_read_response
                .call(&mut self.store, (self.handle, rptr, cap))
                .unwrap_or(-1);
            if n > 0 {
                let mut buf = vec![0u8; n as usize];
                if self
                    .memory
                    .read(&self.store, rptr as usize, &mut buf)
                    .is_ok()
                {
                    responses.extend_from_slice(&buf);
                }
            }
            let _ = self.fn_free_u8_array.call(&mut self.store, (rptr, cap));
            if n <= 0 {
                break;
            }
        }
        Ok(responses)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        let cols = cols.max(2);
        let rows = rows.max(2);
        if cols == self.cols && rows == self.rows {
            return Ok(());
        }
        self.cols = cols;
        self.rows = rows;
        self.fn_terminal_resize
            .call(&mut self.store, (self.handle, cols as i32, rows as i32))?;
        Ok(())
    }

    pub fn scroll(&mut self, delta_up: i32) {
        let alt = self
            .fn_is_alt_screen
            .call(&mut self.store, self.handle)
            .unwrap_or(0)
            != 0;
        if alt {
            self.scroll_offset = 0;
            return;
        }
        let max_sb = self
            .fn_scrollback_len
            .call(&mut self.store, self.handle)
            .unwrap_or(0)
            .max(0) as usize;
        if delta_up > 0 {
            self.scroll_offset = (self.scroll_offset + delta_up as usize).min(max_sb);
        } else {
            self.scroll_offset = self
                .scroll_offset
                .saturating_sub(delta_up.unsigned_abs() as usize);
        }
    }

    pub fn clear(&mut self) -> Result<()> {
        self.scroll_offset = 0;
        // Clear scrollback + screen + move cursor home.
        let _ = self.write(b"\x1b[3J\x1b[2J\x1b[H")?;
        Ok(())
    }

    /// Snapshot the visible `libghostty-vt` screen (plus scrollback offset) into styled Rune rows.
    pub fn snapshot(&mut self) -> Result<TerminalViewportSnapshot> {
        let _ = self.fn_render_update.call(&mut self.store, self.handle)?;
        let cols = self.cols as usize;
        let rows = self.rows as usize;
        let total_cells = cols * rows;
        let needed_bytes = (total_cells * GHOSTTY_CELL_BYTES) as i32;
        self.ensure_viewport_buf(needed_bytes)?;

        let written = self.fn_get_viewport.call(
            &mut self.store,
            (self.handle, self.viewport_ptr, total_cells as i32),
        )?;
        let cell_count = written.max(0) as usize;
        let mut raw_vp = vec![0u8; cell_count * GHOSTTY_CELL_BYTES];
        if !raw_vp.is_empty() {
            self.memory
                .read(&self.store, self.viewport_ptr as usize, &mut raw_vp)?;
        }
        let vp_cells = unpack_cells(&raw_vp);

        let cursor_x = self.fn_cursor_x.call(&mut self.store, self.handle)?.max(0) as usize;
        let cursor_y = self.fn_cursor_y.call(&mut self.store, self.handle)?.max(0) as usize;
        let cursor_visible = self.fn_cursor_visible.call(&mut self.store, self.handle)? != 0;
        let in_alternate = self.fn_is_alt_screen.call(&mut self.store, self.handle)? != 0;
        let app_cursor_keys = self
            .fn_get_mode
            .call(&mut self.store, (self.handle, 1, 0))
            .unwrap_or(0)
            != 0;
        let bracketed_paste = self
            .fn_get_mode
            .call(&mut self.store, (self.handle, 2004, 0))
            .unwrap_or(0)
            != 0;
        let scrollback_len = if in_alternate {
            0
        } else {
            self.fn_scrollback_len
                .call(&mut self.store, self.handle)
                .unwrap_or(0)
                .max(0) as usize
        };
        let scroll = if in_alternate {
            0
        } else {
            self.scroll_offset.min(scrollback_len)
        };
        self.scroll_offset = scroll;

        let (default_fg, default_bg, _, _) = ghostty_palette_rgb(self.dark);
        let mut rendered_rows = Vec::with_capacity(rows);

        if scroll == 0 {
            for r in 0..rows {
                let start = r * cols;
                let end = (start + cols).min(vp_cells.len());
                let slice = if start < end {
                    &vp_cells[start..end]
                } else {
                    &[]
                };
                let cursor_col = if cursor_visible && r == cursor_y {
                    Some(cursor_x.min(cols.saturating_sub(1)))
                } else {
                    None
                };
                rendered_rows.push(render_ghostty_row_spans(
                    slice, default_fg, default_bg, cursor_col, self.dark,
                ));
            }
        } else {
            let line_bytes = (cols * GHOSTTY_CELL_BYTES) as i32;
            self.ensure_viewport_buf(line_bytes)?;
            let start_global = scrollback_len.saturating_sub(scroll);
            for view_r in 0..rows {
                let global = start_global + view_r;
                if global < scrollback_len {
                    let n = self
                        .fn_scrollback_line
                        .call(
                            &mut self.store,
                            (self.handle, global as i32, self.viewport_ptr, cols as i32),
                        )
                        .unwrap_or(0)
                        .max(0) as usize;
                    let mut raw_line = vec![0u8; n * GHOSTTY_CELL_BYTES];
                    if !raw_line.is_empty() {
                        let _ = self.memory.read(
                            &self.store,
                            self.viewport_ptr as usize,
                            &mut raw_line,
                        );
                    }
                    let cells = unpack_cells(&raw_line);
                    rendered_rows.push(render_ghostty_row_spans(
                        &cells, default_fg, default_bg, None, self.dark,
                    ));
                } else {
                    let screen_r = global - scrollback_len;
                    let start = screen_r * cols;
                    let end = (start + cols).min(vp_cells.len());
                    let slice = if start < end {
                        &vp_cells[start..end]
                    } else {
                        &[]
                    };
                    rendered_rows.push(render_ghostty_row_spans(
                        slice, default_fg, default_bg, None, self.dark,
                    ));
                }
            }
        }

        self.render_rev = self.render_rev.wrapping_add(1);
        Ok(TerminalViewportSnapshot {
            cols: self.cols,
            rows: self.rows,
            cursor_x,
            cursor_y,
            cursor_visible,
            in_alternate,
            app_cursor_keys,
            bracketed_paste,
            scrollback_len,
            scroll_offset: scroll,
            render_rev: self.render_rev,
            title: self.title.clone(),
            engine_label: "libghostty-vt".to_string(),
            rendered_rows,
        })
    }

    fn ensure_viewport_buf(&mut self, bytes: i32) -> Result<()> {
        if self.viewport_ptr != 0 && self.viewport_cap >= bytes {
            return Ok(());
        }
        if self.viewport_ptr != 0 {
            let _ = self
                .fn_free_u8_array
                .call(&mut self.store, (self.viewport_ptr, self.viewport_cap));
            self.viewport_ptr = 0;
            self.viewport_cap = 0;
        }
        let ptr = self.fn_alloc_u8_array.call(&mut self.store, bytes)?;
        if ptr == 0 {
            return Err(anyhow!("libghostty-vt alloc viewport failed"));
        }
        self.viewport_ptr = ptr;
        self.viewport_cap = bytes;
        Ok(())
    }

    fn scan_osc_titles(&mut self, bytes: &[u8]) {
        for &b in bytes {
            match self.osc_state {
                OscScanState::Ground => {
                    if b == 0x1B {
                        self.osc_state = OscScanState::Esc;
                    }
                }
                OscScanState::Esc => {
                    if b == b']' {
                        self.osc_buf.clear();
                        self.osc_state = OscScanState::Osc;
                    } else {
                        self.osc_state = OscScanState::Ground;
                    }
                }
                OscScanState::Osc => match b {
                    0x07 => {
                        self.commit_osc();
                        self.osc_state = OscScanState::Ground;
                    }
                    0x1B => self.osc_state = OscScanState::OscEsc,
                    _ => {
                        if self.osc_buf.len() < 256 {
                            self.osc_buf.push(b);
                        }
                    }
                },
                OscScanState::OscEsc => {
                    if b == b'\\' {
                        self.commit_osc();
                    }
                    self.osc_state = OscScanState::Ground;
                }
            }
        }
    }

    fn commit_osc(&mut self) {
        if let Ok(raw) = std::str::from_utf8(&self.osc_buf) {
            if let Some((code, val)) = raw.split_once(';') {
                if matches!(code, "0" | "2") {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        self.title = Some(trimmed.to_string());
                    }
                }
            }
        }
        self.osc_buf.clear();
    }
}

impl Drop for GhosttyVtTerminal {
    fn drop(&mut self) {
        if self.viewport_ptr != 0 {
            let _ = self
                .fn_free_u8_array
                .call(&mut self.store, (self.viewport_ptr, self.viewport_cap));
        }
        if self.handle != 0 {
            let _ = self.fn_terminal_free.call(&mut self.store, self.handle);
        }
    }
}

fn rgb_u32(rgb: [u8; 3]) -> u32 {
    ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[2] as u32)
}

fn unpack_cells(raw: &[u8]) -> Vec<GhosttyCell> {
    let count = raw.len() / GHOSTTY_CELL_BYTES;
    let mut cells = Vec::with_capacity(count);
    for chunk in raw.as_chunks::<GHOSTTY_CELL_BYTES>().0 {
        let codepoint = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        cells.push(GhosttyCell {
            codepoint,
            fg_rgb: [chunk[4], chunk[5], chunk[6]],
            bg_rgb: [chunk[7], chunk[8], chunk[9]],
            flags: chunk[10],
            width: chunk[11],
        });
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libghostty_vt_renders_truecolor_alt_screen_and_dsr_responses() {
        let mut vt = GhosttyVtTerminal::new(40, 8, true).expect("instantiate libghostty-vt");
        let resp = vt
            .write(b"\x1b]2;zsh - Mitsuro\x07\x1b[1;38;2;184;154;97mGhostty\x1b[0m OK\x1b[6n")
            .expect("write vt stream");
        assert!(
            resp.starts_with(b"\x1b["),
            "libghostty-vt should reply to DSR 6n cursor query, got {:?}",
            String::from_utf8_lossy(&resp)
        );
        let snap = vt.snapshot().expect("snapshot viewport");
        assert_eq!(snap.engine_label, "libghostty-vt");
        assert_eq!(snap.title.as_deref(), Some("zsh - Mitsuro"));
        assert!(snap.rendered_rows[0].text.starts_with("Ghostty OK"));
        assert!(!snap.rendered_rows[0].spans.is_empty());

        // Alternate screen switch + restoration
        vt.write(b"\x1b[?1049h\x1b[2J\x1b[Hvim alt screen")
            .expect("enter alt screen");
        let alt = vt.snapshot().expect("alt snapshot");
        assert!(alt.in_alternate);
        assert!(alt.render_rev > snap.render_rev);
        assert!(alt.rendered_rows[0].text.starts_with("vim alt screen"));

        vt.write(b"\x1b[?1049l").expect("leave alt screen");
        let restored = vt.snapshot().expect("restored snapshot");
        assert!(!restored.in_alternate);
        assert!(restored.rendered_rows[0].text.starts_with("Ghostty OK"));
    }
}
