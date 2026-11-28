//! Isolated out-of-process LibRetro worker (`mitsuro __dock-retroarch`).
//!
//! Runs Game Boy / Game Boy Color LibRetro cores in a dedicated child process
//! speaking the universal Mitsuro dock IPC protocol (`protocol.rs`):
//! - Process stdout/stderr (fds 1 & 2) are redirected to `/dev/null` after
//!   duplicating the IPC pipe fd, so chatty C cores can never corrupt the TUI.
//! - If a core segfaults or aborts, only this child process exits; Mitsuro TUI
//!   stays untouched and offers a one-key restart.
//! - Uses `libc::dlopen`/`dlsym` directly on Unix (zero extra Cargo deps).

use std::path::PathBuf;

/// Run the isolated LibRetro dock worker until `HostMessage::Shutdown` or stdin EOF.
pub fn run_worker(core_path: PathBuf, rom_path: PathBuf, save_dir: PathBuf) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        unix_impl::run_worker_unix(&core_path, &rom_path, &save_dir)
    }
    #[cfg(not(unix))]
    {
        let _ = (core_path, rom_path, save_dir);
        anyhow::bail!("LibRetro dock worker is currently supported on Unix targets only.")
    }
}

#[cfg(unix)]
mod unix_impl {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::fs::File;
    use std::io::{BufRead, BufReader, BufWriter, Write};
    use std::os::unix::io::FromRawFd;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use parking_lot::Mutex;

    use crate::tui_v2::plugin_dock::protocol::{
        write_binary_pixel_frame, HostMessage, PluginMessage, BINARY_ENCODING_ZLIB_RGBA,
    };

    const RETRO_MEMORY_SAVE_RAM: u32 = 0;
    const RETRO_MEMORY_RTC: u32 = 3;
    const RETRO_DEVICE_JOYPAD: u32 = 1;

    const BTN_B: usize = 0;
    const BTN_SELECT: usize = 2;
    const BTN_START: usize = 3;
    const BTN_UP: usize = 4;
    const BTN_DOWN: usize = 5;
    const BTN_LEFT: usize = 6;
    const BTN_RIGHT: usize = 7;
    const BTN_A: usize = 8;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum PixelFormat {
        Rgb1555 = 0,
        Xrgb8888 = 1,
        Rgb565 = 2,
    }

    #[repr(C)]
    struct GameGeometry {
        base_width: u32,
        base_height: u32,
        max_width: u32,
        max_height: u32,
        aspect_ratio: f32,
    }

    #[repr(C)]
    struct SystemTiming {
        fps: f64,
        sample_rate: f64,
    }

    #[repr(C)]
    struct SystemAvInfo {
        geometry: GameGeometry,
        timing: SystemTiming,
    }

    #[repr(C)]
    struct GameInfo {
        path: *const c_char,
        data: *const c_void,
        size: usize,
        meta: *const c_char,
    }

    #[repr(C)]
    struct SystemInfo {
        library_name: *const c_char,
        library_version: *const c_char,
        valid_extensions: *const c_char,
        need_fullpath: bool,
        block_extract: bool,
    }

    type VideoRefreshFn = extern "C" fn(data: *const c_void, width: u32, height: u32, pitch: usize);
    type AudioSampleFn = extern "C" fn(left: i16, right: i16);
    type AudioSampleBatchFn = extern "C" fn(data: *const i16, frames: usize) -> usize;
    type InputPollFn = extern "C" fn();
    type InputStateFn = extern "C" fn(port: u32, device: u32, index: u32, id: u32) -> i16;
    type EnvironmentFn = extern "C" fn(cmd: u32, data: *mut c_void) -> bool;

