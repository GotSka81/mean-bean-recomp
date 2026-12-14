//! In-game Video Output Options overlay menu (drawn onto the 320 x 224 VDP
//! framebuffer via `overlay::Canvas`, following the same architecture as `netmenu.rs`).
//!
//! Toggle anytime with F2, from the in-game menu bar, or from the ESC Pause Menu:
//! - Display Mode: Windowed, Borderless Window, or Exclusive Fullscreen
//! - Monitor: Primary, Current, or any connected display (Monitor 1, Monitor 2, ...)
//! - Scaling Behavior: Fixed Multiplier, Integer Snap, or Auto Fit
//! - Resolution Scale Multiplier: 1x through 6x (replaces the hard-coded 3x scale)
//! - Aspect Ratio: CRT 4:3, Square 10:7, or Stretch
//! - Texture Filter: Nearest or Linear
//! - CRT Scanlines: Off, Subtle, or Medium

use bevy::prelude::Resource;

use crate::overlay::{self, Canvas, GLYPH_H, Rect};
use crate::video::{
    AspectMode, AvailableMonitors, DisplayMode, FilterMode, MonitorChoice, ScaleMode, ScanlineMode,
    VideoConfig,
};

/// Inputs accepted by the in-game Video Output Options menu (keyboard, gamepad, or mouse).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoMenuInput {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Click(i32, i32),
}

/// Actions emitted back to the Bevy front end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoMenuAction {
    /// Persist the updated VideoConfig to settings.cfg and apply immediately.
    ApplyAndSave,
    /// Close the overlay and return to the game (or back to the Pause Menu).
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    DisplayMode,
    Monitor,
    ScaleMode,
    ScaleMultiplier,
    AspectMode,
    FilterMode,
    Scanlines,
    ApplyAndSave,
    Back,
}

const ROWS: [Row; 9] = [
    Row::DisplayMode,
    Row::Monitor,
    Row::ScaleMode,
    Row::ScaleMultiplier,
    Row::AspectMode,
    Row::FilterMode,
    Row::Scanlines,
    Row::ApplyAndSave,
    Row::Back,
];

pub const PANEL: Rect = Rect { x: 14, y: 8, w: 292, h: 208 };
const ROW_X: i32 = PANEL.x + 10;
const ROW_W: i32 = PANEL.w - 20;
const START_Y: i32 = PANEL.y + 21;
const STEP_Y: i32 = 20;

#[derive(Resource)]
pub struct VideoMenu {
    pub open: bool,
    /// Set for one frame when the menu closes so Escape doesn't also open Pause or quit.
    pub just_closed: bool,
    /// When true, closing VideoMenu re-opens the ESC Pause Menu.
    pub return_to_pause: bool,
    pub selected: usize,
    pub saved_notice_ticks: u32,
}

impl Default for VideoMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoMenu {
    pub fn new() -> Self {
        Self {
            open: false,
            just_closed: false,
            return_to_pause: false,
            selected: 0,
            saved_notice_ticks: 0,
        }
    }

    pub fn open_standalone(&mut self) {
        self.open = true;
        self.just_closed = false;
        self.return_to_pause = false;
        self.selected = 0;
        self.saved_notice_ticks = 0;
    }

