//! Dr. Robotnik's Mean Bean Machine — Bevy front end: a window, keyboard/gamepad pads,
//! dynamic resolution scaling, monitor selection, display modes, CRT scanlines, texture
//! filtering, ESC pause menu with save-and-resume, and sound.
//!
//! Run with a path to your US ROM (`bean-machine path/to/rom.bin`), set `MBM_ROM`, or run
//! with neither and drop the file onto the window (its path is remembered for next time).
//!
//! Keyboard P1: arrows, Z/X/C (A/B/C), Enter (Start). Keyboard P2: WASD, J/K/L, RShift.
//! Controllers: plug in up to 2 gamepads (D-pad or left stick, face/shoulder buttons).
//!
//! Fork CLI options:
//!   --display-mode MODE  `windowed`, `borderless`, or `exclusive`
//!   --monitor TARGET     `primary`, `current`, or monitor number (`1`, `2`, ...)
//!   --scale N            scale multiplier (`1`..`6`), or `auto` / `integer`
//!   --aspect MODE        `square` (10:7), `4:3` (CRT DAR), or `stretch`
//!   --filter MODE        `nearest` (sharp pixels) or `linear`
//!   --scanlines MODE     `off`, `subtle`, or `medium` CRT scanline mask
//!   --deadzone FLOAT     left analog stick deadzone (`0.10`..`0.85`)
//!   --pad-layout NAME    `modern`, `genesis`, or `shoulders`
//!
//! Fork runtime hotkeys:
//!   ESC / Pad Select     open / close Pause Menu (Resume, Video Options, Save and Quit)
//!   F2                   open / close in-game Video Output Options menu
//!   F11 / Alt+Enter      cycle Display Mode (Windowed -> Borderless -> Exclusive)
//!   F5                   cycle aspect ratio (Square -> CRT 4:3 -> Stretch)
//!   F6                   toggle integer pixel scaling
//!   F7                   toggle Nearest / Linear texture filter
//!   F8                   cycle CRT scanlines (Off -> Subtle -> Medium)
//!   [ / ]                step resolution scale multiplier down / up (1x..6x)
//!   F9                   save raw 320x224 PPM capture
//!
//! `MBM_MUTE=1` silences audio. `MBM_INPUT_LOG=1` logs live controller events to stderr.
//! `MBM_CONSOLE=jp` / `eu` selects Japanese / European console region.
//! `--host [PORT]`, `--join IP[:PORT]`, and `--delay FRAMES` start netplay.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bean_machine::config;
use bean_machine::game::{Game, Status};
use bean_machine::input::{
    ActiveGamepads, GamepadLayout, InputConfig, LinuxJoydev, MenuStickState, gamepad_menu_inputs,
    gamepad_pause_menu_inputs, gamepad_pause_pressed, gamepad_video_menu_inputs,
    log_connected_gamepads, read_pads,
};
use bean_machine::locate::{self, Locate};
use bean_machine::netmenu::{Action, Input, NetMenu, Screen};
use bean_machine::netplay::{self, Session, State};
use bean_machine::pausemenu::{PauseMenu, PauseMenuAction, PauseMenuInput};
use bean_machine::rollback::{self, Rollback};
use bean_machine::savegame::{self, InputRecorder};
use bean_machine::sound::Cue;
use bean_machine::video::{
    AspectMode, AvailableMonitors, DisplayMode, FilterMode, MonitorChoice, RomLocatorActive,
    ScaleMode, ScanlineMode, ScanlineSprite, ScreenSprite, VideoConfig, ViewportRect,
    build_scanline_image, sync_monitors, sync_viewport, sync_window_mode, video_hotkeys,
    window_to_vdp,
};
use bean_machine::videomenu::{VideoMenu, VideoMenuAction, VideoMenuInput};
use bean_machine::{render, rom};
use bevy::asset::RenderAssetUsages;
use bevy::audio::AddAudioSource;
use bevy::ecs::system::SystemParam;
use bevy::image::ImageSampler;
use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::{FileDragAndDrop, MonitorSelection, WindowMode, WindowPosition};

/// The random seed as the boot code leaves it (the game draws from it every frame, so
/// what follows depends on when buttons are pressed, as on the console).
const BOOT_SEED: u32 = 0x7FE7_B46A;
const TITLE: &str = "Dr. Robotnik's Mean Bean Machine";

#[derive(Resource)]
struct Front {
    /// The game on this machine (under the network menus, and again afterwards).
    game: Game,
    /// Deterministic RLE input recorder used by Save and Quit.
    recorder: InputRecorder,
    screen: Handle<Image>,
    /// Frames shown since the game reached something not ported yet.
    linger: u32,
    menu: NetMenu,
    menu_open: bool,
    /// The menus opened this frame: the key that opened them isn't for them.
    menu_fresh: bool,
    net: Option<Online>,
    /// Brief mute window (<= 15 frames) after closing a menu so stale button holds don't leak,
    /// without ever locking out a controller with analog stick drift.
    mute_frames: u8,
    rom_hash: u64,
    port: u16,
    delay: u8,
    ticks: u32,
    audio: Audio,
    title: String,
}

/// A connection, and once it's up, the lobby and then the match.
struct Online {
    session: Session,
    play: Option<Rollback<rollback::Online>>,
}

impl Online {
    fn new(session: Session) -> Online {
        Online { session, play: None }
    }

    /// The lobby or match as it stands, while connected.
    fn shown(&self) -> Option<&rollback::Online> {
        self.play.as_ref().filter(|_| *self.session.state() == State::Playing).map(Rollback::state)
    }
}

