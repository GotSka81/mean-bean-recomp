//! Dynamic resolution scaling, monitor selection, display output modes (Windowed,
//! Borderless Window, Exclusive Fullscreen), aspect ratio modes, texture filtering, and
//! CRT scanlines for the 320 x 224 Mega Drive VDP framebuffer.

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::{Monitor, MonitorSelection, VideoModeSelection, WindowMode, WindowPosition};

use crate::render;

/// Output presentation mode selectable from the in-game Video Output menu or CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayMode {
    /// Standard resizable OS window sized to `320 * scale_multiplier` x `224 * scale_multiplier`.
    Windowed,
    /// Borderless fullscreen window covering the selected display.
    Borderless,
    /// Dedicated exclusive fullscreen mode on the selected display.
    Exclusive,
}

impl DisplayMode {
    pub fn to_window_mode(self, monitor: MonitorSelection) -> WindowMode {
        match self {
            DisplayMode::Windowed => WindowMode::Windowed,
            DisplayMode::Borderless => WindowMode::BorderlessFullscreen(monitor),
            DisplayMode::Exclusive => WindowMode::Fullscreen(monitor, VideoModeSelection::Current),
        }
    }
}

/// Target display monitor selectable in Video Output Options or `--monitor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorChoice {
    /// OS primary monitor.
    Primary,
    /// Whichever monitor currently hosts the window.
    Current,
    /// Specific connected monitor by sorted index (0 = Monitor 1, 1 = Monitor 2, ...).
    Index(usize),
}

impl MonitorChoice {
    pub fn to_monitor_selection(self, available: &AvailableMonitors) -> MonitorSelection {
        match self {
            MonitorChoice::Primary => MonitorSelection::Primary,
            MonitorChoice::Current => MonitorSelection::Current,
            MonitorChoice::Index(idx) => available
                .monitors
                .get(idx)
                .map(|(entity, _)| MonitorSelection::Entity(*entity))
                .unwrap_or(MonitorSelection::Index(idx)),
        }
    }
}

/// Discovered OS monitors sorted left-to-right, top-to-bottom for stable indexing.
#[derive(Resource, Clone, Debug, Default)]
pub struct AvailableMonitors {
    pub monitors: Vec<(Entity, String)>,
}

/// Keeps `AvailableMonitors` synced with Bevy's live `Monitor` entities.
pub fn sync_monitors(
    query: Query<(Entity, &Monitor)>,
    mut available: ResMut<AvailableMonitors>,
) {
    let mut found: Vec<(i32, i32, Entity, String)> = query
        .iter()
        .map(|(entity, m)| {
            let w = m.physical_width;
            let h = m.physical_height;
            let label = format!("{w}X{h}");
            (m.physical_position.x, m.physical_position.y, entity, label)
        })
        .collect();

    found.sort_by_key(|(x, y, entity, _)| (*x, *y, *entity));

    let next: Vec<(Entity, String)> = found
        .into_iter()
        .enumerate()
        .map(|(i, (_, _, entity, res))| (entity, format!("MON {} {res}", i + 1)))
        .collect();

    if available.monitors != next {
        available.monitors = next;
    }
}

/// How the 320 x 224 picture fits inside the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleMode {
    /// Fill the window as large as possible while respecting the aspect ratio.
    AutoFit,
    /// Snap to the largest whole-number multiple (1x, 2x, 3x, ...) that fits.
    Integer,
    /// Lock to an explicit user-configured multiplier (1x..=6x, clamped only if larger than window).
    Fixed(u32),
}

/// Pixel/display aspect ratio mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AspectMode {
    /// 1:1 square pixels (320 x 224, DAR 10:7).
    Square,
    /// Authentic NTSC Mega Drive CRT 4:3 display aspect ratio.
    Crt4x3,
    /// Stretch to fill the entire window with no pillarbox/letterbox bars.
    Stretch,
}

/// GPU sampler used when upscaling the 320 x 224 texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    Nearest,
    Linear,
}

/// CRT horizontal scanline mask intensity rendered over the 224 VDP lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanlineMode {
    Off,
    Subtle,
    Medium,
}

impl ScanlineMode {
    pub fn alpha(self) -> u8 {
        match self {
            ScanlineMode::Off => 0,
            ScanlineMode::Subtle => 48,
            ScanlineMode::Medium => 104,
        }
    }
}