    pub fn open_from_pause(&mut self) {
        self.open = true;
        self.just_closed = false;
        self.return_to_pause = true;
        self.selected = 0;
        self.saved_notice_ticks = 0;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.open = false;
            self.just_closed = true;
            self.return_to_pause = false;
        } else {
            self.open = true;
            self.return_to_pause = false;
        }
        self.selected = 0;
        self.saved_notice_ticks = 0;
    }

    pub fn tick(&mut self) {
        self.just_closed = false;
        self.saved_notice_ticks = self.saved_notice_ticks.saturating_sub(1);
    }

    fn row_rect(index: usize) -> Rect {
        let action_y = START_Y + 7 * STEP_Y + 4;
        let half = (ROW_W - 8) / 2;
        match ROWS[index] {
            Row::ApplyAndSave => Rect { x: ROW_X, y: action_y, w: half, h: 17 },
            Row::Back => Rect { x: ROW_X + half + 8, y: action_y, w: half, h: 17 },
            _ => Rect { x: ROW_X, y: START_Y + index as i32 * STEP_Y, w: ROW_W, h: 17 },
        }
    }

    /// Processes a menu input, mutating `cfg` live and returning an action when Apply/Close is chosen.
    pub fn input(
        &mut self,
        input: VideoMenuInput,
        cfg: &mut VideoConfig,
        monitor_count: usize,
    ) -> Option<VideoMenuAction> {
        let len = ROWS.len();
        match input {
            VideoMenuInput::Up => {
                self.selected = (self.selected + len - 1) % len;
                None
            }
            VideoMenuInput::Down => {
                self.selected = (self.selected + 1) % len;
                None
            }
            VideoMenuInput::Left => {
                match ROWS[self.selected] {
                    Row::ApplyAndSave => self.selected = 8,
                    Row::Back => self.selected = 7,
                    row => step_row(row, cfg, -1, monitor_count),
                }
                None
            }
            VideoMenuInput::Right => {
                match ROWS[self.selected] {
                    Row::ApplyAndSave => self.selected = 8,
                    Row::Back => self.selected = 7,
                    row => step_row(row, cfg, 1, monitor_count),
                }
                None
            }
            VideoMenuInput::Confirm => match ROWS[self.selected] {
                Row::ApplyAndSave => {
                    self.saved_notice_ticks = 110;
                    Some(VideoMenuAction::ApplyAndSave)
                }
                Row::Back => {
                    self.open = false;
                    self.just_closed = true;
                    Some(VideoMenuAction::Close)
                }
                row => {
                    step_row(row, cfg, 1, monitor_count);
                    None
                }
            },
            VideoMenuInput::Back => {
                self.open = false;
                self.just_closed = true;
                Some(VideoMenuAction::Close)
            }
            VideoMenuInput::Click(x, y) => {
                for (i, &row) in ROWS.iter().enumerate() {
                    let r = Self::row_rect(i);
                    if r.contains(x, y) {
                        self.selected = i;
                        return match row {
                            Row::ApplyAndSave => {
                                self.saved_notice_ticks = 110;
                                Some(VideoMenuAction::ApplyAndSave)
                            }
                            Row::Back => {
                                self.open = false;
                                self.just_closed = true;
                                Some(VideoMenuAction::Close)
                            }
                            opt => {
                                let mid = r.x + (r.w * 68) / 100;
                                let delta = if x < mid && x > r.x + (r.w * 42) / 100 { -1 } else { 1 };
                                step_row(opt, cfg, delta, monitor_count);
                                None
                            }
                        };
                    }
                }
                None
            }
        }
    }

    /// Draws the Video Output Options overlay onto the 320 x 224 RGBA framebuffer.
    pub fn draw(&self, picture: &mut [u8], cfg: &VideoConfig, monitors: &AvailableMonitors) {
        let mut c = Canvas(picture);
        c.dim();
        c.panel(PANEL);

        let cx = PANEL.x + PANEL.w / 2;
        c.text_centered(cx, PANEL.y + 6, "VIDEO OUTPUT OPTIONS", overlay::YELLOW, 1);
        c.fill(Rect { x: PANEL.x + 10, y: PANEL.y + 16, w: PANEL.w - 20, h: 1 }, [0x31, 0x44, 0x7A]);

        let (win_w, win_h) = cfg.windowed_size();

        for (i, &row) in ROWS.iter().enumerate() {
            let r = Self::row_rect(i);
            let selected = i == self.selected;

            match row {
                Row::ApplyAndSave | Row::Back => {
                    let bg = if selected { [0x2B, 0x3F, 0x82] } else { [0x18, 0x24, 0x50] };
                    let border = if selected { overlay::YELLOW } else { overlay::BORDER };
                    c.fill(r, bg);
                    c.frame(r, border);
                    let label = if row == Row::ApplyAndSave { "APPLY AND SAVE" } else { "BACK" };
                    let color = if row == Row::ApplyAndSave && selected {
                        overlay::GREEN
                    } else if selected {
                        overlay::YELLOW
                    } else {
                        overlay::WHITE
                    };
                    c.text_centered(r.x + r.w / 2, r.y + (r.h - GLYPH_H) / 2, label, color, 1);
                }
                _ => {
                    let bg = if selected { [0x1D, 0x2D, 0x66] } else { [0x0D, 0x14, 0x33] };
                    c.fill(r, bg);
                    if selected {
                        c.frame(r, overlay::YELLOW);
                    }
                    let (label, value) = match row {
                        Row::DisplayMode => ("DISPLAY", format!("< {} >", display_label(cfg.display_mode))),
                        Row::Monitor => ("MONITOR", format!("< {} >", monitor_label(cfg.monitor, monitors))),
                        Row::ScaleMode => ("SCALING", format!("< {} >", scale_mode_label(cfg.scale_mode))),
                        Row::ScaleMultiplier => {
                            ("SCALE MULT", format!("< {}X {}X{} >", cfg.scale_multiplier, win_w, win_h))
                        }
                        Row::AspectMode => ("ASPECT", format!("< {} >", aspect_label(cfg.aspect_mode))),
                        Row::FilterMode => ("TEX FILTER", format!("< {} >", filter_label(cfg.filter_mode))),
                        Row::Scanlines => ("SCANLINES", format!("< {} >", scanline_label(cfg.scanlines))),
                        _ => unreachable!(),
                    };
                    let prefix = if selected { "> " } else { "  " };
                    let label_col = if selected { overlay::YELLOW } else { [0x9F, 0xB0, 0xD1] };
                    c.text(r.x + 6, r.y + 5, &format!("{prefix}{label}"), label_col, 1);

                    let vw = overlay::text_width(&value, 1);
                    let val_col = if selected { overlay::WHITE } else { [0xC9, 0xD1, 0xD9] };
                    c.text(r.x + r.w - vw - 6, r.y + 5, &value, val_col, 1);
                }
            }
        }

        let footer = if self.saved_notice_ticks > 0 {
            "SETTINGS APPLIED AND SAVED!"
        } else {
            "UP/DN: SELECT  LT/RT: CHANGE  ESC: BACK"
        };
        let footer_col = if self.saved_notice_ticks > 0 { overlay::GREEN } else { overlay::GREY };
        c.text_centered(cx, PANEL.y + PANEL.h - 14, footer, footer_col, 1);
    }
}