/// What the command line asks for.
#[derive(Default)]
struct Args {
    rom: Option<PathBuf>,
    host: Option<u16>,
    join: Option<String>,
    delay: Option<u8>,
    display_mode: Option<DisplayMode>,
    monitor: Option<MonitorChoice>,
    scale_mode: Option<ScaleMode>,
    aspect_mode: Option<AspectMode>,
    filter_mode: Option<FilterMode>,
    scanlines: Option<ScanlineMode>,
    deadzone: Option<f32>,
    pad_layout: Option<GamepadLayout>,
}

fn args() -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = std::env::args().skip(1).peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--host" => {
                let port = it.next_if(|p| !p.starts_with("--") && p.parse::<u16>().is_ok());
                out.host = Some(port.map_or(netplay::DEFAULT_PORT, |p| p.parse().unwrap()));
            }
            "--join" => out.join = Some(it.next().ok_or("--join needs an address (IP or IP:PORT)")?),
            "--delay" => {
                let d = it.next().and_then(|d| d.parse().ok()).filter(|&d| d <= netplay::MAX_DELAY);
                out.delay = Some(d.ok_or(format!("--delay needs a number of frames, 0 to {}", netplay::MAX_DELAY))?);
            }
            "--display-mode" => {
                let v = it.next().ok_or("--display-mode needs windowed, borderless, or exclusive")?;
                out.display_mode = Some(match v.as_str() {
                    "windowed" => DisplayMode::Windowed,
                    "borderless" => DisplayMode::Borderless,
                    "exclusive" | "fullscreen" => DisplayMode::Exclusive,
                    _ => return Err(format!("unknown --display-mode {v}")),
                });
            }
            "--monitor" => {
                let v = it.next().ok_or("--monitor needs primary, current, or a 1-based index")?;
                out.monitor = Some(match v.as_str() {
                    "primary" => MonitorChoice::Primary,
                    "current" => MonitorChoice::Current,
                    n => {
                        let parsed = n
                            .parse::<usize>()
                            .map_err(|_| format!("unknown --monitor {v} (use primary, current, or 1, 2, ...)"))?;
                        MonitorChoice::Index(parsed.saturating_sub(1))
                    }
                });
            }
            "--scale" => {
                let v = it.next().ok_or("--scale needs auto, integer, or 1..6")?;
                out.scale_mode = Some(match v.as_str() {
                    "auto" => ScaleMode::AutoFit,
                    "integer" => ScaleMode::Integer,
                    n => ScaleMode::Fixed(
                        n.parse::<u32>()
                            .ok()
                            .filter(|&x| (1..=6).contains(&x))
                            .ok_or("--scale must be auto, integer, or 1..6")?,
                    ),
                });
            }
            "--integer" => out.scale_mode = Some(ScaleMode::Integer),
            "--aspect" => {
                let v = it.next().ok_or("--aspect needs square, 4:3, or stretch")?;
                out.aspect_mode = Some(match v.as_str() {
                    "square" => AspectMode::Square,
                    "4:3" | "crt" => AspectMode::Crt4x3,
                    "stretch" => AspectMode::Stretch,
                    _ => return Err(format!("unknown --aspect {v}")),
                });
            }
            "--filter" => {
                let v = it.next().ok_or("--filter needs nearest or linear")?;
                out.filter_mode = Some(match v.as_str() {
                    "nearest" => FilterMode::Nearest,
                    "linear" => FilterMode::Linear,
                    _ => return Err(format!("unknown --filter {v}")),
                });
            }
            "--scanlines" => {
                let v = it.next().ok_or("--scanlines needs off, subtle, or medium")?;
                out.scanlines = Some(match v.as_str() {
                    "off" => ScanlineMode::Off,
                    "subtle" | "low" => ScanlineMode::Subtle,
                    "medium" | "med" => ScanlineMode::Medium,
                    _ => return Err(format!("unknown --scanlines {v}")),
                });
            }
            "--deadzone" => {
                let v = it.next().ok_or("--deadzone needs a float 0.10..0.85")?;
                let dz: f32 = v.parse().map_err(|_| "--deadzone must be a float")?;
                out.deadzone = Some(dz.clamp(0.10, 0.85));
            }
            "--pad-layout" => {
                let v = it.next().ok_or("--pad-layout needs modern, genesis, or shoulders")?;
                out.pad_layout = Some(match v.as_str() {
                    "modern" => GamepadLayout::Modern,
                    "genesis" => GamepadLayout::Genesis,
                    "shoulders" => GamepadLayout::Shoulders,
                    _ => return Err(format!("unknown --pad-layout {v}")),
                });
            }
            _ if a.starts_with("--") => return Err(format!("unknown option {a}")),
            _ => out.rom = Some(PathBuf::from(a)),
        }
    }
    if out.host.is_some() && out.join.is_some() {
        return Err("--host or --join, not both".into());
    }
    Ok(out)
}

fn apply_cli_overrides(args: &Args, video: &mut VideoConfig, input: &mut InputConfig) {
    if let Some(dm) = args.display_mode {
        video.display_mode = dm;
    }
    if let Some(mon) = args.monitor {
        video.monitor = mon;
    }
    if let Some(m) = args.scale_mode {
        video.scale_mode = m;
        if let ScaleMode::Fixed(n) = m {
            video.scale_multiplier = n;
        }
    }
    if let Some(a) = args.aspect_mode {
        video.aspect_mode = a;
    }
    if let Some(f) = args.filter_mode {
        video.filter_mode = f;
    }
    if let Some(sl) = args.scanlines {
        video.scanlines = sl;
    }
    if let Some(dz) = args.deadzone {
        input.deadzone = dz;
    }
    if let Some(layout) = args.pad_layout {
        input.layout = layout;
        input.custom_map = layout.map();
    }
}

