//! Zero-dependency Linux gamepad reader (`evdev` primary + `jsdev` fallback).
//!
//! Reads `/dev/input/event*` via standard Linux `EV_KEY` / `EV_ABS` codes so
//! Nintendo Switch Pro Controller, Xbox, DualSense/DualShock, 8BitDo, and
//! generic USB/Bluetooth controllers all map cleanly without driver-specific
//! `js0` axis/button index drift. Falls back to `/dev/input/js*` when `evdev`
//! nodes are unavailable, and supports live hot-plugging and clean release on
//! disconnect.

use std::time::{Duration, Instant};

/// Normalized Game Boy / Plugin Dock controller button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GamepadButton {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    Start,
    Select,
    Pause,
}

impl GamepadButton {
    /// Canonical protocol name sent in `HostMessage::Gamepad`.
    pub const fn protocol_name(self) -> Option<&'static str> {
        match self {
            Self::Up => Some("up"),
            Self::Down => Some("down"),
            Self::Left => Some("left"),
            Self::Right => Some("right"),
            Self::A => Some("a"),
            Self::B => Some("b"),
            Self::Start => Some("start"),
            Self::Select => Some("select"),
            Self::Pause => None,
        }
    }
}

/// Face-button layout family (Nintendo swaps physical A/B vs Xbox/PlayStation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerLayout {
    /// Physical right = A (`BTN_EAST`), physical bottom = B (`BTN_SOUTH`),
    /// matching Nintendo Switch Pro / Joy-Con / SNES / Game Boy.
    Nintendo,
    /// Physical bottom = A (`BTN_SOUTH`), physical right = B (`BTN_EAST`),
    /// matching Xbox / PlayStation / standard PC pads.
    Standard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedGamepadInfo {
    pub label: String,
    pub layout: ControllerLayout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GamepadEvent {
    pub button: GamepadButton,
    pub pressed: bool,
}

/// Combines independent D-pad, hat, and analog-stick directional sources so
/// releasing the stick never cancels a held D-pad press (and vice versa).
#[derive(Debug, Default, Clone)]
struct DirectionCombiner {
    hat: [bool; 4],   // Up, Down, Left, Right
    dpad: [bool; 4],  // Up, Down, Left, Right
    stick: [bool; 4], // Up, Down, Left, Right
    emitted: [bool; 4],
}

impl DirectionCombiner {
    const BUTTONS: [GamepadButton; 4] = [
        GamepadButton::Up,
        GamepadButton::Down,
        GamepadButton::Left,
        GamepadButton::Right,
    ];

    fn set_hat_x(&mut self, value: i32, out: &mut Vec<GamepadEvent>) {
        self.hat[2] = value < 0;
        self.hat[3] = value > 0;
        self.flush(out);
    }

    fn set_hat_y(&mut self, value: i32, out: &mut Vec<GamepadEvent>) {
        self.hat[0] = value < 0;
        self.hat[1] = value > 0;
        self.flush(out);
    }

    fn set_dpad(&mut self, dir_idx: usize, pressed: bool, out: &mut Vec<GamepadEvent>) {
        if dir_idx < 4 {
            self.dpad[dir_idx] = pressed;
            self.flush(out);
        }
    }

    fn set_stick_x(&mut self, dir: i8, out: &mut Vec<GamepadEvent>) {
        self.stick[2] = dir < 0;
        self.stick[3] = dir > 0;
        self.flush(out);
    }

    fn set_stick_y(&mut self, dir: i8, out: &mut Vec<GamepadEvent>) {
        self.stick[0] = dir < 0;
        self.stick[1] = dir > 0;
        self.flush(out);
    }

    fn flush(&mut self, out: &mut Vec<GamepadEvent>) {
        for idx in 0..4 {
            let active = self.hat[idx] || self.dpad[idx] || self.stick[idx];
            if active != self.emitted[idx] {
                self.emitted[idx] = active;
                out.push(GamepadEvent {
                    button: Self::BUTTONS[idx],
                    pressed: active,
                });
            }
        }
    }

    fn release_all(&mut self, out: &mut Vec<GamepadEvent>) {
        self.hat = [false; 4];
        self.dpad = [false; 4];
        self.stick = [false; 4];
        self.flush(out);
    }
}

/// Pure classifier shared by Linux `evdev` probing and unit tests.
pub fn classify_controller(name: &str, vendor_id: u16) -> (String, ControllerLayout) {
    let lower = name.to_ascii_lowercase();
    let is_nintendo = vendor_id == 0x057e
        || lower.contains("nintendo")
        || lower.contains("pro controller")
        || lower.contains("joy-con")
        || lower.contains("switch")
        || lower.contains("snes")
        || lower.contains("gamecube");
    let layout = if is_nintendo {
        ControllerLayout::Nintendo
    } else {
        ControllerLayout::Standard
    };
    let label = if lower.contains("pro controller") {
        "Pro Controller".to_owned()
    } else if lower.contains("joy-con") {
        "Joy-Con".to_owned()
    } else if lower.contains("dualsense") {
        "DualSense".to_owned()
    } else if lower.contains("dualshock") || lower.contains("wireless controller") {
        "DualShock".to_owned()
    } else if lower.contains("xbox") || lower.contains("x-box") {
        "Xbox Pad".to_owned()
    } else if lower.contains("8bitdo") {
        "8BitDo".to_owned()
    } else if lower.contains("steam") {
        "Steam Pad".to_owned()
    } else if !name.trim().is_empty() {
        name.trim().chars().take(16).collect()
    } else {
        "Controller".to_owned()
    };
    (label, layout)
}

pub fn should_ignore_input_device(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("imu")
        || lower.contains("motion sensor")
        || lower.contains("accelerometer")
        || lower.contains("gyro")
        || lower.contains("mouse")
        || lower.contains("keyboard")
        || lower.contains("touchpad")
        || lower.contains("virtualhid")
}

/// Calibrated analog axis threshold with hysteresis-safe 35% deadzone.
#[derive(Debug, Clone, Copy)]
struct AxisCalibration {
    center: i32,
    deadzone: i32,
}

impl AxisCalibration {
    fn from_bounds(min: i32, max: i32) -> Self {
        let span = i64::from(max) - i64::from(min);
        if span <= 4 {
            return Self {
                center: 0,
                deadzone: 12_000,
            };
        }
        let center = ((i64::from(min) + i64::from(max)) / 2) as i32;
        let half = (span / 2).max(1);
        let deadzone = ((half * 35) / 100).max(1) as i32;
        Self { center, deadzone }
    }

    fn direction(self, value: i32) -> i8 {
        let delta = i64::from(value) - i64::from(self.center);
        if delta < -i64::from(self.deadzone) {
            -1
        } else if delta > i64::from(self.deadzone) {
            1
        } else {
            0
        }
    }
}

/// Map a standard Linux `EV_KEY` button code to a `GamepadButton`.
fn map_evdev_button(code: u16, layout: ControllerLayout) -> Option<GamepadButton> {
    const BTN_SOUTH: u16 = 0x130; // 304 (Xbox A / PS Cross / Nintendo B)
    const BTN_EAST: u16 = 0x131; // 305 (Xbox B / PS Circle / Nintendo A)
    const BTN_NORTH: u16 = 0x133; // 307 (Xbox Y / PS Triangle / Nintendo X)
    const BTN_WEST: u16 = 0x134; // 308 (Xbox X / PS Square / Nintendo Y)
    const BTN_SELECT: u16 = 0x13a; // 314 (Minus / View / Share)
    const BTN_START: u16 = 0x13b; // 315 (Plus / Menu / Options)
    const BTN_MODE: u16 = 0x13c; // 316 (Home / Xbox / PS Guide)
    const BTN_DPAD_UP: u16 = 0x220; // 544
    const BTN_DPAD_DOWN: u16 = 0x221; // 545
    const BTN_DPAD_LEFT: u16 = 0x222; // 546
    const BTN_DPAD_RIGHT: u16 = 0x223; // 547

    match (layout, code) {
        (ControllerLayout::Nintendo, BTN_EAST | BTN_NORTH) => Some(GamepadButton::A),
        (ControllerLayout::Nintendo, BTN_SOUTH | BTN_WEST) => Some(GamepadButton::B),
        (ControllerLayout::Standard, BTN_SOUTH | BTN_NORTH) => Some(GamepadButton::A),
        (ControllerLayout::Standard, BTN_EAST | BTN_WEST) => Some(GamepadButton::B),
        (_, BTN_START) => Some(GamepadButton::Start),
        (_, BTN_SELECT) => Some(GamepadButton::Select),
        (_, BTN_MODE) => Some(GamepadButton::Pause),
        (_, BTN_DPAD_UP) => Some(GamepadButton::Up),
        (_, BTN_DPAD_DOWN) => Some(GamepadButton::Down),
        (_, BTN_DPAD_LEFT) => Some(GamepadButton::Left),
        (_, BTN_DPAD_RIGHT) => Some(GamepadButton::Right),
        _ => None,
    }
}

/// Cross-platform manager holding an optional live Linux gamepad with hot-plug retry.
pub struct GamepadManager {
    #[cfg(target_os = "linux")]
    backend: Option<linux::LinuxGamepad>,
    #[cfg(target_os = "linux")]
    last_probe: Instant,
    info: Option<ConnectedGamepadInfo>,
    held_buttons: [bool; 9],
}

impl Default for GamepadManager {
    fn default() -> Self {
        Self::new_lazy()
    }
}

impl GamepadManager {
    /// Zero-IO constructor for startup; probes lazily on first dock interaction / poll.
    pub fn new_lazy() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            backend: None,
            #[cfg(target_os = "linux")]
            last_probe: Instant::now()
                .checked_sub(Duration::from_secs(10))
                .unwrap_or_else(Instant::now),
            info: None,
            held_buttons: [false; 9],
        }
    }

    pub fn connected(&self) -> Option<&ConnectedGamepadInfo> {
        self.info.as_ref()
    }

    /// Probe immediately (bounded to once every 1.5s when disconnected) so hot-plugged
    /// controllers appear automatically without restarting Mitsuro.
    pub fn probe_if_needed(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        {
            if self.backend.is_some() {
                return true;
            }
            if self.last_probe.elapsed() < Duration::from_millis(1500) {
                return false;
            }
            self.last_probe = Instant::now();
            if let Some(pad) = linux::LinuxGamepad::try_open() {
                self.info = Some(pad.info().clone());
                self.backend = Some(pad);
                return true;
            }
            false
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Poll all pending controller events without blocking. On disconnect, emits
    /// release events for any held buttons so gameplay never gets stuck.
    pub fn poll(&mut self) -> Vec<GamepadEvent> {
        #[cfg(target_os = "linux")]
        {
            self.probe_if_needed();
            let Some(backend) = self.backend.as_mut() else {
                return Vec::new();
            };
            let mut out = Vec::new();
            let alive = backend.poll(&mut out);
            for ev in &out {
                self.held_buttons[button_slot(ev.button)] = ev.pressed;
            }
            if !alive {
                self.backend = None;
                self.info = None;
                self.last_probe = Instant::now();
                self.release_all_held(&mut out);
            }
            out
        }
        #[cfg(not(target_os = "linux"))]
        {
            Vec::new()
        }
    }

    /// Release all currently held buttons (e.g., when dock loses focus).
    pub fn release_all(&mut self) -> Vec<GamepadEvent> {
        let mut out = Vec::new();
        #[cfg(target_os = "linux")]
        if let Some(backend) = self.backend.as_mut() {
            backend.reset_directions();
        }
        self.release_all_held(&mut out);
        out
    }

    fn release_all_held(&mut self, out: &mut Vec<GamepadEvent>) {
        const ALL: [GamepadButton; 9] = [
            GamepadButton::Up,
            GamepadButton::Down,
            GamepadButton::Left,
            GamepadButton::Right,
            GamepadButton::A,
            GamepadButton::B,
            GamepadButton::Start,
            GamepadButton::Select,
            GamepadButton::Pause,
        ];
        for (idx, btn) in ALL.into_iter().enumerate() {
            if self.held_buttons[idx] {
                self.held_buttons[idx] = false;
                out.push(GamepadEvent {
                    button: btn,
                    pressed: false,
                });
            }
        }
    }
}

const fn button_slot(button: GamepadButton) -> usize {
    match button {
        GamepadButton::Up => 0,
        GamepadButton::Down => 1,
        GamepadButton::Left => 2,
        GamepadButton::Right => 3,
        GamepadButton::A => 4,
        GamepadButton::B => 5,
        GamepadButton::Start => 6,
        GamepadButton::Select => 7,
        GamepadButton::Pause => 8,
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    use super::{
        classify_controller, map_evdev_button, should_ignore_input_device, AxisCalibration,
        ConnectedGamepadInfo, ControllerLayout, DirectionCombiner, GamepadButton, GamepadEvent,
    };

    const EV_KEY: u16 = 0x01;
    const EV_ABS: u16 = 0x03;

    const ABS_X: u16 = 0x00;
    const ABS_Y: u16 = 0x01;
    const ABS_HAT0X: u16 = 0x10;
    const ABS_HAT0Y: u16 = 0x11;

    const BTN_SOUTH: usize = 0x130;
    const BTN_EAST: usize = 0x131;
    const BTN_DPAD_UP: u16 = 0x220;
    const BTN_DPAD_DOWN: u16 = 0x221;
    const BTN_DPAD_LEFT: u16 = 0x222;
    const BTN_DPAD_RIGHT: u16 = 0x223;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct InputId {
        bustype: u16,
        vendor: u16,
        product: u16,
        version: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct InputAbsInfo {
        value: i32,
        minimum: i32,
        maximum: i32,
        fuzz: i32,
        flat: i32,
        resolution: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputEvent {
        tv_sec: libc::time_t,
        tv_usec: libc::suseconds_t,
        ev_type: u16,
        code: u16,
        value: i32,
    }

    // Standard Linux ioctl encodings (asm-generic/ioctl.h):
    // _IOC(READ=2, type, nr, size) = (2 << 30) | (size << 16) | (type << 8) | nr
    const fn ior(ty: u8, nr: u8, size: usize) -> libc::Ioctl {
        ((2u32 << 30) | ((size as u32) << 16) | ((ty as u32) << 8) | (nr as u32)) as libc::Ioctl
    }

    const EVIOCGID: libc::Ioctl = ior(b'E', 0x02, std::mem::size_of::<InputId>());
    const EVIOCGNAME_128: libc::Ioctl = ior(b'E', 0x06, 128);
    const EVIOCGBIT_EV: libc::Ioctl = ior(b'E', 0x20, 8);
    const EVIOCGBIT_KEY: libc::Ioctl = ior(b'E', 0x21, 96);
    const JSIOCGNAME_128: libc::Ioctl = ior(b'j', 0x13, 128);

    const fn eviocgabs(axis: u8) -> libc::Ioctl {
        ior(b'E', 0x40 + axis, std::mem::size_of::<InputAbsInfo>())
    }

    fn test_bit(bytes: &[u8], bit: usize) -> bool {
        let byte_idx = bit / 8;
        let bit_idx = bit % 8;
        bytes
            .get(byte_idx)
            .is_some_and(|b| (b & (1u8 << bit_idx)) != 0)
    }

    fn c_buf_to_string(buf: &[u8]) -> String {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    }

    pub enum LinuxGamepad {
        Evdev(EvdevGamepad),
        Jsdev(JsdevGamepad),
    }

    impl LinuxGamepad {
        pub fn try_open() -> Option<Self> {
            if let Some(ev) = EvdevGamepad::try_open() {
                return Some(Self::Evdev(ev));
            }
            JsdevGamepad::try_open().map(Self::Jsdev)
        }

        pub fn info(&self) -> &ConnectedGamepadInfo {
            match self {
                Self::Evdev(g) => &g.info,
                Self::Jsdev(g) => &g.info,
            }
        }

        pub fn reset_directions(&mut self) {
            match self {
                Self::Evdev(g) => g.dirs = DirectionCombiner::default(),
                Self::Jsdev(g) => g.dirs = DirectionCombiner::default(),
            }
        }

        /// Returns `false` if the controller disconnected.
        pub fn poll(&mut self, out: &mut Vec<GamepadEvent>) -> bool {
            match self {
                Self::Evdev(g) => g.poll(out),
                Self::Jsdev(g) => g.poll(out),
            }
        }
    }

    pub struct EvdevGamepad {
        file: File,
        info: ConnectedGamepadInfo,
        abs_x: AxisCalibration,
        abs_y: AxisCalibration,
        dirs: DirectionCombiner,
    }

    impl EvdevGamepad {
        fn try_open() -> Option<Self> {
            for idx in 0..64 {
                let path = format!("/dev/input/event{idx}");
                let Ok(file) = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&path)
                else {
                    continue;
                };
                if let Some(pad) = Self::inspect(file) {
                    return Some(pad);
                }
            }
            None
        }

        fn inspect(file: File) -> Option<Self> {
            let fd = file.as_raw_fd();
            let mut ev_bits = [0u8; 8];
            let rc = unsafe { libc::ioctl(fd, EVIOCGBIT_EV, ev_bits.as_mut_ptr()) };
            if rc < 0 || !test_bit(&ev_bits, EV_KEY as usize) {
                return None;
            }

            let mut key_bits = [0u8; 96];
            let rc = unsafe { libc::ioctl(fd, EVIOCGBIT_KEY, key_bits.as_mut_ptr()) };
            if rc < 0 {
                return None;
            }
            // Real gamepads advertise standard Linux gamepad face buttons (`BTN_SOUTH` / `BTN_EAST`).
            if !test_bit(&key_bits, BTN_SOUTH) && !test_bit(&key_bits, BTN_EAST) {
                return None;
            }

            let mut name_buf = [0u8; 128];
            let name = if unsafe { libc::ioctl(fd, EVIOCGNAME_128, name_buf.as_mut_ptr()) } >= 0 {
                c_buf_to_string(&name_buf)
            } else {
                String::new()
            };
            if should_ignore_input_device(&name) {
                return None;
            }

            let mut id = InputId::default();
            let vendor = if unsafe { libc::ioctl(fd, EVIOCGID, &mut id as *mut InputId) } >= 0 {
                id.vendor
            } else {
                0
            };

            let read_abs = |axis: u8| -> AxisCalibration {
                let mut abs = InputAbsInfo::default();
                if unsafe { libc::ioctl(fd, eviocgabs(axis), &mut abs as *mut InputAbsInfo) } >= 0 {
                    AxisCalibration::from_bounds(abs.minimum, abs.maximum)
                } else {
                    AxisCalibration::from_bounds(-32_768, 32_767)
                }
            };

            let (label, layout) = classify_controller(&name, vendor);
            Some(Self {
                file,
                info: ConnectedGamepadInfo { label, layout },
                abs_x: read_abs(ABS_X as u8),
                abs_y: read_abs(ABS_Y as u8),
                dirs: DirectionCombiner::default(),
            })
        }

        fn poll(&mut self, out: &mut Vec<GamepadEvent>) -> bool {
            let mut raw = [0u8; std::mem::size_of::<InputEvent>()];
            loop {
                match self.file.read_exact(&mut raw) {
                    Ok(()) => {
                        let ev: InputEvent =
                            unsafe { std::ptr::read_unaligned(raw.as_ptr().cast()) };
                        self.handle_event(ev, out);
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => return true,
                    Err(_) => {
                        self.dirs.release_all(out);
                        return false;
                    }
                }
            }
        }

        fn handle_event(&mut self, ev: InputEvent, out: &mut Vec<GamepadEvent>) {
            match ev.ev_type {
                EV_KEY => {
                    // Ignore key-repeat (value == 2); only react to press (1) / release (0).
                    if ev.value != 0 && ev.value != 1 {
                        return;
                    }
                    let pressed = ev.value == 1;
                    match ev.code {
                        BTN_DPAD_UP => self.dirs.set_dpad(0, pressed, out),
                        BTN_DPAD_DOWN => self.dirs.set_dpad(1, pressed, out),
                        BTN_DPAD_LEFT => self.dirs.set_dpad(2, pressed, out),
                        BTN_DPAD_RIGHT => self.dirs.set_dpad(3, pressed, out),
                        other => {
                            if let Some(button) = map_evdev_button(other, self.info.layout) {
                                out.push(GamepadEvent { button, pressed });
                            }
                        }
                    }
                }
                EV_ABS => match ev.code {
                    ABS_HAT0X => self.dirs.set_hat_x(ev.value, out),
                    ABS_HAT0Y => self.dirs.set_hat_y(ev.value, out),
                    ABS_X => self.dirs.set_stick_x(self.abs_x.direction(ev.value), out),
                    ABS_Y => self.dirs.set_stick_y(self.abs_y.direction(ev.value), out),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    pub struct JsdevGamepad {
        file: File,
        info: ConnectedGamepadInfo,
        dirs: DirectionCombiner,
    }

    impl JsdevGamepad {
        fn try_open() -> Option<Self> {
            for idx in 0..8 {
                let path = format!("/dev/input/js{idx}");
                let Ok(file) = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&path)
                else {
                    continue;
                };
                let mut name_buf = [0u8; 128];
                let name = if unsafe {
                    libc::ioctl(file.as_raw_fd(), JSIOCGNAME_128, name_buf.as_mut_ptr())
                } >= 0
                {
                    c_buf_to_string(&name_buf)
                } else {
                    String::new()
                };
                if should_ignore_input_device(&name) {
                    continue;
                }
                let (label, layout) = classify_controller(&name, 0);
                return Some(Self {
                    file,
                    info: ConnectedGamepadInfo { label, layout },
                    dirs: DirectionCombiner::default(),
                });
            }
            None
        }

        fn poll(&mut self, out: &mut Vec<GamepadEvent>) -> bool {
            let mut buf = [0u8; 8];
            loop {
                match self.file.read_exact(&mut buf) {
                    Ok(()) => {
                        let value = i16::from_le_bytes([buf[4], buf[5]]);
                        let ev_type = buf[6] & !0x80;
                        let number = buf[7];
                        match ev_type {
                            1 => {
                                let pressed = value != 0;
                                let button = match (self.info.layout, number) {
                                    (ControllerLayout::Nintendo, 1 | 2) => Some(GamepadButton::A),
                                    (ControllerLayout::Nintendo, 0 | 3) => Some(GamepadButton::B),
                                    (ControllerLayout::Nintendo, 8) => Some(GamepadButton::Select),
                                    (ControllerLayout::Nintendo, 9) => Some(GamepadButton::Start),
                                    (ControllerLayout::Nintendo, 10) => Some(GamepadButton::Pause),
                                    (ControllerLayout::Standard, 0 | 3) => Some(GamepadButton::A),
                                    (ControllerLayout::Standard, 1 | 2) => Some(GamepadButton::B),
                                    (ControllerLayout::Standard, 6 | 8) => {
                                        Some(GamepadButton::Select)
                                    }
                                    (ControllerLayout::Standard, 7 | 9) => {
                                        Some(GamepadButton::Start)
                                    }
                                    (ControllerLayout::Standard, 10) => Some(GamepadButton::Pause),
                                    _ => None,
                                };
                                if let Some(button) = button {
                                    out.push(GamepadEvent { button, pressed });
                                }
                            }
                            2 => {
                                const THRESHOLD: i16 = 12_000;
                                let dir = if value < -THRESHOLD {
                                    -1
                                } else if value > THRESHOLD {
                                    1
                                } else {
                                    0
                                };
                                match number {
                                    0 => self.dirs.set_stick_x(dir, out),
                                    1 => self.dirs.set_stick_y(dir, out),
                                    4 | 6 => self.dirs.set_hat_x(i32::from(dir), out),
                                    5 | 7 => self.dirs.set_hat_y(i32::from(dir), out),
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => return true,
                    Err(_) => {
                        self.dirs.release_all(out);
                        return false;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_nintendo_pro_controller_and_maps_physical_ab_layout() {
        let (label, layout) = classify_controller("Nintendo Co., Ltd. Pro Controller", 0x057e);
        assert_eq!(label, "Pro Controller");
        assert_eq!(layout, ControllerLayout::Nintendo);

        // Nintendo physical A = BTN_EAST (0x131), physical B = BTN_SOUTH (0x130).
        assert_eq!(map_evdev_button(0x131, layout), Some(GamepadButton::A));
        assert_eq!(map_evdev_button(0x130, layout), Some(GamepadButton::B));
        assert_eq!(map_evdev_button(0x13b, layout), Some(GamepadButton::Start));
        assert_eq!(map_evdev_button(0x13a, layout), Some(GamepadButton::Select));
        assert_eq!(map_evdev_button(0x13c, layout), Some(GamepadButton::Pause));
    }

    #[test]
    fn classifies_xbox_and_dualsense_with_standard_layout() {
        let (xbox_label, xbox_layout) = classify_controller("Microsoft X-Box One pad", 0x045e);
        assert_eq!(xbox_label, "Xbox Pad");
        assert_eq!(xbox_layout, ControllerLayout::Standard);
        assert_eq!(map_evdev_button(0x130, xbox_layout), Some(GamepadButton::A));
        assert_eq!(map_evdev_button(0x131, xbox_layout), Some(GamepadButton::B));

        let (ps_label, ps_layout) =
            classify_controller("Sony DualSense Wireless Controller", 0x054c);
        assert_eq!(ps_label, "DualSense");
        assert_eq!(ps_layout, ControllerLayout::Standard);
    }

    #[test]
    fn ignores_imu_and_virtual_mouse_devices() {
        assert!(should_ignore_input_device(
            "Nintendo Co., Ltd. Pro Controller (IMU)"
        ));
        assert!(should_ignore_input_device("libvirtualhid Mouse (Absolute)"));
        assert!(!should_ignore_input_device(
            "Nintendo Co., Ltd. Pro Controller"
        ));
    }

    #[test]
    fn direction_combiner_keeps_dpad_held_when_stick_centers() {
        let mut dirs = DirectionCombiner::default();
        let mut out = Vec::new();

        dirs.set_hat_x(-1, &mut out);
        assert_eq!(
            out,
            vec![GamepadEvent {
                button: GamepadButton::Left,
                pressed: true
            }]
        );
        out.clear();

        // Stick moves left then centers: D-pad is still held, so Left must NOT release.
        dirs.set_stick_x(-1, &mut out);
        dirs.set_stick_x(0, &mut out);
        assert!(out.is_empty());

        // Releasing D-pad now cleanly releases Left.
        dirs.set_hat_x(0, &mut out);
        assert_eq!(
            out,
            vec![GamepadEvent {
                button: GamepadButton::Left,
                pressed: false
            }]
        );
    }

    #[test]
    fn axis_calibration_handles_centered_and_unsigned_ranges() {
        let signed = AxisCalibration::from_bounds(-32_768, 32_767);
        assert_eq!(signed.direction(0), 0);
        assert_eq!(signed.direction(5_000), 0);
        assert_eq!(signed.direction(20_000), 1);
        assert_eq!(signed.direction(-20_000), -1);

        let unsigned = AxisCalibration::from_bounds(0, 255);
        assert_eq!(unsigned.direction(128), 0);
        assert_eq!(unsigned.direction(140), 0);
        assert_eq!(unsigned.direction(240), 1);
        assert_eq!(unsigned.direction(10), -1);
    }
}
