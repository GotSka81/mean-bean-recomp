//! Keyboard (P1 + P2) and dual-backend controller support for Mega Drive pads plus
//! menu navigation on the ROM locator, network menus, Pause Menu, and Video Menu.
//!
//! Backends:
//! 1. Bevy 0.19 `Gamepad` (`bevy_gilrs`) on Windows, macOS, and Linux.
//! 2. Zero-dependency Linux `/dev/input/js*` (`joydev`) direct reader with sysfs
//!    `capabilities/{abs,key}` decoding so controllers rejected or left unmapped by
//!    `gilrs` / `evdev` on Linux (CachyOS, Arch, Ubuntu, SteamOS) work out of the box.

#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};

use bevy::prelude::*;

use crate::netmenu::Input as MenuInput;
use crate::pad;
use crate::pausemenu::PauseMenuInput;
use crate::videomenu::VideoMenuInput;

/// Keyboard mapping for Player 1 (preserved from upstream: Arrows, Z/X/C, Enter).
pub const P1_KEYS: [(KeyCode, u8); 8] = [
    (KeyCode::ArrowUp, pad::UP),
    (KeyCode::ArrowDown, pad::DOWN),
    (KeyCode::ArrowLeft, pad::LEFT),
    (KeyCode::ArrowRight, pad::RIGHT),
    (KeyCode::KeyZ, pad::A),
    (KeyCode::KeyX, pad::B),
    (KeyCode::KeyC, pad::C),
    (KeyCode::Enter, pad::START),
];

/// Keyboard mapping for Player 2 local versus (WASD, J/K/L, Right Shift).
pub const P2_KEYS: [(KeyCode, u8); 8] = [
    (KeyCode::KeyW, pad::UP),
    (KeyCode::KeyS, pad::DOWN),
    (KeyCode::KeyA, pad::LEFT),
    (KeyCode::KeyD, pad::RIGHT),
    (KeyCode::KeyJ, pad::A),
    (KeyCode::KeyK, pad::B),
    (KeyCode::KeyL, pad::C),
    (KeyCode::ShiftRight, pad::START),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamepadLayout {
    /// South = A (CCW), East = B (CW), West = C, Start = Start
    Modern,
    /// West = A, South = B, East = C (classic 3-button Mega Drive / 8BitDo M30 row)
    Genesis,
    /// L1 = A (CCW), R1 = B (CW), South = C (competitive Puyo shoulders)
    Shoulders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GamepadMap {
    pub a: GamepadButton,
    pub b: GamepadButton,
    pub c: GamepadButton,
    pub start: GamepadButton,
    pub fullscreen: GamepadButton,
}

impl GamepadLayout {
    pub fn map(self) -> GamepadMap {
        match self {
            GamepadLayout::Modern => GamepadMap {
                a: GamepadButton::South,
                b: GamepadButton::East,
                c: GamepadButton::West,
                start: GamepadButton::Start,
                fullscreen: GamepadButton::Select,
            },
            GamepadLayout::Genesis => GamepadMap {
                a: GamepadButton::West,
                b: GamepadButton::South,
                c: GamepadButton::East,
                start: GamepadButton::Start,
                fullscreen: GamepadButton::Select,
            },
            GamepadLayout::Shoulders => GamepadMap {
                a: GamepadButton::LeftTrigger,
                b: GamepadButton::RightTrigger,
                c: GamepadButton::South,
                start: GamepadButton::Start,
                fullscreen: GamepadButton::Select,
            },
        }
    }
}

#[derive(Resource, Clone, Debug)]
pub struct InputConfig {
    pub layout: GamepadLayout,
    pub custom_map: GamepadMap,
    pub deadzone: f32,
    pub use_left_stick: bool,
    pub menu_gamepad_nav: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            layout: GamepadLayout::Modern,
            custom_map: GamepadMap {
                a: GamepadButton::South,
                b: GamepadButton::East,
                c: GamepadButton::West,
                start: GamepadButton::Start,
                fullscreen: GamepadButton::Select,
            },
            deadzone: 0.35,
            use_left_stick: true,
            menu_gamepad_nav: true,
        }
    }
}

/// Tracks dynamically claimed Player 1 / Player 2 controllers so ghost sensor devices
/// (e.g. Linux DualSense Motion Sensors / Touchpad) never block the real controller.
#[derive(Resource, Default, Debug)]
pub struct ActiveGamepads {
    pub p1: Option<Entity>,
    pub p2: Option<Entity>,
    pub joy_p1: Option<usize>,
    pub joy_p2: Option<usize>,
    pub detected_count: usize,
}