/// Where to look for the ROM: the command line, `MBM_ROM`, the last run's, then (for
/// development) the research repository's.
fn rom_path(args: &Args) -> Option<PathBuf> {
    args.rom.clone().or_else(|| std::env::var_os("MBM_ROM").map(PathBuf::from)).or_else(locate::saved).or_else(|| {
        let f = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bean-machine-re/rom_path.txt");
        std::fs::read_to_string(f).ok().map(|s| PathBuf::from(s.trim()))
    })
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("{e}");
    std::process::exit(2);
}

/// Hosting or joining from the command line.
#[derive(Resource)]
struct Start(Option<Action>);

/// Bundled read-only menu/video resources so Bevy systems stay well under the 16-parameter limit.
#[derive(SystemParam)]
struct MenuEnv<'w> {
    viewport: Res<'w, ViewportRect>,
    monitors: Res<'w, AvailableMonitors>,
    video_cfg: Res<'w, VideoConfig>,
    input_cfg: Res<'w, InputConfig>,
    video_menu: Res<'w, VideoMenu>,
    joydev: Res<'w, LinuxJoydev>,
}

#[cfg(target_os = "linux")]
fn prefer_x11_if_available() {
    // winit 0.30's native Wayland backend breaks FileDragAndDrop (the drag cursor sticks at
    // the window edge on KDE/GNOME Wayland) and ignores WindowPosition/monitor placement.
    // When XWayland (DISPLAY) is running, unsetting WAYLAND_DISPLAY selects X11 cleanly so
    // ROM drag-and-drop and monitor selection work reliably. Set MBM_WAYLAND=1 to opt out.
    if std::env::var_os("MBM_WAYLAND").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("DISPLAY").is_some()
    {
        // SAFETY: invoked at the start of main() before any worker threads exist.
        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::remove_var("WAYLAND_SOCKET");
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    prefer_x11_if_available();

    let args = args().unwrap_or_else(|e| fail(e));
    let (mut video_cfg, mut input_cfg) = config::load();
    apply_cli_overrides(&args, &mut video_cfg, &mut input_cfg);
    let (init_w, init_h) = video_cfg.windowed_size();
    let init_mon = match video_cfg.monitor {
        MonitorChoice::Primary => MonitorSelection::Primary,
        MonitorChoice::Current => MonitorSelection::Current,
        MonitorChoice::Index(idx) => MonitorSelection::Index(idx),
    };

    // Without a ROM that works, the ROM screen comes up first in a normal draggable window.
    let path = rom_path(&args);
    let finding = match path.as_deref().map(|p| (p, rom::install_from(p))) {
        Some((p, Ok(()))) => {
            remember(p);
            None
        }
        Some((p, Err(e))) => Some(Finding::new(Locate::new(Some(p), Some(e)))),
        None => Some(Finding::new(Locate::new(None, None))),
    };
    let locator_active = finding.is_some();
    let init_mode = if locator_active {
        WindowMode::Windowed
    } else {
        video_cfg.display_mode.to_window_mode(init_mon)
    };
    let init_pos = if locator_active || video_cfg.monitor == MonitorChoice::Current {
        WindowPosition::Automatic
    } else {
        WindowPosition::Centered(init_mon)
    };

    let start = match (args.host, args.join) {
        (Some(_), _) => Some(Action::Host),
        (_, Some(addr)) => Some(Action::Join(addr)),
        _ => None,
    };
    let mut app = App::new();
    if let Some(finding) = finding {
        app.insert_resource(finding);
    }
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: TITLE.into(),
                resolution: (init_w, init_h).into(),
                mode: init_mode,
                position: init_pos,
                resizable: true,
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::BLACK))
        .insert_resource(Time::<Fixed>::from_hz(60.0))
        .insert_resource(video_cfg)
        .insert_resource(input_cfg)
        .insert_resource(RomLocatorActive(locator_active))
        .insert_resource(AvailableMonitors::default())
        .insert_resource(ActiveGamepads::default())
        .insert_resource(LinuxJoydev::start())
        .insert_resource(MenuStickState::default())
        .insert_resource(VideoMenu::new())
        .insert_resource(PauseMenu::new())
        .insert_resource(ViewportRect::default())
        .insert_resource(Settings { port: args.host.unwrap_or(netplay::DEFAULT_PORT), delay: args.delay.unwrap_or(netplay::DEFAULT_DELAY) })
        .insert_resource(Start(start))
        .insert_resource(Glitch { log: std::env::var_os("MBM_GLITCH_LOG").is_some(), last: vec![], shots: 0 })
        .add_audio_source::<Speaker>()
        .add_systems(Startup, setup)
        .add_systems(FixedUpdate, step.run_if(resource_exists::<Front>))
        .add_systems(
            Update,
            (
                sync_monitors,
                log_connected_gamepads,
                video_hotkeys,
                pause_menu_ui,
                video_menu_ui,
                sync_window_mode,
                sync_viewport,
            )
                .chain(),
        )
        .add_systems(Update, (ui, show).chain().after(sync_viewport).run_if(resource_exists::<Front>))
        .add_systems(Update, find_rom.after(sync_viewport).run_if(resource_exists::<Finding>))
        .run();
}

#[derive(Resource)]
struct Settings {
    port: u16,
    delay: u8,
}

