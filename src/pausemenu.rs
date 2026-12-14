//! In-game ESC Pause Menu and Startup Saved-Game Resume prompt, drawn onto the
//! 320 x 224 VDP framebuffer via `overlay::Canvas`.
//!
//! - Press ESC during gameplay (or Select on a controller) to pause with:
//!     RESUME
//!     VIDEO OPTIONS
//!     SAVE AND QUIT
//! - On startup, if a saved game exists for the active ROM, shows:
//!     RESUME SAVED GAME
//!     NEW GAME
//!     VIDEO OPTIONS

use bevy::prelude::Resource;

use crate::overlay::{self, Canvas, GLYPH_H, Rect};

/// Which variant of the pause/game menu is currently shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseMenuMode {
    /// Opened during gameplay via ESC.
    InGame,
    /// Shown automatically at startup when `savegame.dat` exists for this ROM.
    StartupResume,
}

/// Inputs accepted by the Pause Menu (keyboard, gamepad, or mouse).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseMenuInput {
    Up,
    Down,
    Confirm,
    Back,
    Click(i32, i32),
}

/// Actions emitted back to the Bevy front end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseMenuAction {
    /// Close the pause menu and return to gameplay.
    Resume,
    /// Open the Video Output Options menu (and return here when closed).
    OpenVideoOptions,
    /// Persist current game progress to `savegame.dat` and exit the app.
    SaveAndQuit,
    /// Restore the saved game from `savegame.dat` and resume playing.
    LoadSavedGame,
    /// Discard/skip the resume prompt and start a fresh boot.
    StartNewGame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Resume,
    LoadSavedGame,
    StartNewGame,
    VideoOptions,
    SaveAndQuit,
}

const IN_GAME_ROWS: [Row; 3] = [Row::Resume, Row::VideoOptions, Row::SaveAndQuit];
const STARTUP_ROWS: [Row; 3] = [Row::LoadSavedGame, Row::StartNewGame, Row::VideoOptions];

pub const PANEL: Rect = Rect { x: 46, y: 42, w: 228, h: 140 };
const BTN_X: i32 = PANEL.x + 24;
const BTN_W: i32 = PANEL.w - 48;
const BTN_H: i32 = 20;
const BTN_START_Y: i32 = PANEL.y + 40;
const BTN_STEP_Y: i32 = 26;

/// Clickable bottom bar drawn while on the ROM's Main Menu or Options screen so the player
/// can open Video Output Options directly from the in-game menu.
pub const IN_GAME_VIDEO_BAR: Rect = Rect { x: 10, y: 205, w: 148, h: 15 };
pub const IN_GAME_MENU_BAR: Rect = Rect { x: 164, y: 205, w: 146, h: 15 };

#[derive(Resource)]
pub struct PauseMenu {
    pub open: bool,
    /// Set for one frame on close so ESC doesn't leak into other menus.
    pub just_closed: bool,
    pub mode: PauseMenuMode,
    pub selected: usize,
    /// Human-readable summary of the saved game (e.g. `STAGE 4  SCORE 12400`).
    pub saved_info: Option<String>,
    /// Optional status/error banner displayed above the buttons.
    pub notice: Option<String>,
}

impl Default for PauseMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl PauseMenu {
    pub fn new() -> Self {
        Self {
            open: false,
            just_closed: false,
            mode: PauseMenuMode::InGame,
            selected: 0,
            saved_info: None,
            notice: None,
        }
    }

    pub fn open_in_game(&mut self) {
        self.open = true;
        self.just_closed = false;
        self.mode = PauseMenuMode::InGame;
        self.selected = 0;
        self.notice = None;
    }

    pub fn open_startup_resume(&mut self, summary: String) {
        self.open = true;
        self.just_closed = false;
        self.mode = PauseMenuMode::StartupResume;
        self.selected = 0;
        self.saved_info = Some(summary);
        self.notice = None;
    }