/// Runtime display configuration (editable live in `videomenu.rs` and saved via `config.rs`).
#[derive(Resource, Clone, Debug)]
pub struct VideoConfig {
    pub display_mode: DisplayMode,
    pub monitor: MonitorChoice,
    pub scale_mode: ScaleMode,
    /// User-configurable resolution multiplier (1..=6), replacing upstream `const SCALE: f32 = 3.0`.
    pub scale_multiplier: u32,
    pub aspect_mode: AspectMode,
    pub filter_mode: FilterMode,
    pub scanlines: ScanlineMode,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            display_mode: DisplayMode::Windowed,
            monitor: MonitorChoice::Primary,
            scale_mode: ScaleMode::Fixed(3),
            scale_multiplier: 3,
            aspect_mode: AspectMode::Crt4x3,
            filter_mode: FilterMode::Nearest,
            scanlines: ScanlineMode::Subtle,
        }
    }
}

/// Marker component attached to the VDP screen `Sprite`.
#[derive(Component)]
pub struct ScreenSprite;

/// Marker component attached to the 1 x 448 CRT scanline overlay `Sprite` (at z = 1.0).
#[derive(Component)]
pub struct ScanlineSprite;

/// Generates a 1 x (HEIGHT * 2) RGBA mask texture with alternating clear / dark scanlines
/// aligned 1:1 with the 224 Mega Drive VDP lines at any scale multiplier.
pub fn build_scanline_image(mode: ScanlineMode) -> Image {
    let h = render::HEIGHT * 2;
    let alpha = mode.alpha();
    let mut data = vec![0u8; h * 4];
    for row in 0..h {
        if row % 2 == 1 {
            data[row * 4 + 3] = alpha;
        }
    }
    let mut img = Image::new(
        Extent3d { width: 1, height: h as u32, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = ImageSampler::nearest();
    img
}

/// Active screen rectangle inside the window (logical pixels), updated every resize.
#[derive(Resource, Clone, Copy, Debug)]
pub struct ViewportRect {
    pub width: f32,
    pub height: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl Default for ViewportRect {
    fn default() -> Self {
        Self {
            width: render::WIDTH as f32 * 3.0,
            height: render::HEIGHT as f32 * 3.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }
}

impl VideoConfig {
    /// Computes the exact drawn rectangle for a given window size.
    pub fn compute_viewport(&self, win_w: f32, win_h: f32) -> ViewportRect {
        let safe_w = win_w.max(render::WIDTH as f32);
        let safe_h = win_h.max(render::HEIGHT as f32);
        let target_aspect = match self.aspect_mode {
            AspectMode::Crt4x3 => 4.0 / 3.0,
            AspectMode::Square => render::WIDTH as f32 / render::HEIGHT as f32,
            AspectMode::Stretch => safe_w / safe_h,
        };

        let (mut draw_w, mut draw_h) = match self.scale_mode {
            ScaleMode::Fixed(s) => {
                let s = s.clamp(1, 6) as f32;
                let h = render::HEIGHT as f32 * s;
                let w = match self.aspect_mode {
                    AspectMode::Crt4x3 => (h * (4.0 / 3.0)).round(),
                    _ => render::WIDTH as f32 * s,
                };
                if w > safe_w || h > safe_h {
                    let clamp = (safe_w / w).min(safe_h / h);
                    ((w * clamp).floor(), (h * clamp).floor())
                } else {
                    (w, h)
                }
            }
            ScaleMode::Integer => {
                let base_w = match self.aspect_mode {
                    AspectMode::Crt4x3 => (render::HEIGHT as f32 * (4.0 / 3.0)).round(),
                    _ => render::WIDTH as f32,
                };
                let max_h = (safe_h / render::HEIGHT as f32).floor().max(1.0);
                let max_w = (safe_w / base_w).floor().max(1.0);
                let factor = max_h.min(max_w).max(1.0);
                let h = render::HEIGHT as f32 * factor;
                let w = match self.aspect_mode {
                    AspectMode::Crt4x3 => (h * (4.0 / 3.0)).round(),
                    _ => render::WIDTH as f32 * factor,
                };
                (w, h)
            }
            ScaleMode::AutoFit => {
                if self.aspect_mode == AspectMode::Stretch {
                    (safe_w, safe_h)
                } else if safe_w / safe_h > target_aspect {
                    ((safe_h * target_aspect).round(), safe_h)
                } else {
                    (safe_w, (safe_w / target_aspect).round())
                }
            }
        };

        draw_w = draw_w.max(render::WIDTH as f32);
        draw_h = draw_h.max(render::HEIGHT as f32);

        ViewportRect {
            width: draw_w,
            height: draw_h,
            offset_x: ((safe_w - draw_w) * 0.5).floor(),
            offset_y: ((safe_h - draw_h) * 0.5).floor(),
        }
    }

    /// Computes logical OS window dimensions from `scale_multiplier` for Windowed mode.
    pub fn windowed_size(&self) -> (u32, u32) {
        let s = self.scale_multiplier.clamp(1, 6);
        let h = render::HEIGHT as u32 * s;
        let w = match self.aspect_mode {
            AspectMode::Crt4x3 => ((h as f32) * (4.0 / 3.0)).round() as u32,
            _ => render::WIDTH as u32 * s,
        };
        (w, h)
    }

    pub fn cycle_display_mode(&mut self) {
        self.display_mode = match self.display_mode {
            DisplayMode::Windowed => DisplayMode::Borderless,
            DisplayMode::Borderless => DisplayMode::Exclusive,
            DisplayMode::Exclusive => DisplayMode::Windowed,
        };
    }

    pub fn cycle_aspect(&mut self) {
        self.aspect_mode = match self.aspect_mode {
            AspectMode::Square => AspectMode::Crt4x3,
            AspectMode::Crt4x3 => AspectMode::Stretch,
            AspectMode::Stretch => AspectMode::Square,
        };
    }

    pub fn toggle_integer(&mut self) {
        self.scale_mode = match self.scale_mode {
            ScaleMode::Integer => ScaleMode::AutoFit,
            _ => ScaleMode::Integer,
        };
    }

    pub fn step_multiplier(&mut self, delta: i32) {
        let next = (self.scale_multiplier as i32 + delta).clamp(1, 6) as u32;
        self.scale_multiplier = next;
        self.scale_mode = ScaleMode::Fixed(next);
    }

    pub fn toggle_filter(&mut self) {
        self.filter_mode = match self.filter_mode {
            FilterMode::Nearest => FilterMode::Linear,
            FilterMode::Linear => FilterMode::Nearest,
        };
    }

    pub fn cycle_scanlines(&mut self) {
        self.scanlines = match self.scanlines {
            ScanlineMode::Off => ScanlineMode::Subtle,
            ScanlineMode::Subtle => ScanlineMode::Medium,
            ScanlineMode::Medium => ScanlineMode::Off,
        };
    }
}

/// Converts a window cursor position into 320 x 224 VDP coordinates, accounting for
/// active letterboxing/pillarboxing and aspect ratio scaling.
pub fn window_to_vdp(cursor: Vec2, vp: &ViewportRect) -> Option<(i32, i32)> {
    let x = (cursor.x - vp.offset_x) * render::WIDTH as f32 / vp.width;
    let y = (cursor.y - vp.offset_y) * render::HEIGHT as f32 / vp.height;
    if (0.0..render::WIDTH as f32).contains(&x) && (0.0..render::HEIGHT as f32).contains(&y) {
        Some((x.floor() as i32, y.floor() as i32))
    } else {
        None
    }
}

/// Set to `true` while the ROM locator screen is showing so the window stays in standard
/// Windowed mode and users can drag-and-drop their ROM file onto it.
#[derive(Resource, Default, Debug)]
pub struct RomLocatorActive(pub bool);

#[derive(Default, PartialEq, Eq)]
pub struct LastWindowSync {
    initialized: bool,
    mode: Option<DisplayMode>,
    monitor: Option<MonitorChoice>,
    monitor_count: usize,
    size: (u32, u32),
}

/// Applies DisplayMode (Windowed, Borderless, Exclusive), selected Monitor, and Windowed
/// resolution multiplier only when the effective settings actually change.
pub fn sync_window_mode(
    video: Res<VideoConfig>,
    monitors: Res<AvailableMonitors>,
    locator: Res<RomLocatorActive>,
    mut last: Local<LastWindowSync>,
    mut windows: Query<&mut Window>,
) {
    let effective_mode = if locator.0 { DisplayMode::Windowed } else { video.display_mode };
    let size = video.windowed_size();
    let monitor_count = monitors.monitors.len();

    if !last.initialized {
        last.initialized = true;
        last.mode = Some(effective_mode);
        last.monitor = Some(video.monitor);
        last.monitor_count = monitor_count;
        last.size = size;
        return;
    }

    let mode_changed = last.mode != Some(effective_mode);
    let monitor_changed = last.monitor != Some(video.monitor)
        || (matches!(video.monitor, MonitorChoice::Index(_)) && last.monitor_count != monitor_count);
    let size_changed = last.size != size;

    if !mode_changed && !monitor_changed && !(effective_mode == DisplayMode::Windowed && size_changed) {
        return;
    }

    let Ok(mut window) = windows.single_mut() else { return };
    let mon_sel = video.monitor.to_monitor_selection(&monitors);

    if mode_changed || (effective_mode != DisplayMode::Windowed && monitor_changed) {
        window.mode = effective_mode.to_window_mode(mon_sel);
    }
    if effective_mode == DisplayMode::Windowed {
        if size_changed || mode_changed {
            window.resolution.set(size.0 as f32, size.1 as f32);
        }
        if monitor_changed && video.monitor != MonitorChoice::Current {
            window.position = WindowPosition::Centered(mon_sel);
        }
    }

    last.mode = Some(effective_mode);
    last.monitor = Some(video.monitor);
    last.monitor_count = monitor_count;
    last.size = size;
}

/// Updates the VDP sprite size, texture filter sampler, and CRT scanline overlay whenever
/// the window resizes or video settings change.
pub fn sync_viewport(
    video: Res<VideoConfig>,
    windows: Query<&Window>,
    mut viewport: ResMut<ViewportRect>,
    mut screen_sprites: Query<&mut Sprite, (With<ScreenSprite>, Without<ScanlineSprite>)>,
    mut scanline_sprites: Query<(&mut Sprite, &mut Visibility), (With<ScanlineSprite>, Without<ScreenSprite>)>,
    mut images: ResMut<Assets<Image>>,
) {
    let Ok(window) = windows.single() else { return };
    let next = video.compute_viewport(window.width(), window.height());
    *viewport = next;
    let size = Some(Vec2::new(next.width, next.height));

    for mut sprite in &mut screen_sprites {
        sprite.custom_size = size;
        if video.is_changed()
            && let Some(mut image) = images.get_mut(&sprite.image)
        {
            image.sampler = match video.filter_mode {
                FilterMode::Nearest => ImageSampler::nearest(),
                FilterMode::Linear => ImageSampler::linear(),
            };
        }
    }

    for (mut sprite, mut vis) in &mut scanline_sprites {
        sprite.custom_size = size;
        *vis = if video.scanlines == ScanlineMode::Off {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
        if video.is_changed()
            && let Some(mut image) = images.get_mut(&sprite.image)
        {
            *image = build_scanline_image(video.scanlines);
        }
    }
}

/// Handles display hotkeys: F11 / Alt+Enter (display mode), F5 (aspect), F6 (integer),
/// F7 (texture filter), F8 (scanlines), [ / ] (scale multiplier).
pub fn video_hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    mut video: ResMut<VideoConfig>,
) {
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    if keys.just_pressed(KeyCode::F11) || (alt && keys.just_pressed(KeyCode::Enter)) {
        video.cycle_display_mode();
    }
    if keys.just_pressed(KeyCode::F5) {
        video.cycle_aspect();
    }
    if keys.just_pressed(KeyCode::F6) {
        video.toggle_integer();
    }
    if keys.just_pressed(KeyCode::F7) {
        video.toggle_filter();
    }
    if keys.just_pressed(KeyCode::F8) {
        video.cycle_scanlines();
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        video.step_multiplier(-1);
    }
    if keys.just_pressed(KeyCode::BracketRight) {
        video.step_multiplier(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_modes_map_to_bevy_window_modes() {
        let mon = MonitorSelection::Primary;
        assert_eq!(DisplayMode::Windowed.to_window_mode(mon), WindowMode::Windowed);
        assert_eq!(
            DisplayMode::Borderless.to_window_mode(mon),
            WindowMode::BorderlessFullscreen(MonitorSelection::Primary)
        );
        assert_eq!(
            DisplayMode::Exclusive.to_window_mode(mon),
            WindowMode::Fullscreen(MonitorSelection::Primary, VideoModeSelection::Current)
        );
    }

    #[test]
    fn windowed_size_respects_dynamic_multiplier() {
        let cfg = VideoConfig {
            scale_multiplier: 4,
            aspect_mode: AspectMode::Square,
            ..Default::default()
        };
        assert_eq!(cfg.windowed_size(), (1280, 896));
    }

    #[test]
    fn window_to_vdp_maps_center_accurately() {
        let vp = ViewportRect { width: 1440.0, height: 1080.0, offset_x: 240.0, offset_y: 0.0 };
        assert_eq!(window_to_vdp(Vec2::new(960.0, 540.0), &vp), Some((160, 112)));
        assert_eq!(window_to_vdp(Vec2::new(10.0, 540.0), &vp), None);
    }
}
