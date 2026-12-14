//! Zero-dependency user settings file (`settings.cfg`) saved in the same
//! config directory as `locate.rs`.

use std::path::PathBuf;

use crate::input::{GamepadLayout, InputConfig};
use crate::video::{
    AspectMode, DisplayMode, FilterMode, MonitorChoice, ScaleMode, ScanlineMode, VideoConfig,
};

fn settings_file() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));

    base.map(|dir| dir.join("bean-machine").join("settings.cfg"))
}

pub fn load() -> (VideoConfig, InputConfig) {
    let mut video = VideoConfig::default();
    let mut input = InputConfig::default();

    let Some(path) = settings_file() else { return (video, input) };
    let Ok(text) = std::fs::read_to_string(path) else { return (video, input) };

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "display_mode" => match v {
                "windowed" => video.display_mode = DisplayMode::Windowed,
                "borderless" => video.display_mode = DisplayMode::Borderless,
                "exclusive" => video.display_mode = DisplayMode::Exclusive,
                _ => {}
            },
            "monitor" => match v {
                "primary" => video.monitor = MonitorChoice::Primary,
                "current" => video.monitor = MonitorChoice::Current,
                idx => {
                    if let Ok(n) = idx.parse::<usize>() {
                        video.monitor = MonitorChoice::Index(n);
                    }
                }
            },
            "scale_multiplier" => {
                if let Ok(n) = v.parse::<u32>() {
                    video.scale_multiplier = n.clamp(1, 6);
                }
            }
            "scale_mode" => match v {
                "auto" => video.scale_mode = ScaleMode::AutoFit,
                "integer" => video.scale_mode = ScaleMode::Integer,
                _ if v.starts_with("fixed:") => {
                    if let Ok(n) = v[6..].parse::<u32>() {
                        let clamped = n.clamp(1, 6);
                        video.scale_multiplier = clamped;
                        video.scale_mode = ScaleMode::Fixed(clamped);
                    }
                }
                _ => {}
            },
            "aspect" => match v {
                "square" => video.aspect_mode = AspectMode::Square,
                "4:3" | "crt" => video.aspect_mode = AspectMode::Crt4x3,
                "stretch" => video.aspect_mode = AspectMode::Stretch,
                _ => {}
            },
            "filter" => match v {
                "nearest" => video.filter_mode = FilterMode::Nearest,
                "linear" => video.filter_mode = FilterMode::Linear,
                _ => {}
            },
            "scanlines" => match v {
                "off" => video.scanlines = ScanlineMode::Off,
                "subtle" | "low" => video.scanlines = ScanlineMode::Subtle,
                "medium" | "med" => video.scanlines = ScanlineMode::Medium,
                _ => {}
            },
            "deadzone" => {
                if let Ok(dz) = v.parse::<f32>() {
                    input.deadzone = dz.clamp(0.10, 0.85);
                }
            }
            "use_left_stick" => input.use_left_stick = v == "true" || v == "1",
            "pad_layout" => {
                let layout = match v {
                    "genesis" => GamepadLayout::Genesis,
                    "shoulders" => GamepadLayout::Shoulders,
                    _ => GamepadLayout::Modern,
                };
                input.layout = layout;
                input.custom_map = layout.map();
            }
            _ => {}
        }
    }
    (video, input)
}

pub fn save(video: &VideoConfig, input: &InputConfig) -> Result<(), String> {
    let file = settings_file().ok_or("no settings folder available")?;
    let display = match video.display_mode {
        DisplayMode::Windowed => "windowed",
        DisplayMode::Borderless => "borderless",
        DisplayMode::Exclusive => "exclusive",
    };
    let monitor = match video.monitor {
        MonitorChoice::Primary => "primary".to_string(),
        MonitorChoice::Current => "current".to_string(),
        MonitorChoice::Index(n) => n.to_string(),
    };
    let scale = match video.scale_mode {
        ScaleMode::AutoFit => "auto".to_string(),
        ScaleMode::Integer => "integer".to_string(),
        ScaleMode::Fixed(n) => format!("fixed:{n}"),
    };
    let aspect = match video.aspect_mode {
        AspectMode::Square => "square",
        AspectMode::Crt4x3 => "4:3",
        AspectMode::Stretch => "stretch",
    };
    let filter = match video.filter_mode {
        FilterMode::Nearest => "nearest",
        FilterMode::Linear => "linear",
    };
    let scanlines = match video.scanlines {
        ScanlineMode::Off => "off",
        ScanlineMode::Subtle => "subtle",
        ScanlineMode::Medium => "medium",
    };
    let layout = match input.layout {
        GamepadLayout::Modern => "modern",
        GamepadLayout::Genesis => "genesis",
        GamepadLayout::Shoulders => "shoulders",
    };

    let body = format!(
        "# Mean Bean Recomp fork settings\n\
         display_mode={display}\n\
         monitor={monitor}\n\
         scale_multiplier={}\n\
         scale_mode={scale}\n\
         aspect={aspect}\n\
         filter={filter}\n\
         scanlines={scanlines}\n\
         deadzone={:.2}\n\
         use_left_stick={}\n\
         pad_layout={layout}\n",
        video.scale_multiplier, input.deadzone, input.use_left_stick
    );

    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&file, body).map_err(|e| format!("{}: {e}", file.display()))
}

// Workbench defaults baked into VideoConfig::default() / InputConfig::default():
//   display_mode     = windowed
//   monitor          = primary
//   scale_multiplier = 3
//   scale_mode       = fixed
//   aspect           = crt4x3
//   filter           = nearest
//   scanlines        = subtle
//   deadzone         = 0.35
//   pad_layout       = modern