/// Edge-detector for Left Analog Stick and Linux `joydev` menu navigation.
#[derive(Resource, Default, Debug)]
pub struct MenuStickState {
    pub prev_x: i8,
    pub prev_y: i8,
    pub prev_joy_menu: u16,
    pub prev_joy_pause: bool,
}

/// Returns true when a Linux/OS input entity is a non-gameplay sensor or touchpad rather
/// than an actual controller.
pub fn is_sensor_device(name: Option<&str>) -> bool {
    let Some(raw) = name else { return false };
    let lower = raw.to_ascii_lowercase();
    lower.contains("motion sensor")
        || lower.contains("touchpad")
        || lower.contains("accelerometer")
        || lower.contains("gyroscope")
        || lower.contains("imu")
}

/// Decoded kernel `joydev` axis and button indices derived from
/// `/sys/class/input/jsN/device/capabilities/{abs,key}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoyMapping {
    pub abs_x: Option<u8>,
    pub abs_y: Option<u8>,
    pub hat_x: Option<u8>,
    pub hat_y: Option<u8>,
    pub btn_south: Option<u8>,
    pub btn_east: Option<u8>,
    pub btn_west: Option<u8>,
    pub btn_north: Option<u8>,
    pub btn_c: Option<u8>,
    pub btn_tl: Option<u8>,
    pub btn_tr: Option<u8>,
    pub btn_tl2: Option<u8>,
    pub btn_tr2: Option<u8>,
    pub btn_select: Option<u8>,
    pub btn_start: Option<u8>,
    pub btn_mode: Option<u8>,
    pub btn_dpad_up: Option<u8>,
    pub btn_dpad_down: Option<u8>,
    pub btn_dpad_left: Option<u8>,
    pub btn_dpad_right: Option<u8>,
}

/// Parses a Linux sysfs hex capability bitmap (most-significant word first) into
/// least-significant-word-first `u64` chunks.
pub fn parse_sysfs_bitmap(text: &str) -> Vec<u64> {
    let mut words: Vec<u64> = text
        .split_whitespace()
        .map(|w| u64::from_str_radix(w, 16).unwrap_or(0))
        .collect();
    words.reverse();
    words
}

fn bitmap_has_bit(words_lsb: &[u64], word_bits: usize, bit: usize) -> bool {
    let w = bit / word_bits;
    let b = bit % word_bits;
    words_lsb.get(w).is_some_and(|&word| (word & (1u64 << b)) != 0)
}