#[allow(clippy::too_many_arguments)]
fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut speakers: ResMut<Assets<Speaker>>,
    settings: Res<Settings>,
    video: Res<VideoConfig>,
    viewport: Res<ViewportRect>,
    mut start: ResMut<Start>,
    mut pause_menu: ResMut<PauseMenu>,
    finding: Option<Res<Finding>>,
) {
    let buffer = Arc::new(Mutex::new(VecDeque::new()));
    let speaker = speakers.add(Speaker { buffer: buffer.clone(), mute: std::env::var_os("MBM_MUTE").is_some() });
    commands.spawn(AudioPlayer(speaker));
    let mut image = Image::new(
        Extent3d { width: render::WIDTH as u32, height: render::HEIGHT as u32, depth_or_array_layers: 1 },
        TextureDimension::D2,
        vec![0; render::WIDTH * render::HEIGHT * 4],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = match video.filter_mode {
        FilterMode::Nearest => ImageSampler::nearest(),
        FilterMode::Linear => ImageSampler::linear(),
    };
    let screen = images.add(image);
    let scanline_tex = images.add(build_scanline_image(video.scanlines));
    commands.spawn(Camera2d);
    commands.spawn((
        ScreenSprite,
        Sprite {
            image: screen.clone(),
            custom_size: Some(Vec2::new(viewport.width, viewport.height)),
            ..default()
        },
    ));
    commands.spawn((
        ScanlineSprite,
        Sprite {
            image: scanline_tex,
            custom_size: Some(Vec2::new(viewport.width, viewport.height)),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, 1.0),
        if video.scanlines == ScanlineMode::Off { Visibility::Hidden } else { Visibility::Visible },
    ));
    let output = Output { screen, buffer };
    if finding.is_none() {
        commands.insert_resource(begin(&output, &settings, &mut start, &mut pause_menu));
    }
    commands.insert_resource(output);
}

/// The game's picture and the audio output's buffer: made at startup, before the ROM
/// may be in.
#[derive(Resource)]
struct Output {
    screen: Handle<Image>,
    buffer: Arc<Mutex<VecDeque<f32>>>,
}

/// The game, once the ROM is in (and hosting or joining, if the command line asked).
fn begin(
    output: &Output,
    settings: &Settings,
    start: &mut Start,
    pause_menu: &mut PauseMenu,
) -> Front {
    let game = boot(BOOT_SEED).expect("starting the game");
    let console = game.engine.console;
    let rom_hash = netplay::hash(rom::get().unwrap());
    let mut front = Front {
        game,
        recorder: InputRecorder::new(BOOT_SEED, console),
        screen: output.screen.clone(),
        linger: 0,
        menu: NetMenu::new(),
        menu_open: false,
        menu_fresh: false,
        net: None,
        mute_frames: 0,
        rom_hash,
        port: settings.port,
        delay: settings.delay,
        ticks: 0,
        audio: Audio::new(output.buffer.clone()),
        title: TITLE.into(),
    };
    if let Some(action) = start.0.take() {
        front.menu_open = true;
        if let Action::Join(addr) = &action {
            front.menu.address = addr.clone();
        }
        act(&mut front, action);
    } else if let Some(saved) = savegame::load()
        && saved.rom_hash == rom_hash
    {
        pause_menu.open_startup_resume(savegame::summary(&saved));
    }
    front
}

/// Saves the ROM's path for the next run (unless it's the one saved already).
fn remember(path: &std::path::Path) {
    if locate::saved().as_deref() != std::path::absolute(path).ok().as_deref()
        && let Err(e) = locate::save(path)
    {
        eprintln!("couldn't remember the ROM's path: {e}");
    }
}

/// The ROM screen while it's up: what it shows, and the file picker while that's open.
#[derive(Resource)]
struct Finding {
    screen: Locate,
    /// What the file picker (on a thread of its own) chose, once it closes.
    picker: Option<Mutex<std::sync::mpsc::Receiver<Option<PathBuf>>>>,
    ticks: u32,
}

impl Finding {
    fn new(screen: Locate) -> Finding {
        Finding { screen, picker: None, ticks: 0 }
    }
}

/// Bevy Update system for the ESC Pause Menu (Resume / Video Options / Save and Quit)
/// and Startup Saved-Game Resume prompt.
#[allow(clippy::too_many_arguments)]
fn pause_menu_ui(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    gamepads: Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: Res<LinuxJoydev>,
    viewport: Res<ViewportRect>,
    input_cfg: Res<InputConfig>,
    mut stick_state: ResMut<MenuStickState>,
    mut pause_menu: ResMut<PauseMenu>,
    mut video_menu: ResMut<VideoMenu>,
    mut front: Option<ResMut<Front>>,
    mut exit: MessageWriter<AppExit>,
) {
    pause_menu.tick();
    if video_menu.open || video_menu.just_closed {
        return;
    }
    let Some(ref mut front) = front else {
        return;
    };
    let online_playing = front.net.as_ref().is_some_and(|n| *n.session.state() == State::Playing);
    if front.menu_open || online_playing {
        return;
    }

    if !pause_menu.open {
        if keys.just_pressed(KeyCode::Escape)
            || gamepad_pause_pressed(&gamepads, &joydev, &input_cfg, &mut stick_state)
        {
            pause_menu.open_in_game();
        }
        return;
    }

    let mut events = gamepad_pause_menu_inputs(&gamepads, &joydev, &input_cfg, &mut stick_state);
    if keys.just_pressed(KeyCode::ArrowUp) || keys.just_pressed(KeyCode::KeyW) {
        events.push(PauseMenuInput::Up);
    }
    if keys.just_pressed(KeyCode::ArrowDown) || keys.just_pressed(KeyCode::KeyS) {
        events.push(PauseMenuInput::Down);
    }
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        events.push(PauseMenuInput::Confirm);
    }
    if keys.just_pressed(KeyCode::Escape) {
        events.push(PauseMenuInput::Back);
    }
    if mouse.just_pressed(MouseButton::Left)
        && let Ok(w) = windows.single()
        && let Some(at) = w.cursor_position()
        && let Some((x, y)) = window_to_vdp(at, &viewport)
    {
        events.push(PauseMenuInput::Click(x, y));
    }

    for ev in events {
        match pause_menu.input(ev) {
            Some(PauseMenuAction::Resume) => {
                front.mute_frames = 12;
            }
            Some(PauseMenuAction::OpenVideoOptions) => {
                video_menu.open_from_pause();
            }
            Some(PauseMenuAction::SaveAndQuit) => {
                let snapshot = front.recorder.snapshot(front.rom_hash, &front.game);
                match savegame::save(&snapshot) {
                    Ok(()) => {
                        exit.write(AppExit::Success);
                    }
                    Err(e) => {
                        eprintln!("couldn't save savegame.dat: {e}");
                        pause_menu.notice = Some("SAVE FAILED!".into());
                    }
                }
            }
            Some(PauseMenuAction::LoadSavedGame) => {
                if let Some(saved) = savegame::load() {
                    match savegame::restore(&saved) {
                        Ok((game, recorder)) => {
                            front.game = game;
                            front.recorder = recorder;
                            front.linger = 0;
                            front.mute_frames = 15;
                            savegame::clear();
                        }
                        Err(e) => {
                            eprintln!("couldn't restore saved game: {e}");
                            pause_menu.reopen();
                            pause_menu.notice = Some("LOAD FAILED".into());
                        }
                    }
                }
            }
            Some(PauseMenuAction::StartNewGame) => {
                savegame::clear();
                front.mute_frames = 12;
            }
            None => {}
        }
    }
}