    struct LoadedCore {
        handle: *mut c_void,
        retro_init: extern "C" fn(),
        retro_deinit: extern "C" fn(),
        retro_api_version: extern "C" fn() -> u32,
        retro_get_system_info: extern "C" fn(*mut SystemInfo),
        retro_get_system_av_info: extern "C" fn(*mut SystemAvInfo),
        retro_set_controller_port_device: extern "C" fn(u32, u32),
        retro_reset: extern "C" fn(),
        retro_run: extern "C" fn(),
        retro_serialize_size: extern "C" fn() -> usize,
        retro_serialize: extern "C" fn(*mut c_void, usize) -> bool,
        retro_unserialize: extern "C" fn(*const c_void, usize) -> bool,
        retro_load_game: extern "C" fn(*const GameInfo) -> bool,
        retro_unload_game: extern "C" fn(),
        retro_get_memory_data: extern "C" fn(u32) -> *mut c_void,
        retro_get_memory_size: extern "C" fn(u32) -> usize,
        retro_set_environment: extern "C" fn(EnvironmentFn),
        retro_set_video_refresh: extern "C" fn(VideoRefreshFn),
        retro_set_audio_sample: extern "C" fn(AudioSampleFn),
        retro_set_audio_sample_batch: extern "C" fn(AudioSampleBatchFn),
        retro_set_input_poll: extern "C" fn(InputPollFn),
        retro_set_input_state: extern "C" fn(InputStateFn),
    }

