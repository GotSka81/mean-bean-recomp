//! Keyboard (P1 + P2) and Bevy 0.19 Gamepad controller support for Mega Drive pads
//! plus menu navigation on the ROM locator, network menus, and in-game Video Output menu.

use bevy::prelude::*;

use crate::netmenu::Input as MenuInput;
use crate::pad;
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
        if let Some(x) = gp.get(GamepadAxis::LeftStickX) {
            if x < -dz {
                bits |= pad::LEFT;
            } else if x > dz {
                bits |= pad::RIGHT;
            }
        }
        if let Some(y) = gp.get(GamepadAxis::LeftStickY) {
            if y > dz {
                bits |= pad::UP;
            } else if y < -dz {
                bits |= pad::DOWN;
            }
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
pub fn read_pads(
    keys: &ButtonInput<KeyCode>,
    gamepads: &Query<(Entity, &Gamepad)>,
    cfg: &InputConfig,
) -> [u8; 2] {
    let mut pads = [
        keyboard_bits(keys, &P1_KEYS),
        keyboard_bits(keys, &P2_KEYS),
    ];

    let mut ordered: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
    ordered.sort_by_key(|(entity, _)| *entity);

    if let Some((_, gp1)) = ordered.first() {
        pads[0] |= gamepad_bits(gp1, cfg);
    }
    if let Some((_, gp2)) = ordered.get(1) {
        pads[1] |= gamepad_bits(gp2, cfg);
    }
    pads
}

/// Translates fresh gamepad button presses into ROM screen / NetMenu navigation inputs.
pub fn gamepad_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad)>,
    cfg: &InputConfig,
) -> Vec<MenuInput> {
    if !cfg.menu_gamepad_nav {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (_, gp) in gamepads.iter() {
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

/// Translates fresh gamepad presses into in-game Video Output Options menu navigation.
pub fn gamepad_video_menu_inputs(
    gamepads: &Query<(Entity, &Gamepad)>,
    cfg: &InputConfig,
) -> Vec<VideoMenuInput> {
    if !cfg.menu_gamepad_nav {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (_, gp) in gamepads.iter() {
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
}
