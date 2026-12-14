//! Keyboard (P1 + P2) and Bevy 0.19 Gamepad controller support for Mega Drive pads
//! plus menu navigation on the ROM locator, network menus, Pause Menu, and Video Menu.
//!
//! Includes Linux `evdev`/`gilrs` sensor filtering and dynamic active-pad claiming so ghost
//! devices (DualSense Motion Sensors, touchpads, accelerometers) never steal Player 1's slot.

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

/// Tracks dynamically claimed Player 1 / Player 2 gamepad entities so ghost sensor devices
/// (e.g. Linux DualSense Motion Sensors / Touchpad) never block the real controller.
#[derive(Resource, Default, Debug)]
pub struct ActiveGamepads {
    pub p1: Option<Entity>,
    pub p2: Option<Entity>,
    pub detected_count: usize,
}

/// Edge-detector for Left Analog Stick menu navigation (so stick works alongside D-pad).
#[derive(Resource, Default, Debug)]
pub struct MenuStickState {
    pub prev_x: i8,
    pub prev_y: i8,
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

/// Logs newly connected gamepads to stderr (and optional live input events with `MBM_INPUT_LOG=1`).
pub fn log_connected_gamepads(
    added: Query<(Entity, &Gamepad, Option<&Name>), Added<Gamepad>>,
    all: Query<(Entity, &Gamepad, Option<&Name>)>,
    mut active: ResMut<ActiveGamepads>,
) {
    for (entity, _gp, name) in &added {
        let label = name.map(Name::as_str).unwrap_or("Unknown Gamepad");
        if is_sensor_device(Some(label)) {
            eprintln!("[controller] ignoring sensor device: {label} ({entity:?})");
        } else {
            eprintln!("[controller] detected: {label} ({entity:?})");
        }
    }

    let real_pads: Vec<Entity> = all
        .iter()
        .filter(|(_, _, name)| !is_sensor_device(name.map(Name::as_str)))
        .map(|(e, _, _)| e)
        .collect();

    active.detected_count = real_pads.len();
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
                eprintln!("[input] {label} ({entity:?}): buttons={pressed:?} stick=({:.2},{:.2})", stick.x, stick.y);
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
    if gp.pressed(map.c) {
        bits |= pad::C;
    }
    if gp.pressed(map.start) {
        bits |= pad::START;
    }
    bits
}

/// Reads both Player 1 and Player 2 Mega Drive pads from keyboard + connected gamepads.
/// Dynamically claims Player 1 on the first controller that actually sends input so Linux
/// phantom sensor/touchpad entities can never steal slot 0.
pub fn read_pads(
    keys: &ButtonInput<KeyCode>,
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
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

    pads
}

/// Reads edge-triggered Left Stick directions across all non-sensor gamepads.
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

/// True when any real gamepad just pressed Select/Back/Mode to open the Pause/Video menu.
pub fn gamepad_pause_pressed(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
    cfg: &InputConfig,
) -> bool {
    if !cfg.menu_gamepad_nav {
        return false;
    }
    for (_, gp, name) in gamepads.iter() {
        if is_sensor_device(name.map(Name::as_str)) {
            continue;
        }
        if gp.just_pressed(GamepadButton::Select) || gp.just_pressed(GamepadButton::Mode) {
            return true;
        }
    }
    false
}

/// Translates fresh gamepad presses (D-pad, left stick, face buttons) into ROM/NetMenu inputs.
pub fn gamepad_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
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
    out
}

/// Translates fresh gamepad presses into ESC Pause Menu inputs.
pub fn gamepad_pause_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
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
        if gp.just_pressed(GamepadButton::East) {
            out.push(PauseMenuInput::Back);
        }
    }
    out
}

/// Translates fresh gamepad presses into in-game Video Output Options menu navigation.
pub fn gamepad_video_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad, Option<&Name>)>,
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
}