    impl LoadedCore {
        unsafe fn load(path: &Path) -> anyhow::Result<Self> {
            let c_path = CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|_| anyhow::anyhow!("Core path contains NUL byte"))?;
            let handle = libc::dlopen(c_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if handle.is_null() {
                let err = libc::dlerror();
                let msg = if err.is_null() {
                    "unknown dlopen error".to_owned()
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                };
                anyhow::bail!("Failed to dlopen {}: {msg}", path.display());
            }

            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let ptr = libc::dlsym(handle, concat!($name, "\0").as_ptr().cast::<c_char>());
                    if ptr.is_null() {
                        libc::dlclose(handle);
                        anyhow::bail!("LibRetro core missing symbol '{}'", $name);
                    }
                    std::mem::transmute::<*mut c_void, $ty>(ptr)
                }};
            }

            let core = Self {
                handle,
                retro_init: sym!("retro_init", extern "C" fn()),
                retro_deinit: sym!("retro_deinit", extern "C" fn()),
                retro_api_version: sym!("retro_api_version", extern "C" fn() -> u32),
                retro_get_system_info: sym!(
                    "retro_get_system_info",
                    extern "C" fn(*mut SystemInfo)
                ),
                retro_get_system_av_info: sym!(
                    "retro_get_system_av_info",
                    extern "C" fn(*mut SystemAvInfo)
                ),
                retro_set_controller_port_device: sym!(
                    "retro_set_controller_port_device",
                    extern "C" fn(u32, u32)
                ),
                retro_reset: sym!("retro_reset", extern "C" fn()),
                retro_run: sym!("retro_run", extern "C" fn()),
                retro_serialize_size: sym!("retro_serialize_size", extern "C" fn() -> usize),
                retro_serialize: sym!("retro_serialize", extern "C" fn(*mut c_void, usize) -> bool),
                retro_unserialize: sym!(
                    "retro_unserialize",
                    extern "C" fn(*const c_void, usize) -> bool
                ),
                retro_load_game: sym!("retro_load_game", extern "C" fn(*const GameInfo) -> bool),
                retro_unload_game: sym!("retro_unload_game", extern "C" fn()),
                retro_get_memory_data: sym!(
                    "retro_get_memory_data",
                    extern "C" fn(u32) -> *mut c_void
                ),
                retro_get_memory_size: sym!("retro_get_memory_size", extern "C" fn(u32) -> usize),
                retro_set_environment: sym!("retro_set_environment", extern "C" fn(EnvironmentFn)),
                retro_set_video_refresh: sym!(
                    "retro_set_video_refresh",
                    extern "C" fn(VideoRefreshFn)
                ),
                retro_set_audio_sample: sym!(
                    "retro_set_audio_sample",
                    extern "C" fn(AudioSampleFn)
                ),
                retro_set_audio_sample_batch: sym!(
                    "retro_set_audio_sample_batch",
                    extern "C" fn(AudioSampleBatchFn)
                ),
                retro_set_input_poll: sym!("retro_set_input_poll", extern "C" fn(InputPollFn)),
                retro_set_input_state: sym!("retro_set_input_state", extern "C" fn(InputStateFn)),
            };

            let api_ver = (core.retro_api_version)();
            if api_ver != 1 {
                anyhow::bail!("Unsupported LibRetro API version: {api_ver}");
            }
            Ok(core)
        }
    }

    impl Drop for LoadedCore {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    libc::dlclose(self.handle);
                }
            }
        }
    }

    struct CallbackState {
        pixel_format: PixelFormat,
        frame_rgba: Vec<u8>,
        width: u32,
        height: u32,
        frame_dirty: bool,
        save_dir_cstr: CString,
        button_hold_until: [u64; 16],
        gamepad_held: [bool; 16],
        frame_counter: u64,
    }

    static CB_STATE: Mutex<Option<CallbackState>> = Mutex::new(None);

    extern "C" fn env_cb(cmd: u32, data: *mut c_void) -> bool {
        const SET_ROTATION: u32 = 1;
        const GET_OVERSCAN: u32 = 2;
        const GET_CAN_DUPE: u32 = 3;
        const SET_PERFORMANCE_LEVEL: u32 = 8;
        const GET_SYSTEM_DIRECTORY: u32 = 9;
        const SET_PIXEL_FORMAT: u32 = 10;
        const SET_INPUT_DESCRIPTORS: u32 = 11;
        const SET_VARIABLES: u32 = 16;
        const GET_VARIABLE_UPDATE: u32 = 17;
        const GET_SAVE_DIRECTORY: u32 = 31;
        const SET_CONTROLLER_INFO: u32 = 35;
        const SET_GEOMETRY: u32 = 37;

        let base_cmd = cmd & 0xFFFF;
        match base_cmd {
            SET_PIXEL_FORMAT => {
                if data.is_null() {
                    return false;
                }
                let raw = unsafe { *(data as *const u32) };
                let fmt = match raw {
                    0 => PixelFormat::Rgb1555,
                    1 => PixelFormat::Xrgb8888,
                    2 => PixelFormat::Rgb565,
                    _ => return false,
                };
                if let Some(state) = CB_STATE.lock().as_mut() {
                    state.pixel_format = fmt;
                }
                true
            }
            GET_CAN_DUPE => {
                if !data.is_null() {
                    unsafe { *(data as *mut bool) = true };
                }
                true
            }
            GET_OVERSCAN => {
                if !data.is_null() {
                    unsafe { *(data as *mut bool) = false };
                }
                true
            }
            GET_VARIABLE_UPDATE => {
                if !data.is_null() {
                    unsafe { *(data as *mut bool) = false };
                }
                true
            }
            GET_SYSTEM_DIRECTORY | GET_SAVE_DIRECTORY => {
                if data.is_null() {
                    return false;
                }
                if let Some(state) = CB_STATE.lock().as_ref() {
                    unsafe { *(data as *mut *const c_char) = state.save_dir_cstr.as_ptr() };
                    true
                } else {
                    false
                }
            }
            SET_ROTATION
            | SET_PERFORMANCE_LEVEL
            | SET_INPUT_DESCRIPTORS
            | SET_VARIABLES
            | SET_CONTROLLER_INFO
            | SET_GEOMETRY => true,
            _ => false,
        }
    }

    extern "C" fn video_refresh_cb(data: *const c_void, width: u32, height: u32, pitch: usize) {
        if data.is_null()
            || width == 0
            || height == 0
            || pitch == 0
            || width > 2048
            || height > 2048
        {
            return;
        }
        let mut guard = CB_STATE.lock();
        let Some(state) = guard.as_mut() else {
            return;
        };
        let bpp = match state.pixel_format {
            PixelFormat::Xrgb8888 => 4,
            PixelFormat::Rgb565 | PixelFormat::Rgb1555 => 2,
        };
        let w = width as usize;
        let h = height as usize;
        state.frame_rgba.resize(w * h * 4, 255);
        let src = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), pitch * h) };
        for y in 0..h {
            let row = y * pitch;
            let dst_row = y * w * 4;
            let cols = (src.len().saturating_sub(row) / bpp).min(w);
            for x in 0..cols {
                let off = row + x * bpp;
                let (r, g, b) = match state.pixel_format {
                    PixelFormat::Xrgb8888 => {
                        let px = u32::from_ne_bytes([
                            src[off],
                            src[off + 1],
                            src[off + 2],
                            src[off + 3],
                        ]);
                        (
                            ((px >> 16) & 0xFF) as u8,
                            ((px >> 8) & 0xFF) as u8,
                            (px & 0xFF) as u8,
                        )
                    }
                    PixelFormat::Rgb565 => {
                        let px = u16::from_ne_bytes([src[off], src[off + 1]]);
                        let r5 = ((px >> 11) & 0x1F) as u8;
                        let g6 = ((px >> 5) & 0x3F) as u8;
                        let b5 = (px & 0x1F) as u8;
                        (
                            (r5 << 3) | (r5 >> 2),
                            (g6 << 2) | (g6 >> 4),
                            (b5 << 3) | (b5 >> 2),
                        )
                    }
                    PixelFormat::Rgb1555 => {
                        let px = u16::from_ne_bytes([src[off], src[off + 1]]);
                        let r5 = ((px >> 10) & 0x1F) as u8;
                        let g5 = ((px >> 5) & 0x1F) as u8;
                        let b5 = (px & 0x1F) as u8;
                        (
                            (r5 << 3) | (r5 >> 2),
                            (g5 << 3) | (g5 >> 2),
                            (b5 << 3) | (b5 >> 2),
                        )
                    }
                };
                let d = dst_row + x * 4;
                state.frame_rgba[d] = r;
                state.frame_rgba[d + 1] = g;
                state.frame_rgba[d + 2] = b;
                state.frame_rgba[d + 3] = 255;
            }
        }
        state.width = width;
        state.height = height;
        state.frame_dirty = true;
    }

    extern "C" fn audio_sample_cb(_left: i16, _right: i16) {}
    extern "C" fn audio_sample_batch_cb(_data: *const i16, frames: usize) -> usize {
        frames
    }
    extern "C" fn input_poll_cb() {}

    extern "C" fn input_state_cb(port: u32, device: u32, _index: u32, id: u32) -> i16 {
        if port != 0 || device != RETRO_DEVICE_JOYPAD || (id as usize) >= 16 {
            return 0;
        }
        let guard = CB_STATE.lock();
        let Some(state) = guard.as_ref() else {
            return 0;
        };
        let idx = id as usize;
        if state.gamepad_held[idx] || state.button_hold_until[idx] > state.frame_counter {
            1
        } else {
            0
        }
    }

    pub(super) fn key_code_to_button(code: &str) -> Option<usize> {
        match code {
            "Up" | "w" | "W" => Some(BTN_UP),
            "Down" | "s" | "S" => Some(BTN_DOWN),
            "Left" | "a" | "A" => Some(BTN_LEFT),
            "Right" | "d" | "D" => Some(BTN_RIGHT),
            "z" | "Z" | "j" | "J" | " " => Some(BTN_A),
            "x" | "X" | "k" | "K" => Some(BTN_B),
            "Enter" => Some(BTN_START),
            "Backspace" | "Tab" => Some(BTN_SELECT),
            _ => None,
        }
    }

    pub(super) fn opposite_direction(btn: usize) -> Option<usize> {
        match btn {
            BTN_UP => Some(BTN_DOWN),
            BTN_DOWN => Some(BTN_UP),
            BTN_LEFT => Some(BTN_RIGHT),
            BTN_RIGHT => Some(BTN_LEFT),
            _ => None,
        }
    }

    /// Hold window (in 60Hz frames) for terminals that do not emit key-release events:
    /// - D-pad uses 10 frames (~165ms) so continuous walking bridges OS key-repeat cleanly.
    /// - Action/menu buttons use 4 frames (~67ms) so Pokémon menus never double-trigger.
    pub(super) fn key_hold_frames(btn: usize) -> u64 {
        match btn {
            BTN_UP | BTN_DOWN | BTN_LEFT | BTN_RIGHT => 10,
            _ => 4,
        }
    }

    fn gamepad_name_to_button(name: &str) -> Option<usize> {
        match name {
            "up" => Some(BTN_UP),
            "down" => Some(BTN_DOWN),
            "left" => Some(BTN_LEFT),
            "right" => Some(BTN_RIGHT),
            "a" => Some(BTN_A),
            "b" => Some(BTN_B),
            "start" => Some(BTN_START),
            "select" => Some(BTN_SELECT),
            _ => None,
        }
    }

    fn send_status<W: Write>(writer: &mut W, text: impl Into<String>) {
        let msg = PluginMessage::Status { text: text.into() };
        if let Ok(mut line) = serde_json::to_string(&msg) {
            line.push('\n');
            let _ = writer.write_all(line.as_bytes());
            let _ = writer.flush();
        }
    }

    fn hash_bytes(bytes: &[u8]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut h);
        h.finish()
    }

    /// Write a save file atomically (`.tmp` + rename) so sudden exit or crash can
    /// never truncate or corrupt an existing battery save or save state.
    pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!(
            "{}.tmp",
            path.extension().and_then(|e| e.to_str()).unwrap_or("sav")
        ));
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    }

    fn load_memory(core: &LoadedCore, mem_type: u32, path: &Path) -> Option<u64> {
        let size = (core.retro_get_memory_size)(mem_type);
        let ptr = (core.retro_get_memory_data)(mem_type);
        if size == 0 || ptr.is_null() {
            return None;
        }
        if let Ok(bytes) = std::fs::read(path) {
            let copy_len = bytes.len().min(size);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), copy_len);
            }
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) };
        Some(hash_bytes(slice))
    }

    /// Persist SRAM/RTC only when non-empty and changed since `last_hash`.
    /// Returns `true` when new data was atomically written to disk.
    fn save_memory_if_dirty(
        core: &LoadedCore,
        mem_type: u32,
        path: &Path,
        last_hash: &mut Option<u64>,
    ) -> bool {
        let size = (core.retro_get_memory_size)(mem_type);
        let ptr = (core.retro_get_memory_data)(mem_type);
        if size == 0 || ptr.is_null() {
            return false;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) };
        if slice.iter().all(|&b| b == 0 || b == 0xFF) {
            return false;
        }
        let current = hash_bytes(slice);
        if *last_hash == Some(current) && path.is_file() {
            return false;
        }
        if write_atomic(path, slice).is_ok() {
            *last_hash = Some(current);
            true
        } else {
            false
        }
    }

    fn save_state(core: &LoadedCore, path: &Path) -> bool {
        let size = (core.retro_serialize_size)();
        if size == 0 {
            return false;
        }
        let mut buf = vec![0u8; size];
        if (core.retro_serialize)(buf.as_mut_ptr().cast::<c_void>(), size) {
            return write_atomic(path, &buf).is_ok();
        }
        false
    }

    fn load_state(core: &LoadedCore, path: &Path) -> bool {
        let Ok(buf) = std::fs::read(path) else {
            return false;
        };
        let size = (core.retro_serialize_size)();
        if size == 0 || buf.len() < size {
            return false;
        }
        (core.retro_unserialize)(buf.as_ptr().cast::<c_void>(), size)
    }

    #[derive(Default)]
    struct WorkerControl {
        paused: bool,
        focused: bool,
        pending_actions: Vec<String>,
    }

    pub fn run_worker_unix(
        core_path: &Path,
        rom_path: &Path,
        save_dir: &Path,
    ) -> anyhow::Result<()> {
        // Isolate IPC stdout before loading any C shared library so core printf/stderr
        // can never corrupt the framed binary stream.
        let ipc_file = unsafe {
            let dup_fd = libc::dup(1);
            if dup_fd < 0 {
                anyhow::bail!("Failed to duplicate stdout fd for IPC");
            }
            let devnull = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if devnull >= 0 {
                libc::dup2(devnull, 1);
                libc::dup2(devnull, 2);
                libc::close(devnull);
            }
            File::from_raw_fd(dup_fd)
        };
        let mut ipc_out = BufWriter::new(ipc_file);

        let _ = std::fs::create_dir_all(save_dir);
        let save_dir_cstr = CString::new(save_dir.as_os_str().as_encoded_bytes())
            .unwrap_or_else(|_| CString::new("/tmp").expect("valid cstr"));
        *CB_STATE.lock() = Some(CallbackState {
            pixel_format: PixelFormat::Xrgb8888,
            frame_rgba: Vec::new(),
            width: 0,
            height: 0,
            frame_dirty: false,
            save_dir_cstr,
            button_hold_until: [0; 16],
            gamepad_held: [false; 16],
            frame_counter: 0,
        });

        let core = unsafe { LoadedCore::load(core_path)? };
        (core.retro_set_environment)(env_cb);
        (core.retro_set_video_refresh)(video_refresh_cb);
        (core.retro_set_audio_sample)(audio_sample_cb);
        (core.retro_set_audio_sample_batch)(audio_sample_batch_cb);
        (core.retro_set_input_poll)(input_poll_cb);
        (core.retro_set_input_state)(input_state_cb);
        (core.retro_init)();

        let mut sys_info = SystemInfo {
            library_name: std::ptr::null(),
            library_version: std::ptr::null(),
            valid_extensions: std::ptr::null(),
            need_fullpath: false,
            block_extract: false,
        };
        (core.retro_get_system_info)(&mut sys_info);

        let rom_bytes = if sys_info.need_fullpath {
            Vec::new()
        } else {
            std::fs::read(rom_path)?
        };
        let rom_path_cstr = CString::new(rom_path.as_os_str().as_encoded_bytes())
            .map_err(|_| anyhow::anyhow!("ROM path contains NUL byte"))?;
        let game_info = GameInfo {
            path: rom_path_cstr.as_ptr(),
            data: if rom_bytes.is_empty() {
                std::ptr::null()
            } else {
                rom_bytes.as_ptr().cast::<c_void>()
            },
            size: rom_bytes.len(),
            meta: std::ptr::null(),
        };
        if !(core.retro_load_game)(&game_info) {
            (core.retro_deinit)();
            anyhow::bail!("Core failed to load ROM {}", rom_path.display());
        }
        (core.retro_set_controller_port_device)(0, RETRO_DEVICE_JOYPAD);

        let mut av = SystemAvInfo {
            geometry: GameGeometry {
                base_width: 160,
                base_height: 144,
                max_width: 160,
                max_height: 144,
                aspect_ratio: 160.0 / 144.0,
            },
            timing: SystemTiming {
                fps: 59.7275,
                sample_rate: 44100.0,
            },
        };
        (core.retro_get_system_av_info)(&mut av);
        let fps = av.timing.fps.clamp(30.0, 65.0);
        let frame_duration = Duration::from_secs_f64(1.0 / fps);

        let rom_stem = rom_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("game");
        let sram_path: PathBuf = save_dir.join(format!("{rom_stem}.srm"));
        let rtc_path: PathBuf = save_dir.join(format!("{rom_stem}.rtc"));
        let states_dir = save_dir
            .parent()
            .map(|p| p.join("states"))
            .unwrap_or_else(|| save_dir.to_path_buf());
        let _ = std::fs::create_dir_all(&states_dir);
        let state_path: PathBuf = states_dir.join(format!("{rom_stem}.state"));
        // Read canonical SRAM first, falling back read-only to prior-generation saves.
        let mut last_sram_hash = if sram_path.is_file() {
            load_memory(&core, RETRO_MEMORY_SAVE_RAM, &sram_path)
        } else if let Some(legacy) = dirs::home_dir()
            .map(|h| {
                h.join(".config/krusty/gameboy-color/saves")
                    .join(format!("{rom_stem}.srm"))
            })
            .filter(|p| p.is_file())
        {
            load_memory(&core, RETRO_MEMORY_SAVE_RAM, &legacy);
            // Force first dirty write into canonical ~/.config/mitsuro/gameboy-color/saves/.
            None
        } else {
            load_memory(&core, RETRO_MEMORY_SAVE_RAM, &sram_path)
        };
        let mut last_rtc_hash = load_memory(&core, RETRO_MEMORY_RTC, &rtc_path);

        send_status(&mut ipc_out, format!("Playing {rom_stem}"));

        // Dedicated stdin reader thread so input arrives with zero latency.
        let shutdown = Arc::new(AtomicBool::new(false));
        let control = Arc::new(Mutex::new(WorkerControl {
            paused: false,
            focused: true,
            pending_actions: Vec::new(),
        }));
        {
            let shutdown_rx = Arc::clone(&shutdown);
            let control_rx = Arc::clone(&control);
            std::thread::spawn(move || {
                let stdin = std::io::stdin();
                let reader = BufReader::new(stdin.lock());
                for line in reader.lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    let Ok(msg) = serde_json::from_str::<HostMessage>(line.trim()) else {
                        continue;
                    };
                    match msg {
                        HostMessage::Shutdown => {
                            shutdown_rx.store(true, Ordering::SeqCst);
                            break;
                        }
                        HostMessage::Focus { focused } => {
                            let mut ctrl = control_rx.lock();
                            let was_focused = ctrl.focused;
                            ctrl.focused = focused;
                            if was_focused && !focused {
                                ctrl.pending_actions.push("flush_sram".to_owned());
                                if let Some(state) = CB_STATE.lock().as_mut() {
                                    state.button_hold_until = [0; 16];
                                    state.gamepad_held = [false; 16];
                                }
                            }
                        }
                        HostMessage::Key { code, pressed, .. } => {
                            if let Some(btn) = key_code_to_button(&code) {
                                if let Some(state) = CB_STATE.lock().as_mut() {
                                    if pressed {
                                        if let Some(opp) = opposite_direction(btn) {
                                            state.button_hold_until[opp] = 0;
                                        }
                                        state.button_hold_until[btn] = state
                                            .frame_counter
                                            .saturating_add(key_hold_frames(btn));
                                    } else {
                                        state.button_hold_until[btn] = 0;
                                    }
                                }
                            }
                        }
                        HostMessage::Gamepad { button, pressed } => {
                            if let Some(btn) = gamepad_name_to_button(&button) {
                                if let Some(state) = CB_STATE.lock().as_mut() {
                                    state.gamepad_held[btn] = pressed;
                                }
                            }
                        }
                        HostMessage::Action { name } => {
                            let mut ctrl = control_rx.lock();
                            if name == "toggle_pause" {
                                ctrl.paused = !ctrl.paused;
                                if ctrl.paused {
                                    ctrl.pending_actions.push("flush_sram".to_owned());
                                }
                            } else {
                                ctrl.pending_actions.push(name);
                            }
                        }
                        _ => {}
                    }
                }
                shutdown_rx.store(true, Ordering::SeqCst);
            });
        }

        let mut compressed = Vec::with_capacity(32 * 1024);
        let mut last_sram_check = Instant::now();

        // Render one initial frame immediately so the user sees the title screen even if unfocused.
        (core.retro_run)();
        flush_frame_if_dirty(&mut ipc_out, &mut compressed)?;

        while !shutdown.load(Ordering::SeqCst) {
            let tick_start = Instant::now();

            let (active, actions) = {
                let mut ctrl = control.lock();
                let actions = std::mem::take(&mut ctrl.pending_actions);
                (ctrl.focused && !ctrl.paused, actions)
            };

            for action in actions {
                match action.as_str() {
                    "flush_sram" => {
                        let wrote = save_memory_if_dirty(
                            &core,
                            RETRO_MEMORY_SAVE_RAM,
                            &sram_path,
                            &mut last_sram_hash,
                        );
                        save_memory_if_dirty(
                            &core,
                            RETRO_MEMORY_RTC,
                            &rtc_path,
                            &mut last_rtc_hash,
                        );
                        if wrote {
                            send_status(&mut ipc_out, format!("Saved ({rom_stem}.srm)"));
                        }
                    }
                    "save_state" => {
                        let ok = save_state(&core, &state_path);
                        let _ = save_memory_if_dirty(
                            &core,
                            RETRO_MEMORY_SAVE_RAM,
                            &sram_path,
                            &mut last_sram_hash,
                        );
                        send_status(
                            &mut ipc_out,
                            if ok {
                                format!("Saved state ({rom_stem})")
                            } else {
                                "Save state failed".to_owned()
                            },
                        );
                    }
                    "load_state" => {
                        let ok = load_state(&core, &state_path);
                        send_status(
                            &mut ipc_out,
                            if ok {
                                format!("Loaded state ({rom_stem})")
                            } else {
                                "No saved state yet".to_owned()
                            },
                        );
                    }
                    "reset" => {
                        (core.retro_reset)();
                        send_status(&mut ipc_out, format!("Reset {rom_stem}"));
                    }
                    _ => {}
                }
            }

            if active {
                if let Some(state) = CB_STATE.lock().as_mut() {
                    state.frame_counter = state.frame_counter.saturating_add(1);
                }
                (core.retro_run)();
                if flush_frame_if_dirty(&mut ipc_out, &mut compressed).is_err() {
                    break;
                }
                // Check SRAM once per second (hashing 32KB takes ~3µs); only writes
                // atomically when in-game SAVE actually mutates battery RAM.
                if last_sram_check.elapsed() >= Duration::from_secs(1) {
                    if save_memory_if_dirty(
                        &core,
                        RETRO_MEMORY_SAVE_RAM,
                        &sram_path,
                        &mut last_sram_hash,
                    ) {
                        send_status(&mut ipc_out, format!("Saved ({rom_stem}.srm)"));
                    }
                    save_memory_if_dirty(&core, RETRO_MEMORY_RTC, &rtc_path, &mut last_rtc_hash);
                    last_sram_check = Instant::now();
                }
                if let Some(remaining) = frame_duration.checked_sub(tick_start.elapsed()) {
                    std::thread::sleep(remaining);
                }
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        save_memory_if_dirty(
            &core,
            RETRO_MEMORY_SAVE_RAM,
            &sram_path,
            &mut last_sram_hash,
        );
        save_memory_if_dirty(&core, RETRO_MEMORY_RTC, &rtc_path, &mut last_rtc_hash);
        (core.retro_unload_game)();
        (core.retro_deinit)();
        *CB_STATE.lock() = None;
        Ok(())
    }

    fn flush_frame_if_dirty<W: Write>(
        writer: &mut W,
        compressed: &mut Vec<u8>,
    ) -> std::io::Result<()> {
        let maybe_frame = {
            let mut guard = CB_STATE.lock();
            if let Some(state) = guard.as_mut() {
                if state.frame_dirty && state.width > 0 && state.height > 0 {
                    state.frame_dirty = false;
                    Some((state.width, state.height, state.frame_rgba.clone()))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((width, height, rgba)) = maybe_frame {
            compressed.clear();
            {
                let mut encoder = ZlibEncoder::new(&mut *compressed, Compression::fast());
                encoder.write_all(&rgba)?;
                encoder.finish()?;
            }
            write_binary_pixel_frame(writer, width, height, compressed, BINARY_ENCODING_ZLIB_RGBA)?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::unix_impl::{key_code_to_button, key_hold_frames, opposite_direction, write_atomic};

    #[test]
    fn atomic_save_replaces_target_without_leaving_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let srm = dir.path().join("saves").join("Pokemon Yellow.srm");
        write_atomic(&srm, b"initial-sram-data").expect("first write");
        assert_eq!(std::fs::read(&srm).unwrap(), b"initial-sram-data");

        write_atomic(&srm, b"updated-sram-data-v2").expect("overwrite write");
        assert_eq!(std::fs::read(&srm).unwrap(), b"updated-sram-data-v2");
        assert!(!srm.with_extension("srm.tmp").exists());
    }

    #[test]
    fn key_mapping_separates_a_from_start_and_tunes_dpad_vs_action_holds() {
        let a_space = key_code_to_button(" ").expect("space -> A");
        let a_z = key_code_to_button("z").expect("z -> A");
        let start = key_code_to_button("Enter").expect("enter -> Start");
        let left = key_code_to_button("Left").expect("left");
        let right = key_code_to_button("Right").expect("right");

        assert_eq!(a_space, a_z);
        assert_ne!(a_space, start);
        assert_eq!(opposite_direction(left), Some(right));
        assert!(key_hold_frames(left) > key_hold_frames(a_z));
    }
}