fn step_row(row: Row, cfg: &mut VideoConfig, delta: i32, monitor_count: usize) {
    match row {
        Row::DisplayMode => {
            const ORDER: [DisplayMode; 3] =
                [DisplayMode::Windowed, DisplayMode::Borderless, DisplayMode::Exclusive];
            let idx = ORDER.iter().position(|&m| m == cfg.display_mode).unwrap_or(0) as i32;
            cfg.display_mode = ORDER[(idx + delta).rem_euclid(ORDER.len() as i32) as usize];
        }
        Row::Monitor => {
            let mut choices = vec![MonitorChoice::Primary, MonitorChoice::Current];
            for i in 0..monitor_count.max(1) {
                choices.push(MonitorChoice::Index(i));
            }
            let idx = choices.iter().position(|&m| m == cfg.monitor).unwrap_or(0) as i32;
            cfg.monitor = choices[(idx + delta).rem_euclid(choices.len() as i32) as usize];
        }
        Row::ScaleMode => {
            cfg.scale_mode = match (cfg.scale_mode, delta >= 0) {
                (ScaleMode::Fixed(_), true) => ScaleMode::Integer,
                (ScaleMode::Integer, true) => ScaleMode::AutoFit,
                (ScaleMode::AutoFit, true) => ScaleMode::Fixed(cfg.scale_multiplier),
                (ScaleMode::Fixed(_), false) => ScaleMode::AutoFit,
                (ScaleMode::AutoFit, false) => ScaleMode::Integer,
                (ScaleMode::Integer, false) => ScaleMode::Fixed(cfg.scale_multiplier),
            };
        }
        Row::ScaleMultiplier => {
            let next = (cfg.scale_multiplier as i32 + delta).clamp(1, 6) as u32;
            cfg.scale_multiplier = next;
            cfg.scale_mode = ScaleMode::Fixed(next);
        }
        Row::AspectMode => {
            const ORDER: [AspectMode; 3] =
                [AspectMode::Crt4x3, AspectMode::Square, AspectMode::Stretch];
            let idx = ORDER.iter().position(|&m| m == cfg.aspect_mode).unwrap_or(0) as i32;
            cfg.aspect_mode = ORDER[(idx + delta).rem_euclid(ORDER.len() as i32) as usize];
        }
        Row::FilterMode => {
            cfg.toggle_filter();
        }
        Row::Scanlines => {
            const ORDER: [ScanlineMode; 3] =
                [ScanlineMode::Off, ScanlineMode::Subtle, ScanlineMode::Medium];
            let idx = ORDER.iter().position(|&m| m == cfg.scanlines).unwrap_or(0) as i32;
            cfg.scanlines = ORDER[(idx + delta).rem_euclid(ORDER.len() as i32) as usize];
        }
        Row::ApplyAndSave | Row::Back => {}
    }
}