/// Bevy Update system routing F2, keyboard arrows, gamepad D-pad/stick, and VDP clicks
/// to `VideoMenu` (opened from the Pause Menu or via F2).
#[allow(clippy::too_many_arguments)]
fn video_menu_ui(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    gamepads: Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: Res<LinuxJoydev>,
    viewport: Res<ViewportRect>,
    monitors: Res<AvailableMonitors>,
    mut video_cfg: ResMut<VideoConfig>,
    input_cfg: Res<InputConfig>,
    mut stick_state: ResMut<MenuStickState>,
    mut video_menu: ResMut<VideoMenu>,
    mut pause_menu: ResMut<PauseMenu>,
) {
    video_menu.tick();
    if keys.just_pressed(KeyCode::F2) {
        if video_menu.open {
            let return_to_pause = video_menu.return_to_pause;
            video_menu.toggle();
            if return_to_pause {
                pause_menu.reopen();
            }
        } else if pause_menu.open {
            pause_menu.open = false;
            video_menu.open_from_pause();
        } else {
            video_menu.open_standalone();
        }
        return;
    }

    if !video_menu.open {
        return;
    }

    let mut events = gamepad_video_menu_inputs(&gamepads, &joydev, &input_cfg, &mut stick_state);
    if keys.just_pressed(KeyCode::ArrowUp) {
        events.push(VideoMenuInput::Up);
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        events.push(VideoMenuInput::Down);
    }
    if keys.just_pressed(KeyCode::ArrowLeft) {
        events.push(VideoMenuInput::Left);
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        events.push(VideoMenuInput::Right);
    }
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        events.push(VideoMenuInput::Confirm);
    }
    if keys.just_pressed(KeyCode::Escape) {
        events.push(VideoMenuInput::Back);
    }
    if mouse.just_pressed(MouseButton::Left)
        && let Ok(w) = windows.single()
        && let Some(at) = w.cursor_position()
        && let Some((x, y)) = window_to_vdp(at, &viewport)
    {
        events.push(VideoMenuInput::Click(x, y));
    }

    let monitor_count = monitors.monitors.len();
    for ev in events {
        match video_menu.input(ev, &mut video_cfg, monitor_count) {
            Some(VideoMenuAction::ApplyAndSave) => {
                if let Err(e) = config::save(&video_cfg, &input_cfg) {
                    eprintln!("couldn't save settings.cfg: {e}");
                }
            }
            Some(VideoMenuAction::Close) => {
                if video_menu.return_to_pause {
                    video_menu.return_to_pause = false;
                    pause_menu.reopen();
                }
            }
            None => {}
        }
    }
}