/// Replicates Linux `drivers/input/joydev.c` axis/button numbering from sysfs capability
/// bitmaps, with sensible fallbacks for generic HID pads that use `BTN_JOYSTICK` codes.
pub fn build_joy_mapping(
    name: &str,
    abs_text: Option<&str>,
    key_text: Option<&str>,
    word_bits: usize,
) -> JoyMapping {
    let mut map = JoyMapping {
        abs_x: None,
        abs_y: None,
        hat_x: None,
        hat_y: None,
        btn_south: None,
        btn_east: None,
        btn_west: None,
        btn_north: None,
        btn_c: None,
        btn_tl: None,
        btn_tr: None,
        btn_tl2: None,
        btn_tr2: None,
        btn_select: None,
        btn_start: None,
        btn_mode: None,
        btn_dpad_up: None,
        btn_dpad_down: None,
        btn_dpad_left: None,
        btn_dpad_right: None,
    };

    if let Some(abs) = abs_text {
        let words = parse_sysfs_bitmap(abs);
        let mut idx = 0u8;
        for code in 0..64usize {
            if bitmap_has_bit(&words, word_bits, code) {
                match code {
                    0x00 => map.abs_x = Some(idx),
                    0x01 => map.abs_y = Some(idx),
                    0x10 => map.hat_x = Some(idx),
                    0x11 => map.hat_y = Some(idx),
                    _ => {}
                }
                idx = idx.saturating_add(1);
            }
        }
    }
    if map.abs_x.is_none() && map.abs_y.is_none() {
        map.abs_x = Some(0);
        map.abs_y = Some(1);
        if map.hat_x.is_none() && map.hat_y.is_none() {
            map.hat_x = Some(6);
            map.hat_y = Some(7);
        }
    }

    if let Some(key) = key_text {
        let words = parse_sysfs_bitmap(key);
        let mut idx = 0u8;
        for code in (0x120..=0x2FFusize).chain(0x100..0x120usize) {
            if bitmap_has_bit(&words, word_bits, code) {
                match code {
                    0x130 => map.btn_south = Some(idx),
                    0x131 => map.btn_east = Some(idx),
                    0x132 => map.btn_c = Some(idx),
                    0x133 => map.btn_north = Some(idx),
                    0x134 => map.btn_west = Some(idx),
                    0x136 => map.btn_tl = Some(idx),
                    0x137 => map.btn_tr = Some(idx),
                    0x138 => map.btn_tl2 = Some(idx),
                    0x139 => map.btn_tr2 = Some(idx),
                    0x13A => map.btn_select = Some(idx),
                    0x13B => map.btn_start = Some(idx),
                    0x13C => map.btn_mode = Some(idx),
                    0x220 => map.btn_dpad_up = Some(idx),
                    0x221 => map.btn_dpad_down = Some(idx),
                    0x222 => map.btn_dpad_left = Some(idx),
                    0x223 => map.btn_dpad_right = Some(idx),
                    _ => {}
                }
                idx = idx.saturating_add(1);
            }
        }
    }

    // Xbox / XInput drivers assign 0x133 (BTN_X) to physical West and 0x134 (BTN_Y) to North.
    let lower = name.to_ascii_lowercase();
    if lower.contains("xbox")
        || lower.contains("x-box")
        || lower.contains("360")
        || lower.contains("xinput")
        || lower.contains("8bitdo")
        || lower.contains("generic x-box")
    {
        std::mem::swap(&mut map.btn_north, &mut map.btn_west);
    }

    // Generic USB HID pads using BTN_JOYSTICK (0x120..0x129) instead of BTN_GAMEPAD (0x130..)
    if map.btn_south.is_none() {
        map.btn_south = Some(0);
        map.btn_east = Some(1);
        map.btn_west = Some(2);
        map.btn_north = Some(3);
        map.btn_tl = Some(4);
        map.btn_tr = Some(5);
        map.btn_select = Some(6);
        map.btn_start = Some(7);
        map.btn_mode = Some(8);
    }

    map
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
struct JoySlot {
    connected: bool,
    mapping: JoyMapping,
    buttons: [bool; 32],
    axes: [i16; 16],
}

#[cfg(target_os = "linux")]
impl JoySlot {
    fn pressed(&self, idx: Option<u8>) -> bool {
        idx.and_then(|i| self.buttons.get(i as usize).copied()).unwrap_or(false)
    }

    fn axis(&self, idx: Option<u8>) -> i16 {
        idx.and_then(|i| self.axes.get(i as usize).copied()).unwrap_or(0)
    }

    fn button_pressed(&self, btn: GamepadButton) -> bool {
        let m = &self.mapping;
        match btn {
            GamepadButton::South => self.pressed(m.btn_south),
            GamepadButton::East => self.pressed(m.btn_east),
            GamepadButton::West => self.pressed(m.btn_west),
            GamepadButton::North => self.pressed(m.btn_north),
            GamepadButton::C => self.pressed(m.btn_c),
            GamepadButton::LeftTrigger => self.pressed(m.btn_tl),
            GamepadButton::RightTrigger => self.pressed(m.btn_tr),
            GamepadButton::LeftTrigger2 => self.pressed(m.btn_tl2),
            GamepadButton::RightTrigger2 => self.pressed(m.btn_tr2),
            GamepadButton::Select => self.pressed(m.btn_select),
            GamepadButton::Start => self.pressed(m.btn_start),
            GamepadButton::Mode => self.pressed(m.btn_mode),
            GamepadButton::DPadUp => self.pressed(m.btn_dpad_up) || self.axis(m.hat_y) < -10_000,
            GamepadButton::DPadDown => self.pressed(m.btn_dpad_down) || self.axis(m.hat_y) > 10_000,
            GamepadButton::DPadLeft => self.pressed(m.btn_dpad_left) || self.axis(m.hat_x) < -10_000,
            GamepadButton::DPadRight => self.pressed(m.btn_dpad_right) || self.axis(m.hat_x) > 10_000,
            _ => false,
        }
    }

    fn pad_bits(&self, cfg: &InputConfig) -> u8 {
        let mut bits = 0u8;
        let map = cfg.custom_map;

        if self.button_pressed(GamepadButton::DPadUp) {
            bits |= pad::UP;
        }
        if self.button_pressed(GamepadButton::DPadDown) {
            bits |= pad::DOWN;
        }
        if self.button_pressed(GamepadButton::DPadLeft) {
            bits |= pad::LEFT;
        }
        if self.button_pressed(GamepadButton::DPadRight) {
            bits |= pad::RIGHT;
        }

        if cfg.use_left_stick {
            let thresh = (cfg.deadzone.clamp(0.10, 0.85) * 32767.0) as i16;
            let sx = self.axis(self.mapping.abs_x);
            let sy = self.axis(self.mapping.abs_y);
            if sx < -thresh {
                bits |= pad::LEFT;
            } else if sx > thresh {
                bits |= pad::RIGHT;
            }
            // Linux joydev Y-axis: negative = UP, positive = DOWN
            if sy < -thresh {
                bits |= pad::UP;
            } else if sy > thresh {
                bits |= pad::DOWN;
            }
        }

        if self.button_pressed(map.a) {
            bits |= pad::A;
        }
        if self.button_pressed(map.b) {
            bits |= pad::B;
        }
        if self.button_pressed(map.c) || self.button_pressed(GamepadButton::C) {
            bits |= pad::C;
        }
        if self.button_pressed(map.start) {
            bits |= pad::START;
        }
        bits
    }

    fn menu_mask(&self, cfg: &InputConfig) -> u16 {
        let mut mask = 0u16;
        let thresh = (cfg.deadzone.clamp(0.20, 0.85) * 32767.0) as i16;
        let sx = if cfg.use_left_stick { self.axis(self.mapping.abs_x) } else { 0 };
        let sy = if cfg.use_left_stick { self.axis(self.mapping.abs_y) } else { 0 };

        if self.button_pressed(GamepadButton::DPadUp) || sy < -thresh {
            mask |= 1 << 0;
        }
        if self.button_pressed(GamepadButton::DPadDown) || sy > thresh {
            mask |= 1 << 1;
        }
        if self.button_pressed(GamepadButton::DPadLeft) || sx < -thresh {
            mask |= 1 << 2;
        }
        if self.button_pressed(GamepadButton::DPadRight) || sx > thresh {
            mask |= 1 << 3;
        }
        if self.button_pressed(GamepadButton::South) || self.button_pressed(GamepadButton::Start) {
            mask |= 1 << 4;
        }
        if self.button_pressed(GamepadButton::East) {
            mask |= 1 << 5;
        }
        if self.button_pressed(GamepadButton::Select) || self.button_pressed(GamepadButton::Mode) {
            mask |= 1 << 6;
        }
        mask
    }
}

/// Zero-dependency Linux `/dev/input/js*` background reader resource (no-op on Windows/macOS).
#[derive(Resource, Default)]
pub struct LinuxJoydev {
    #[cfg(target_os = "linux")]
    slots: Arc<Mutex<Vec<Option<JoySlot>>>>,
}

impl LinuxJoydev {
    /// Starts the Linux `/dev/input/js0..js7` hot-plug scanner thread.
    pub fn start() -> Self {
        #[cfg(target_os = "linux")]
        {
            let slots: Arc<Mutex<Vec<Option<JoySlot>>>> = Arc::new(Mutex::new(vec![None; 8]));
            let scanner_slots = Arc::clone(&slots);
            let _ = std::thread::Builder::new()
                .name("joydev-scan".into())
                .spawn(move || linux_joydev_scanner(scanner_slots));
            Self { slots }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::default()
        }
    }

    pub fn device_count(&self) -> usize {
        #[cfg(target_os = "linux")]
        {
            self.slots
                .lock()
                .map(|g| g.iter().filter(|s| s.as_ref().is_some_and(|d| d.connected)).count())
                .unwrap_or(0)
        }
        #[cfg(not(target_os = "linux"))]
        {
            0
        }
    }

    fn read_pad_bits(&self, cfg: &InputConfig, active: &mut ActiveGamepads) -> [u8; 2] {
        #[cfg(target_os = "linux")]
        {
            let mut out = [0u8; 2];
            let Ok(guard) = self.slots.lock() else {
                return out;
            };
            if let Some(idx) = active.joy_p1
                && !guard.get(idx).and_then(|s| s.as_ref()).is_some_and(|d| d.connected)
            {
                active.joy_p1 = None;
            }
            if let Some(idx) = active.joy_p2
                && !guard.get(idx).and_then(|s| s.as_ref()).is_some_and(|d| d.connected)
            {
                active.joy_p2 = None;
            }

            let mut live: Vec<(usize, u8)> = Vec::new();
            for (idx, slot) in guard.iter().enumerate() {
                let Some(dev) = slot.as_ref().filter(|d| d.connected) else {
                    continue;
                };
                let bits = dev.pad_bits(cfg);
                if bits != 0 {
                    if active.joy_p1.is_none() {
                        active.joy_p1 = Some(idx);
                    } else if active.joy_p1 != Some(idx) && active.joy_p2.is_none() {
                        active.joy_p2 = Some(idx);
                    }
                }
                live.push((idx, bits));
            }
            for (idx, bits) in live {
                if active.joy_p1 == Some(idx) {
                    out[0] |= bits;
                } else if active.joy_p2 == Some(idx) {
                    out[1] |= bits;
                } else if active.joy_p1.is_none() {
                    out[0] |= bits;
                }
            }
            out
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cfg, active);
            [0, 0]
        }
    }

    fn menu_mask(&self, cfg: &InputConfig) -> u16 {
        #[cfg(target_os = "linux")]
        {
            let Ok(guard) = self.slots.lock() else {
                return 0;
            };
            guard
                .iter()
                .flatten()
                .filter(|d| d.connected)
                .fold(0u16, |acc, d| acc | d.menu_mask(cfg))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = cfg;
            0
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_joydev_scanner(slots: Arc<Mutex<Vec<Option<JoySlot>>>>) {
    use std::io::Read;
    use std::time::Duration;

    let verbose = std::env::var_os("MBM_INPUT_LOG").is_some();
    let word_bits = usize::BITS as usize;

    loop {
        for idx in 0..8usize {
            let already_open = slots
                .lock()
                .map(|g| g[idx].as_ref().is_some_and(|d| d.connected))
                .unwrap_or(true);
            if already_open {
                continue;
            }
            let dev_path = format!("/dev/input/js{idx}");
            let Ok(mut file) = std::fs::File::open(&dev_path) else {
                continue;
            };

            let name = std::fs::read_to_string(format!("/sys/class/input/js{idx}/device/name"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| format!("Linux Joystick {idx}"));
            if is_sensor_device(Some(&name)) {
                if verbose {
                    eprintln!("[controller/js] ignoring sensor device: {name} ({dev_path})");
                }
                continue;
            }

            let abs_caps =
                std::fs::read_to_string(format!("/sys/class/input/js{idx}/device/capabilities/abs"))
                    .ok();
            let key_caps =
                std::fs::read_to_string(format!("/sys/class/input/js{idx}/device/capabilities/key"))
                    .ok();
            let mapping = build_joy_mapping(&name, abs_caps.as_deref(), key_caps.as_deref(), word_bits);
            eprintln!("[controller/js] connected {dev_path}: {name}");

            if let Ok(mut guard) = slots.lock() {
                guard[idx] = Some(JoySlot {
                    connected: true,
                    mapping,
                    buttons: [false; 32],
                    axes: [0; 16],
                });
            }

            let reader_slots = Arc::clone(&slots);
            let dev_label = name.clone();
            let _ = std::thread::Builder::new()
                .name(format!("joydev-{idx}"))
                .spawn(move || {
                    let mut buf = [0u8; 8];
                    while file.read_exact(&mut buf).is_ok() {
                        let value = i16::from_ne_bytes([buf[4], buf[5]]);
                        let ev_type = buf[6] & 0x7F;
                        let is_init = (buf[6] & 0x80) != 0;
                        let number = buf[7] as usize;
                        if let Ok(mut guard) = reader_slots.lock()
                            && let Some(slot) = guard[idx].as_mut()
                        {
                            match ev_type {
                                0x01 if number < slot.buttons.len() => {
                                    slot.buttons[number] = value != 0;
                                    if verbose && !is_init && value != 0 {
                                        eprintln!("[input/js{idx}] {dev_label}: button {number} pressed");
                                    }
                                }
                                0x02 if number < slot.axes.len() => {
                                    slot.axes[number] = value;
                                    if verbose && !is_init && value.abs() > 16_000 {
                                        eprintln!("[input/js{idx}] {dev_label}: axis {number}={value}");
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if let Ok(mut guard) = reader_slots.lock()
                        && let Some(slot) = guard[idx].as_mut()
                    {
                        slot.connected = false;
                    }
                });
        }
        std::thread::sleep(Duration::from_millis(1200));
    }
}

/// Logs newly connected gamepads to stderr (and optional live input events with `MBM_INPUT_LOG=1`).
pub fn log_connected_gamepads(
    added: Query<(Entity, &Gamepad, Option<&Name>), Added<Gamepad>>,
    all: Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: Res<LinuxJoydev>,
    mut active: ResMut<ActiveGamepads>,
) {
    for (entity, _gp, name) in &added {
        let label = name.map(Name::as_str).unwrap_or("Unknown Gamepad");
        if is_sensor_device(Some(label)) {
            eprintln!("[controller] ignoring sensor device: {label} ({entity:?})");
        } else {
            eprintln!("[controller] detected via Bevy: {label} ({entity:?})");
        }
    }

    let real_pads: Vec<Entity> = all
        .iter()
        .filter(|(_, _, name)| !is_sensor_device(name.map(Name::as_str)))
        .map(|(e, _, _)| e)
        .collect();

    active.detected_count = real_pads.len().max(joydev.device_count());
    if let Some(p1) = active.p1
        && !real_pads.contains(&p1)
    {
        active.p1 = None;
    }
    if let Some(p2) = active.p2
        && !real_pads.contains(&p2)
    {
        active.p2 = None;
    }

    if std::env::var_os("MBM_INPUT_LOG").is_some() {
        for (entity, gp, name) in &all {
            let pressed: Vec<GamepadButton> = gp.get_pressed().copied().collect();
            let stick = gp.left_stick();
            if !pressed.is_empty() || stick.length() > 0.35 {
                let label = name.map(Name::as_str).unwrap_or("Gamepad");
                eprintln!(
                    "[input/bevy] {label} ({entity:?}): buttons={pressed:?} stick=({:.2},{:.2})",
                    stick.x, stick.y
                );
            }
        }
    }
}

fn keyboard_bits(keys: &ButtonInput<KeyCode>, map: &[(KeyCode, u8)]) -> u8 {
    map.iter().filter(|(k, _)| keys.pressed(*k)).fold(0, |acc, (_, b)| acc | b)
}

/// Converts a single Bevy 0.19 `Gamepad` component into the 8-bit Mega Drive pad bitmask.
pub fn gamepad_bits(gp: &Gamepad, cfg: &InputConfig) -> u8 {
    let mut bits = 0u8;
    let map = cfg.custom_map;

    if gp.pressed(GamepadButton::DPadUp) {
        bits |= pad::UP;
    }
    if gp.pressed(GamepadButton::DPadDown) {
        bits |= pad::DOWN;
    }
    if gp.pressed(GamepadButton::DPadLeft) {
        bits |= pad::LEFT;
    }
    if gp.pressed(GamepadButton::DPadRight) {
        bits |= pad::RIGHT;
    }

    if cfg.use_left_stick {
        let dz = cfg.deadzone.clamp(0.10, 0.85);
        let stick = gp.left_stick();
        if stick.x < -dz {
            bits |= pad::LEFT;
        } else if stick.x > dz {
            bits |= pad::RIGHT;
        }
        if stick.y > dz {
            bits |= pad::UP;
        } else if stick.y < -dz {
            bits |= pad::DOWN;
        }
    }

    if gp.pressed(map.a) {
        bits |= pad::A;
    }
    if gp.pressed(map.b) {
        bits |= pad::B;
    }
    if gp.pressed(map.c) || gp.pressed(GamepadButton::C) {
        bits |= pad::C;
    }
    if gp.pressed(map.start) {
        bits |= pad::START;
    }
    bits
}

/// Reads both Player 1 and Player 2 Mega Drive pads from keyboard + Bevy Gamepads +
/// Linux `/dev/input/js*` fallback.
pub fn read_pads(
    keys: &ButtonInput<KeyCode>,
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: &LinuxJoydev,
    cfg: &InputConfig,
    active: &mut ActiveGamepads,
) -> [u8; 2] {
    let mut pads = [
        keyboard_bits(keys, &P1_KEYS),
        keyboard_bits(keys, &P2_KEYS),
    ];

    let mut real: Vec<(Entity, u8)> = Vec::new();
    for (entity, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        let bits = gamepad_bits(gp, cfg);
        if bits != 0 {
            if active.p1.is_none() {
                active.p1 = Some(entity);
            } else if active.p1 != Some(entity) && active.p2.is_none() {
                active.p2 = Some(entity);
            }
        }
        real.push((entity, bits));
    }

    for (entity, bits) in &real {
        if active.p1 == Some(*entity) {
            pads[0] |= *bits;
        } else if active.p2 == Some(*entity) {
            pads[1] |= *bits;
        } else if active.p1.is_none() {
            pads[0] |= *bits;
        }
    }

    let joy_pads = joydev.read_pad_bits(cfg, active);
    pads[0] |= joy_pads[0];
    pads[1] |= joy_pads[1];
    pads
}

/// Reads edge-triggered Left Stick directions across all non-sensor Bevy gamepads.
fn poll_menu_stick(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    cfg: &InputConfig,
    stick_state: &mut MenuStickState,
) -> (i8, i8) {
    if !cfg.use_left_stick {
        stick_state.prev_x = 0;
        stick_state.prev_y = 0;
        return (0, 0);
    }
    let dz = cfg.deadzone.clamp(0.20, 0.85);
    let mut cur_x: i8 = 0;
    let mut cur_y: i8 = 0;
    for (_, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        let s = gp.left_stick();
        if s.x < -dz {
            cur_x = -1;
        } else if s.x > dz {
            cur_x = 1;
        }
        if s.y > dz {
            cur_y = 1;
        } else if s.y < -dz {
            cur_y = -1;
        }
    }
    let edge_x = if cur_x != 0 && cur_x != stick_state.prev_x { cur_x } else { 0 };
    let edge_y = if cur_y != 0 && cur_y != stick_state.prev_y { cur_y } else { 0 };
    stick_state.prev_x = cur_x;
    stick_state.prev_y = cur_y;
    (edge_x, edge_y)
}

fn poll_joydev_menu_fresh(
    joydev: &LinuxJoydev,
    cfg: &InputConfig,
    stick_state: &mut MenuStickState,
) -> u16 {
    let cur = joydev.menu_mask(cfg);
    let fresh = cur & !stick_state.prev_joy_menu;
    stick_state.prev_joy_menu = cur;
    fresh
}

/// True when any real controller just pressed Select/Back/Mode to open the Pause Menu.
pub fn gamepad_pause_pressed(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: &LinuxJoydev,
    cfg: &InputConfig,
    stick_state: &mut MenuStickState,
) -> bool {
    if !cfg.menu_gamepad_nav {
        return false;
    }
    let joy_mask = joydev.menu_mask(cfg);
    let joy_pause_now = (joy_mask & (1 << 6)) != 0;
    let joy_pause_fresh = joy_pause_now && !stick_state.prev_joy_pause;
    stick_state.prev_joy_pause = joy_pause_now;
    stick_state.prev_joy_menu = joy_mask;

    for (_, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        if gp.just_pressed(GamepadButton::Select) || gp.just_pressed(GamepadButton::Mode) {
            return true;
        }
    }
    joy_pause_fresh
}

/// Translates fresh gamepad presses (D-pad, left stick, face buttons) into ROM/NetMenu inputs.
pub fn gamepad_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: &LinuxJoydev,
    cfg: &InputConfig,
    stick_state: &mut MenuStickState,
) -> Vec<MenuInput> {
    if !cfg.menu_gamepad_nav {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (_, sy) = poll_menu_stick(gamepads, cfg, stick_state);
    if sy > 0 {
        out.push(MenuInput::Up);
    } else if sy < 0 {
        out.push(MenuInput::Down);
    }
    for (_, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        if gp.just_pressed(GamepadButton::DPadUp) {
            out.push(MenuInput::Up);
        }
        if gp.just_pressed(GamepadButton::DPadDown) {
            out.push(MenuInput::Down);
        }
        if gp.just_pressed(GamepadButton::South) || gp.just_pressed(GamepadButton::Start) {
            out.push(MenuInput::Confirm);
        }
        if gp.just_pressed(GamepadButton::East) {
            out.push(MenuInput::Back);
        }
    }

    let joy_fresh = poll_joydev_menu_fresh(joydev, cfg, stick_state);
    if out.is_empty() && joy_fresh != 0 {
        if (joy_fresh & (1 << 0)) != 0 {
            out.push(MenuInput::Up);
        }
        if (joy_fresh & (1 << 1)) != 0 {
            out.push(MenuInput::Down);
        }
        if (joy_fresh & (1 << 4)) != 0 {
            out.push(MenuInput::Confirm);
        }
        if (joy_fresh & (1 << 5)) != 0 {
            out.push(MenuInput::Back);
        }
    }
    out
}

/// Translates fresh gamepad presses into ESC Pause Menu inputs.
pub fn gamepad_pause_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: &LinuxJoydev,
    cfg: &InputConfig,
    stick_state: &mut MenuStickState,
) -> Vec<PauseMenuInput> {
    if !cfg.menu_gamepad_nav {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (_, sy) = poll_menu_stick(gamepads, cfg, stick_state);
    if sy > 0 {
        out.push(PauseMenuInput::Up);
    } else if sy < 0 {
        out.push(PauseMenuInput::Down);
    }
    for (_, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        if gp.just_pressed(GamepadButton::DPadUp) {
            out.push(PauseMenuInput::Up);
        }
        if gp.just_pressed(GamepadButton::DPadDown) {
            out.push(PauseMenuInput::Down);
        }
        if gp.just_pressed(GamepadButton::South) || gp.just_pressed(GamepadButton::Start) {
            out.push(PauseMenuInput::Confirm);
        }
        if gp.just_pressed(GamepadButton::East)
            || gp.just_pressed(GamepadButton::Select)
            || gp.just_pressed(GamepadButton::Mode)
        {
            out.push(PauseMenuInput::Back);
        }
    }

    let joy_fresh = poll_joydev_menu_fresh(joydev, cfg, stick_state);
    stick_state.prev_joy_pause = (stick_state.prev_joy_menu & (1 << 6)) != 0;
    if out.is_empty() && joy_fresh != 0 {
        if (joy_fresh & (1 << 0)) != 0 {
            out.push(PauseMenuInput::Up);
        }
        if (joy_fresh & (1 << 1)) != 0 {
            out.push(PauseMenuInput::Down);
        }
        if (joy_fresh & (1 << 4)) != 0 {
            out.push(PauseMenuInput::Confirm);
        }
        if (joy_fresh & ((1 << 5) | (1 << 6))) != 0 {
            out.push(PauseMenuInput::Back);
        }
    }
    out
}

/// Translates fresh gamepad presses into Video Output Options menu navigation.
pub fn gamepad_video_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: &LinuxJoydev,
    cfg: &InputConfig,
    stick_state: &mut MenuStickState,
) -> Vec<VideoMenuInput> {
    if !cfg.menu_gamepad_nav {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (sx, sy) = poll_menu_stick(gamepads, cfg, stick_state);
    if sy > 0 {
        out.push(VideoMenuInput::Up);
    } else if sy < 0 {
        out.push(VideoMenuInput::Down);
    }
    if sx < 0 {
        out.push(VideoMenuInput::Left);
    } else if sx > 0 {
        out.push(VideoMenuInput::Right);
    }
    for (_, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        if gp.just_pressed(GamepadButton::DPadUp) {
            out.push(VideoMenuInput::Up);
        }
        if gp.just_pressed(GamepadButton::DPadDown) {
            out.push(VideoMenuInput::Down);
        }
        if gp.just_pressed(GamepadButton::DPadLeft) {
            out.push(VideoMenuInput::Left);
        }
        if gp.just_pressed(GamepadButton::DPadRight) {
            out.push(VideoMenuInput::Right);
        }
        if gp.just_pressed(GamepadButton::South) || gp.just_pressed(GamepadButton::Start) {
            out.push(VideoMenuInput::Confirm);
        }
        if gp.just_pressed(GamepadButton::East) {
            out.push(VideoMenuInput::Back);
        }
    }

    let joy_fresh = poll_joydev_menu_fresh(joydev, cfg, stick_state);
    if out.is_empty() && joy_fresh != 0 {
        if (joy_fresh & (1 << 0)) != 0 {
            out.push(VideoMenuInput::Up);
        }
        if (joy_fresh & (1 << 1)) != 0 {
            out.push(VideoMenuInput::Down);
        }
        if (joy_fresh & (1 << 2)) != 0 {
            out.push(VideoMenuInput::Left);
        }
        if (joy_fresh & (1 << 3)) != 0 {
            out.push(VideoMenuInput::Right);
        }
        if (joy_fresh & (1 << 4)) != 0 {
            out.push(VideoMenuInput::Confirm);
        }
        if (joy_fresh & (1 << 5)) != 0 {
            out.push(VideoMenuInput::Back);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_layouts_assign_distinct_action_buttons() {
        for layout in [GamepadLayout::Modern, GamepadLayout::Genesis, GamepadLayout::Shoulders] {
            let m = layout.map();
            assert_ne!(m.a, m.b);
            assert_ne!(m.b, m.c);
            assert_ne!(m.a, m.c);
        }
    }

    #[test]
    fn filters_out_linux_sensor_and_touchpad_devices() {
        assert!(is_sensor_device(Some("DualSense Wireless Controller Motion Sensors")));
        assert!(is_sensor_device(Some("Sony Interactive Entertainment Touchpad")));
        assert!(!is_sensor_device(Some("DualSense Wireless Controller")));
        assert!(!is_sensor_device(Some("Microsoft X-Box 360 pad")));
    }

    #[test]
    fn parses_linux_joydev_sysfs_bitmaps() {
        // Standard Xbox controller capabilities/abs on 64-bit Linux:
        // bits 0(X),1(Y),2(Z),3(RX),4(RY),5(RZ),16(HAT0X),17(HAT0Y) => 0x3003f
        // Standard capabilities/key word 4 (bits 256..319):
        // BTN_SOUTH(304=bit48), BTN_EAST(305=bit49), BTN_NORTH/X(307=bit51), BTN_WEST/Y(308=bit52),
        // BTN_TL(310=bit54), BTN_TR(311=bit55), BTN_SELECT(314=bit58), BTN_START(315=bit59), BTN_MODE(316=bit60)
        let key_w4: u64 = (1 << 48)
            | (1 << 49)
            | (1 << 51)
            | (1 << 52)
            | (1 << 54)
            | (1 << 55)
            | (1 << 58)
            | (1 << 59)
            | (1 << 60);
        let key_text = format!("{key_w4:x} 0 0 0 0");
        let map = build_joy_mapping("Microsoft X-Box 360 pad", Some("3003f"), Some(&key_text), 64);
        assert_eq!(map.abs_x, Some(0));
        assert_eq!(map.abs_y, Some(1));
        assert_eq!(map.hat_x, Some(6));
        assert_eq!(map.hat_y, Some(7));
        assert_eq!(map.btn_south, Some(0));
        assert_eq!(map.btn_east, Some(1));
        assert_eq!(map.btn_west, Some(2));
        assert_eq!(map.btn_north, Some(3));
        assert_eq!(map.btn_select, Some(6));
        assert_eq!(map.btn_start, Some(7));
        assert_eq!(map.btn_mode, Some(8));
    }
}