    pub fn reopen(&mut self) {
        self.open = true;
        self.just_closed = false;
        self.notice = None;
    }

    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.just_closed = true;
        }
    }

    pub fn tick(&mut self) {
        self.just_closed = false;
    }

    fn rows(&self) -> &'static [Row] {
        match self.mode {
            PauseMenuMode::InGame => &IN_GAME_ROWS,
            PauseMenuMode::StartupResume => &STARTUP_ROWS,
        }
    }

    fn row_rect(index: usize) -> Rect {
        Rect {
            x: BTN_X,
            y: BTN_START_Y + index as i32 * BTN_STEP_Y,
            w: BTN_W,
            h: BTN_H,
        }
    }

    pub fn input(&mut self, input: PauseMenuInput) -> Option<PauseMenuAction> {
        let rows = self.rows();
        let len = rows.len();
        match input {
            PauseMenuInput::Up => {
                self.selected = (self.selected + len - 1) % len;
                None
            }
            PauseMenuInput::Down => {
                self.selected = (self.selected + 1) % len;
                None
            }
            PauseMenuInput::Back => {
                self.close();
                Some(match self.mode {
                    PauseMenuMode::InGame => PauseMenuAction::Resume,
                    PauseMenuMode::StartupResume => PauseMenuAction::StartNewGame,
                })
            }
            PauseMenuInput::Confirm => self.activate(rows[self.selected]),
            PauseMenuInput::Click(x, y) => {
                for (i, &row) in rows.iter().enumerate() {
                    if Self::row_rect(i).contains(x, y) {
                        self.selected = i;
                        return self.activate(row);
                    }
                }
                None
            }
        }
    }

    fn activate(&mut self, row: Row) -> Option<PauseMenuAction> {
        match row {
            Row::Resume => {
                self.close();
                Some(PauseMenuAction::Resume)
            }
            Row::VideoOptions => {
                self.open = false;
                Some(PauseMenuAction::OpenVideoOptions)
            }
            Row::SaveAndQuit => Some(PauseMenuAction::SaveAndQuit),
            Row::LoadSavedGame => {
                self.close();
                Some(PauseMenuAction::LoadSavedGame)
            }
            Row::StartNewGame => {
                self.close();
                Some(PauseMenuAction::StartNewGame)
            }
        }
    }

    pub fn draw(&self, picture: &mut [u8], pad_count: usize) {
        let mut c = Canvas(picture);
        c.dim();
        c.panel(PANEL);

        let cx = PANEL.x + PANEL.w / 2;
        let title = match self.mode {
            PauseMenuMode::InGame => "PAUSED",
            PauseMenuMode::StartupResume => "SAVED GAME FOUND",
        };
        c.text_centered(cx, PANEL.y + 10, title, overlay::YELLOW, 1);
        c.fill(Rect { x: PANEL.x + 12, y: PANEL.y + 22, w: PANEL.w - 24, h: 1 }, [0x31, 0x44, 0x7A]);

        if let Some(msg) = &self.notice {
            c.text_centered(cx, PANEL.y + 27, msg, overlay::RED, 1);
        } else if self.mode == PauseMenuMode::StartupResume
            && let Some(info) = &self.saved_info
        {
            c.text_centered(cx, PANEL.y + 27, info, overlay::GREEN, 1);
        } else {
            let sub = if pad_count > 0 {
                format!("CONTROLLERS DETECTED: {pad_count}")
            } else {
                "ESC: RESUME  F2: VIDEO".to_string()
            };
            c.text_centered(cx, PANEL.y + 27, &sub, overlay::GREY, 1);
        }

        for (i, &row) in self.rows().iter().enumerate() {
            let r = Self::row_rect(i);
            let selected = i == self.selected;
            let bg = if selected { [0x24, 0x38, 0x78] } else { [0x0D, 0x14, 0x33] };
            let border = if selected { overlay::YELLOW } else { overlay::BORDER };
            c.fill(r, bg);
            c.frame(r, border);

            let label = match row {
                Row::Resume => "RESUME",
                Row::LoadSavedGame => "RESUME SAVED GAME",
                Row::StartNewGame => "NEW GAME",
                Row::VideoOptions => "VIDEO OPTIONS",
                Row::SaveAndQuit => "SAVE AND QUIT",
            };
            let color = match (row, selected) {
                (Row::SaveAndQuit, true) => overlay::RED,
                (Row::Resume | Row::LoadSavedGame, true) => overlay::GREEN,
                (_, true) => overlay::YELLOW,
                (_, false) => overlay::WHITE,
            };
            let text = if selected { format!("> {label} <") } else { label.to_string() };
            c.text_centered(r.x + r.w / 2, r.y + (r.h - GLYPH_H) / 2, &text, color, 1);
        }

        c.text_centered(
            cx,
            PANEL.y + PANEL.h - 14,
            "UP/DN: SELECT  ENTER/A: OK  ESC: BACK",
            overlay::GREY,
            1,
        );
    }
}

/// Draws the unobtrusive in-game menu bar at the bottom of the ROM's Main Menu and Options
/// screen so players can jump straight into Video Output Options or the Pause Menu.
pub fn draw_in_game_menu_bar(picture: &mut [u8]) {
    let mut c = Canvas(picture);
    c.fill(IN_GAME_VIDEO_BAR, [0x10, 0x18, 0x40]);
    c.frame(IN_GAME_VIDEO_BAR, overlay::BORDER);
    c.text_centered(
        IN_GAME_VIDEO_BAR.x + IN_GAME_VIDEO_BAR.w / 2,
        IN_GAME_VIDEO_BAR.y + 4,
        "[F2] VIDEO OPTIONS",
        overlay::YELLOW,
        1,
    );

    c.fill(IN_GAME_MENU_BAR, [0x10, 0x18, 0x40]);
    c.frame(IN_GAME_MENU_BAR, overlay::BORDER);
    c.text_centered(
        IN_GAME_MENU_BAR.x + IN_GAME_MENU_BAR.w / 2,
        IN_GAME_MENU_BAR.y + 4,
        "[ESC] PAUSE / SAVE",
        overlay::WHITE,
        1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;

    #[test]
    fn pause_menu_navigates_and_emits_actions() {
        let mut menu = PauseMenu::new();
        menu.open_in_game();
        assert_eq!(menu.input(PauseMenuInput::Confirm), Some(PauseMenuAction::Resume));
        assert!(!menu.open);

        menu.open_in_game();
        menu.input(PauseMenuInput::Down);
        assert_eq!(menu.input(PauseMenuInput::Confirm), Some(PauseMenuAction::OpenVideoOptions));

        menu.open_in_game();
        menu.input(PauseMenuInput::Down);
        menu.input(PauseMenuInput::Down);
        assert_eq!(menu.input(PauseMenuInput::Confirm), Some(PauseMenuAction::SaveAndQuit));

        let mut px = vec![0u8; render::WIDTH * render::HEIGHT * 4];
        menu.draw(&mut px, 1);
        draw_in_game_menu_bar(&mut px);
    }
}