/// The ROM screen: keys, clicks, dropped files and the file picker, until a ROM works;
/// then the game starts (and the ROM's path is saved).
#[allow(clippy::too_many_arguments)]
fn find_rom(
    mut commands: Commands,
    typed: MessageReader<KeyboardInput>,
    mut drops: MessageReader<FileDragAndDrop>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    gamepads: Query<(Entity, &Gamepad, Option<&Name>)>,
    env: MenuEnv,
    mut stick_state: ResMut<MenuStickState>,
    mut pause_menu: ResMut<PauseMenu>,
    mut finding: ResMut<Finding>,
    output: Res<Output>,
    settings: Res<Settings>,
    mut start: ResMut<Start>,
    mut images: ResMut<Assets<Image>>,
    mut exit: MessageWriter<AppExit>,
) {
    let finding = &mut *finding;
    finding.ticks += 1;
    let mut actions = vec![];
    let picked = finding.picker.as_ref().map(|p| p.lock().unwrap().try_recv());
    if let Some(picked @ (Ok(_) | Err(std::sync::mpsc::TryRecvError::Disconnected))) = picked {
        let chosen = picked.ok().flatten();
        finding.picker = None;
        finding.screen.browsing = false;
        actions.extend(chosen.map(|p| finding.screen.dropped(&p)));
    }
    for drop in drops.read() {
        if let FileDragAndDrop::DroppedFile { path_buf, .. } = drop {
            actions.push(finding.screen.dropped(path_buf));
        }
    }
    if !env.video_menu.open && !env.video_menu.just_closed {
        let mut evs = inputs(typed, &mouse, &windows, &env.viewport);
        evs.extend(gamepad_menu_inputs(&gamepads, &env.joydev, &env.input_cfg, &mut stick_state));
        for input in evs {
            actions.extend(finding.screen.input(input));
        }
    }
    for action in actions {
        match action {
            locate::Action::Browse => {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let chosen = rfd::FileDialog::new()
                        .set_title("Your Mean Bean Machine ROM")
                        .add_filter("Mega Drive ROM", &["bin", "md", "gen"])
                        .add_filter("All files", &["*"])
                        .pick_file();
                    let _ = tx.send(chosen);
                });
                finding.picker = Some(Mutex::new(rx));
                finding.screen.browsing = true;
            }
            locate::Action::Load(path) => match rom::install_from(&path) {
                Ok(()) => {
                    remember(&path);
                    let mut front = begin(&output, &settings, &mut start, &mut pause_menu);
                    // Briefly ignore held buttons from the ROM screen without locking out drift
                    front.mute_frames = 15;
                    commands.insert_resource(RomLocatorActive(false));
                    commands.insert_resource(front);
                    commands.remove_resource::<Finding>();
                    return;
                }
                Err(e) => finding.screen.error = Some(e),
            },
            locate::Action::Quit => {
                exit.write(AppExit::Success);
            }
        }
    }
    if let Some(mut image) = images.get_mut(&output.screen) {
        let mut picture = vec![0; render::WIDTH * render::HEIGHT * 4];
        finding.screen.draw(&mut picture, finding.ticks);
        if env.video_menu.open {
            env.video_menu.draw(&mut picture, &env.video_cfg, &env.monitors);
        }
        image.data = Some(picture);
    }
}

#[allow(clippy::too_many_arguments)]
fn step(
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: Res<LinuxJoydev>,
    input_cfg: Res<InputConfig>,
    mut active_pads: ResMut<ActiveGamepads>,
    video_menu: Res<VideoMenu>,
    pause_menu: Res<PauseMenu>,
    mut front: ResMut<Front>,
    mut windows: Query<&mut Window>,
) {
    if video_menu.open || pause_menu.open {
        return;
    }
    let front = &mut *front;
    front.ticks += 1;
    let mut pads = read_pads(&keys, &gamepads, &joydev, &input_cfg, &mut active_pads);
    if front.mute_frames > 0 {
        if pads == [0, 0] {
            front.mute_frames = 0;
        } else {
            front.mute_frames -= 1;
            pads = [0, 0];
        }
    }
    if let Some(net) = front.net.as_mut() {
        net.session.receive();
        match net.session.state().clone() {
            State::Playing => {
                if front.menu_open {
                    // (just connected: the keys that got us here don't count in the lobby)
                    front.menu_open = false;
                    front.mute_frames = 15;
                    pads = [0, 0];
                }
                play_online(net, pads[0]);
                if let Some(play) = net.play.as_mut() {
                    front.audio.cues(&play.take_cues());
                }
                net.session.send();
                set_title(front, &mut windows);
                return;
            }
            State::Closed(why) => {
                front.net = None;
                front.menu_open = true;
                front.mute_frames = 15;
                front.menu.show(Screen::Notice(why));
            }
            State::Waiting | State::Connecting => net.session.send(),
        }
    }
    // This machine's game: played as usual, or running on its own under the menus.
    let local = if front.menu_open { [0, 0] } else { pads };
    let rebooted = play_frame(&mut front.game, &mut front.linger, BOOT_SEED, local);
    if rebooted {
        front.recorder.reset(BOOT_SEED, front.game.engine.console);
    } else {
        front.recorder.record(local);
    }
    front.audio.frame(front.game.sounds());
    front.game.engine.network_line = true;
    if front.game.engine.network_chosen {
        front.game.engine.network_chosen = false;
        front.menu.show(Screen::Choose);
        front.menu_open = true;
        front.menu_fresh = true;
    }
    set_title(front, &mut windows);
}

/// The next frame over the network: the lobby until both are ready, then the match.
/// Once connected, the match's start (1P vs 2P from the host's seed) is made first.
fn play_online(net: &mut Online, mine: u8) {
    if net.play.is_none() {
        match Game::versus(net.session.seed()) {
            Ok(g) => net.play = Some(Rollback::new(rollback::Online::new(g))),
            Err(e) => return net.session.leave(&e),
        }
    }
    if let Some(play) = net.play.as_mut() {
        play.tick(&mut net.session, mine);
    }
}

/// Where the game's sounds go: the ported sound driver and chips
/// ([`bean_machine::audio`]), a frame of samples each step, into the buffer the audio
/// output plays from. With `MBM_SOUND_LOG` set the requests are printed too;
/// `MBM_MUTE` keeps it quiet.
struct Audio {
    log: bool,
    /// Frames played offline (to number their cues).
    frame: u32,
    chips: bean_machine::audio::Audio,
    out: Arc<Mutex<VecDeque<f32>>>,
}

/// The output's rate, and the rate the chips are rendered at: a frame of the console's
/// (59.92 Hz) in exactly a step's samples (60 Hz), the 0.13% the game runs fast.
const OUTPUT_HZ: u32 = 48_000;
const RENDER_HZ: u32 = (OUTPUT_HZ as f64 / 60.0 * (bean_machine::audio::MASTER_HZ / bean_machine::audio::FRAME_CLOCKS as f64)) as u32;
/// At most this many frames of samples wait to be played (more and the oldest go).
const BUFFERED_FRAMES: usize = 6;