fn display_label(m: DisplayMode) -> &'static str {
    match m {
        DisplayMode::Windowed => "WINDOWED",
        DisplayMode::Borderless => "BORDERLESS",
        DisplayMode::Exclusive => "EXCLUSIVE",
    }
}

fn monitor_label(m: MonitorChoice, monitors: &AvailableMonitors) -> String {
    match m {
        MonitorChoice::Primary => "PRIMARY".to_string(),
        MonitorChoice::Current => "CURRENT".to_string(),
        MonitorChoice::Index(idx) => {
            if let Some((_, label)) = monitors.monitors.get(idx) {
                label.clone()
            } else {
                format!("MONITOR {}", idx + 1)
            }
        }
    }
}

fn scale_mode_label(m: ScaleMode) -> &'static str {
    match m {
        ScaleMode::Fixed(_) => "FIXED MULT",
        ScaleMode::Integer => "INTEGER",
        ScaleMode::AutoFit => "AUTO FIT",
    }
}

fn aspect_label(m: AspectMode) -> &'static str {
    match m {
        AspectMode::Crt4x3 => "CRT 4:3",
        AspectMode::Square => "SQUARE 10:7",
        AspectMode::Stretch => "STRETCH",
    }
}

fn filter_label(m: FilterMode) -> &'static str {
    match m {
        FilterMode::Nearest => "NEAREST",
        FilterMode::Linear => "LINEAR",
    }
}

fn scanline_label(m: ScanlineMode) -> &'static str {
    match m {
        ScanlineMode::Off => "OFF",
        ScanlineMode::Subtle => "SUBTLE",
        ScanlineMode::Medium => "MEDIUM",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;

    #[test]
    fn menu_cycles_display_monitor_scale_filter_and_scanlines() {
        let mut menu = VideoMenu::new();
        let mut cfg = VideoConfig::default();
        let monitors = AvailableMonitors::default();
        cfg.display_mode = DisplayMode::Windowed;
        cfg.monitor = MonitorChoice::Primary;
        cfg.scale_multiplier = 3;
        cfg.filter_mode = FilterMode::Nearest;
        cfg.scanlines = ScanlineMode::Off;
        menu.toggle();

        // Row 0: Display Mode -> Windowed -> Borderless -> Exclusive
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.display_mode, DisplayMode::Borderless);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.display_mode, DisplayMode::Exclusive);

        // Row 1: Monitor -> Primary -> Current -> Index(0) -> Index(1)
        menu.input(VideoMenuInput::Down, &mut cfg, 2);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.monitor, MonitorChoice::Current);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.monitor, MonitorChoice::Index(0));
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.monitor, MonitorChoice::Index(1));

        // Move to Row 3: Scale Multiplier -> 3x -> 4x
        menu.input(VideoMenuInput::Down, &mut cfg, 2);
        menu.input(VideoMenuInput::Down, &mut cfg, 2);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.scale_multiplier, 4);

        // Move to Row 5: Texture Filter -> Nearest -> Linear
        menu.input(VideoMenuInput::Down, &mut cfg, 2);
        menu.input(VideoMenuInput::Down, &mut cfg, 2);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.filter_mode, FilterMode::Linear);

        // Move to Row 6: Scanlines -> Off -> Subtle -> Medium
        menu.input(VideoMenuInput::Down, &mut cfg, 2);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.scanlines, ScanlineMode::Subtle);
        menu.input(VideoMenuInput::Right, &mut cfg, 2);
        assert_eq!(cfg.scanlines, ScanlineMode::Medium);

        // Ensure draw stays cleanly inside 320x224 framebuffer without panicking
        let mut px = vec![0u8; render::WIDTH * render::HEIGHT * 4];
        menu.draw(&mut px, &cfg, &monitors);
    }
}