impl Audio {
    fn new(out: Arc<Mutex<VecDeque<f32>>>) -> Audio {
        Audio { log: std::env::var_os("MBM_SOUND_LOG").is_some(), frame: 0, chips: bean_machine::audio::Audio::new(RENDER_HZ), out }
    }

    /// An offline frame's requests: all of them, once.
    fn frame(&mut self, sounds: &[bean_machine::sound::Sound]) {
        let frame = self.frame;
        let cues: Vec<Cue> = sounds.iter().map(|&sound| Cue { frame, sound, cancel: false }).collect();
        self.cues(&cues);
    }

    /// A frame's worth of what to start or cancel (over the network, after rollback has
    /// sorted out replays: a sound already started can't be taken back, so cancels only
    /// show in the log).
    fn cues(&mut self, cues: &[Cue]) {
        self.frame += 1;
        if self.log {
            for c in cues {
                eprintln!("sound: frame {} {}{:?}", c.frame, if c.cancel { "cancel " } else { "" }, c.sound);
            }
        }
        let sounds: Vec<bean_machine::sound::Sound> = cues.iter().filter(|c| !c.cancel).map(|c| c.sound).collect();
        let samples = self.chips.frame(&sounds);
        let mut out = self.out.lock().unwrap();
        out.extend(samples.iter().copied());
        let most = BUFFERED_FRAMES * (OUTPUT_HZ as usize / 60) * 2;
        while out.len() > most {
            out.pop_front();
        }
    }
}

/// The audio output's source: whatever the game has rendered (silence when it's behind).
#[derive(Asset, TypePath, Clone)]
struct Speaker {
    buffer: Arc<Mutex<VecDeque<f32>>>,
    mute: bool,
}

struct SpeakerStream(Speaker);

impl Iterator for SpeakerStream {
    type Item = bevy::audio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let s = self.0.buffer.lock().unwrap().pop_front().unwrap_or(0.0);
        Some(if self.0.mute { 0.0 } else { s })
    }
}

impl bevy::audio::Source for SpeakerStream {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> bevy::audio::ChannelCount {
        bevy::audio::ChannelCount::new(2).unwrap()
    }

    fn sample_rate(&self) -> bevy::audio::SampleRate {
        bevy::audio::SampleRate::new(OUTPUT_HZ).unwrap()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

impl bevy::audio::Decodable for Speaker {
    type Decoder = SpeakerStream;

    fn decoder(&self) -> Self::Decoder {
        SpeakerStream(self.clone())
    }
}

/// Power-on, on the console `MBM_CONSOLE` names: `us` (the default), `jp` (the region
/// lockout, which a code on pad 2 gets past; then the sound test is in the options) or
/// `eu` (the lockout for good).
fn boot(seed: u32) -> Result<Game, String> {
    let mut g = Game::boot(seed)?;
    g.engine.console = match std::env::var("MBM_CONSOLE").unwrap_or_default().to_lowercase().as_str() {
        "jp" => 0x00,
        "eu" => 0xC0,
        _ => 0x80,
    };
    Ok(g)
}

/// One frame of the game. When the flow reaches something not ported yet, it says so
/// (in the title) for a second, then powers on again (returning `true`).
fn play_frame(game: &mut Game, linger: &mut u32, seed: u32, pads: [u8; 2]) -> bool {
    game.frame(pads);
    if let Status::Stopped(_) = game.status {
        *linger += 1;
        if *linger > 60 {
            if let Ok(g) = boot(seed) {
                *game = g;
            }
            *linger = 0;
            return true;
        }
    }
    false
}

/// Does what the network menus ask.
fn act(front: &mut Front, action: Action) {
    match action {
        Action::Host => match Session::host(front.port, front.rom_hash, random_seed(), front.delay) {
            Ok(s) => {
                let port = s.port().unwrap_or(front.port);
                let addresses = netplay::local_address().map(|a| a.to_string()).into_iter().collect();
                front.menu.show(Screen::Host { port, addresses });
                front.net = Some(Online::new(s));
            }
            Err(e) => front.menu.show(Screen::Notice(format!("can't host on port {}: {e}", front.port))),
        },
        Action::Join(addr) => match Session::join(&addr, front.rom_hash) {
            Ok(s) => {
                front.menu.show(Screen::Connecting);
                front.net = Some(Online::new(s));
            }
            Err(e) => front.menu.show(Screen::Notice(format!("can't join {addr}: {e}"))),
        },
        Action::Cancel => {
            if let Some(mut net) = front.net.take() {
                net.session.leave("cancelled");
            }
        }
        Action::Close => {
            front.menu_open = false;
            front.mute_frames = 15;
        }
    }
}

/// A seed for a network game (the host's choice; the joiner gets it when connecting).
fn random_seed() -> u32 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (t.as_nanos() as u32) ^ std::process::id().rotate_left(16) | 1
}

/// Keys and clicks for the network menus (and Esc to leave an active network match).
#[allow(clippy::too_many_arguments)]
fn ui(
    typed: MessageReader<KeyboardInput>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    gamepads: Query<(Entity, &Gamepad, Option<&Name>)>,
    joydev: Res<LinuxJoydev>,
    viewport: Res<ViewportRect>,
    input_cfg: Res<InputConfig>,
    mut stick_state: ResMut<MenuStickState>,
    video_menu: Res<VideoMenu>,
    pause_menu: Res<PauseMenu>,
    mut front: ResMut<Front>,
) {
    let mut evs = inputs(typed, &mouse, &windows, &viewport);
    if video_menu.open || video_menu.just_closed || pause_menu.open || pause_menu.just_closed {
        return;
    }
    let front = &mut *front;
    if std::mem::take(&mut front.menu_fresh) {
        return;
    }
    if front.menu_open {
        evs.extend(gamepad_menu_inputs(&gamepads, &joydev, &input_cfg, &mut stick_state));
    }
    for input in evs {
        let playing = front.net.as_ref().is_some_and(|n| *n.session.state() == State::Playing);
        if playing {
            if input == Input::Back
                && let Some(net) = front.net.as_mut()
            {
                net.session.leave("you left the game");
            }
        } else if front.menu_open
            && let Some(action) = front.menu.input(input)
        {
            act(front, action);
        }
    }
}

/// This frame's keys and clicks, as the menus take them.
fn inputs(
    mut typed: MessageReader<KeyboardInput>,
    mouse: &ButtonInput<MouseButton>,
    windows: &Query<&Window>,
    viewport: &ViewportRect,
) -> Vec<Input> {
    let mut inputs = vec![];
    for ev in typed.read().filter(|ev| ev.state == ButtonState::Pressed) {
        let input = match ev.key_code {
            KeyCode::ArrowUp => Input::Up,
            KeyCode::ArrowDown | KeyCode::Tab => Input::Down,
            KeyCode::Enter | KeyCode::NumpadEnter => Input::Confirm,
            KeyCode::Escape => Input::Back,
            KeyCode::Backspace => Input::Erase,
            _ => {
                inputs.extend(ev.text.iter().flat_map(|t| t.chars()).filter(|c| !c.is_control()).map(Input::Char));
                continue;
            }
        };
        inputs.push(input);
    }
    if mouse.just_pressed(MouseButton::Left)
        && let Ok(w) = windows.single()
        && let Some(at) = w.cursor_position()
        && let Some((x, y)) = window_to_vdp(at, viewport)
    {
        inputs.push(Input::Click(x, y));
    }
    inputs
}

/// Debugging: with `MBM_GLITCH_LOG` set, says what draws the score's font inside a
/// playfield (and saves the picture) whenever that starts or changes; F9 saves the
/// picture any time. Pictures go to `capture-N.ppm` in the current directory.
#[derive(Resource)]
struct Glitch {
    log: bool,
    last: Vec<String>,
    shots: u32,
}

impl Glitch {
    fn save(&mut self, picture: &[u8]) -> String {
        self.shots += 1;
        let name = format!("capture-{}.ppm", self.shots);
        let mut ppm = format!("P6 {} {} 255\n", render::WIDTH, render::HEIGHT).into_bytes();
        for px in picture.chunks(4) {
            ppm.extend_from_slice(&px[..3]);
        }
        match std::fs::write(&name, ppm) {
            Ok(()) => name,
            Err(e) => format!("(couldn't save {name}: {e})"),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show(
    front: Res<Front>,
    video_cfg: Res<VideoConfig>,
    monitors: Res<AvailableMonitors>,
    active_pads: Res<ActiveGamepads>,
    video_menu: Res<VideoMenu>,
    pause_menu: Res<PauseMenu>,
    mut images: ResMut<Assets<Image>>,
    mut glitch: ResMut<Glitch>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    let online = front.net.as_ref().and_then(|n| Some((n, n.shown()?)));
    let game = online.and_then(|(_, o)| o.game.as_ref()).unwrap_or(&front.game);
    let mut picture = game.picture();
    if glitch.log {
        let report = game.font_in_fields();
        if !report.is_empty() && report != glitch.last {
            let shot = glitch.save(&picture);
            eprintln!("font in a playfield ({shot}):");
            for line in &report {
                eprintln!("  {line}");
            }
        }
        glitch.last = report;
    }
    if keys.just_pressed(KeyCode::F9) {
        let shot = glitch.save(&picture);
        eprintln!("saved {shot}");
    }
    if let Some((net, o)) = online {
        match &o.game {
            None => {
                let peer = net.session.peer().map(|p| p.ip().to_string()).unwrap_or_default();
                o.lobby.draw(&mut picture, net.session.side(), &peer);
            }
            Some(g) => {
                if let Some(ready) = g.engine.continue_ready {
                    bean_machine::netmenu::draw_ready(&mut picture, ready, net.session.side());
                }
            }
        }
    } else if front.menu_open {
        front.menu.draw(&mut picture, front.ticks);
    }
    if pause_menu.open {
        pause_menu.draw(&mut picture, active_pads.detected_count);
    }
    if video_menu.open {
        video_menu.draw(&mut picture, &video_cfg, &monitors);
    }
    if let Some(mut image) = images.get_mut(&front.screen) {
        image.data = Some(picture);
    }
}

/// The window title: the game's, who we're playing, and anything not ported yet.
fn set_title(front: &mut Front, windows: &mut Query<&mut Window>) {
    let online = front.net.as_ref().and_then(|n| Some((n, n.shown()?)));
    let mut title = TITLE.to_string();
    let mut game = &front.game;
    if let Some((net, o)) = online {
        let peer = net.session.peer().map(|p| p.to_string()).unwrap_or_default();
        title = format!("{title} (network: player {} with {peer})", net.session.side() + 1);
        match &o.game {
            Some(g) => game = g,
            None => return set(front, windows, title),
        }
    }
    if let Status::Stopped(why) = &game.status {
        title = format!("{title} ({why}: not ported yet)");
    }
    set(front, windows, title);

    fn set(front: &mut Front, windows: &mut Query<&mut Window>, title: String) {
        if title != front.title {
            if let Ok(mut w) = windows.single_mut() {
                w.title = title.clone();
            }
            front.title = title;
        }
    }
}
