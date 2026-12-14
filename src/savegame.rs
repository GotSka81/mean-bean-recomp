//! Persistent save-and-resume support (`savegame.dat`) with zero extra dependencies.
//!
//! Records an RLE-compressed stream of deterministic 60Hz pad frames (`InputRecorder`) plus
//! the current Scenario stage, difficulty, and score snapshot. When the player chooses
//! **SAVE AND QUIT** from the ESC Pause Menu, progress is saved to disk so the next launch
//! can resume right where they left off.

use std::path::PathBuf;

use crate::game::{Game, Status};

const MAGIC: &str = "MBMSAVE1";
/// Up to 10 minutes of exact frame-for-frame mid-match replay; longer Scenario runs still
/// restore instantly to the exact stage, difficulty, and score via `Game::new`.
const MAX_EXACT_REPLAY_FRAMES: u32 = 36_000;

/// Run-length encoded input history kept lightweight in memory during play.
#[derive(Clone, Debug)]
pub struct InputRecorder {
    pub seed: u32,
    pub console: u8,
    pub total_frames: u32,
    pub runs: Vec<(u32, [u8; 2])>,
}

impl InputRecorder {
    pub fn new(seed: u32, console: u8) -> Self {
        Self {
            seed,
            console,
            total_frames: 0,
            runs: Vec::new(),
        }
    }

    pub fn reset(&mut self, seed: u32, console: u8) {
        self.seed = seed;
        self.console = console;
        self.total_frames = 0;
        self.runs.clear();
    }

    pub fn record(&mut self, pads: [u8; 2]) {
        self.total_frames = self.total_frames.saturating_add(1);
        if self.total_frames > MAX_EXACT_REPLAY_FRAMES {
            return;
        }
        if let Some(last) = self.runs.last_mut()
            && last.1 == pads
            && last.0 < u32::MAX
        {
            last.0 += 1;
        } else {
            self.runs.push((1, pads));
        }
    }

    pub fn snapshot(&self, rom_hash: u64, game: &Game) -> SaveGame {
        let rle_inputs = if self.total_frames <= MAX_EXACT_REPLAY_FRAMES {
            self.runs.clone()
        } else {
            Vec::new()
        };
        SaveGame {
            rom_hash,
            seed: self.seed,
            console: self.console,
            level_mode: game.engine.level_mode,
            level: game.engine.level,
            difficulty: game.engine.difficulty_option,
            score: game.engine.result_score,
            total_frames: self.total_frames,
            rle_inputs,
        }
    }
}

/// On-disk representation of saved game progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveGame {
    pub rom_hash: u64,
    pub seed: u32,
    pub console: u8,
    pub level_mode: u8,
    pub level: u8,
    pub difficulty: u8,
    pub score: u32,
    pub total_frames: u32,
    pub rle_inputs: Vec<(u32, [u8; 2])>,
}

fn save_file() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));

    base.map(|dir| dir.join("bean-machine").join("savegame.dat"))
}

pub fn encode(save: &SaveGame) -> String {
    let mut out = format!(
        "{MAGIC}\n\
         rom_hash={:016x}\n\
         seed={}\n\
         console={}\n\
         level_mode={}\n\
         level={}\n\
         difficulty={}\n\
         score={}\n\
         total_frames={}\n\
         runs={}\n",
        save.rom_hash,
        save.seed,
        save.console,
        save.level_mode,
        save.level,
        save.difficulty,
        save.score,
        save.total_frames,
        save.rle_inputs.len()
    );
    for &(count, [p1, p2]) in &save.rle_inputs {
        out.push_str(&format!("{count}:{p1:02x}:{p2:02x}\n"));
    }
    out
}

pub fn decode(text: &str) -> Result<SaveGame, String> {
    let mut lines = text.lines();
    let header = lines.next().ok_or("empty save file")?.trim();
    if header != MAGIC {
        return Err(format!("unsupported save header: {header}"));
    }

    let mut rom_hash = 0u64;
    let mut seed = 0x7FE7_B46Au32;
    let mut console = 0x80u8;
    let mut level_mode = 0u8;
    let mut level = 3u8;
    let mut difficulty = 1u8;
    let mut score = 0u32;
    let mut total_frames = 0u32;
    let mut rle_inputs = Vec::new();

    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "rom_hash" => rom_hash = u64::from_str_radix(v.trim(), 16).unwrap_or(0),
                "seed" => seed = v.trim().parse().unwrap_or(seed),
                "console" => console = v.trim().parse().unwrap_or(console),
                "level_mode" => level_mode = v.trim().parse().unwrap_or(0),
                "level" => level = v.trim().parse().unwrap_or(3),
                "difficulty" => difficulty = v.trim().parse().unwrap_or(1),
                "score" => score = v.trim().parse().unwrap_or(0),
                "total_frames" => total_frames = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        } else {
            let mut parts = line.split(':');
            if let (Some(c), Some(a), Some(b)) = (parts.next(), parts.next(), parts.next())
                && let (Ok(count), Ok(p1), Ok(p2)) = (
                    c.parse::<u32>(),
                    u8::from_str_radix(a, 16),
                    u8::from_str_radix(b, 16),
                )
            {
                rle_inputs.push((count, [p1, p2]));
            }
        }
    }

    Ok(SaveGame {
        rom_hash,
        seed,
        console,
        level_mode,
        level,
        difficulty,
        score,
        total_frames,
        rle_inputs,
    })
}

pub fn save(data: &SaveGame) -> Result<(), String> {
    let file = save_file().ok_or("no save folder available")?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&file, encode(data)).map_err(|e| format!("{}: {e}", file.display()))
}

pub fn load() -> Option<SaveGame> {
    let file = save_file()?;
    let text = std::fs::read_to_string(file).ok()?;
    decode(&text).ok()
}

pub fn clear() {
    if let Some(file) = save_file() {
        let _ = std::fs::remove_file(file);
    }
}

pub fn summary(save: &SaveGame) -> String {
    let secs = save.total_frames / 60;
    let mins = secs / 60;
    let rem = secs % 60;
    if save.level_mode == 0 && save.level >= 3 {
        let stage = save.level.saturating_sub(2);
        format!("STAGE {stage}  SCORE {}  ({mins:02}:{rem:02})", save.score)
    } else {
        format!("SAVED PROGRESS ({mins:02}:{rem:02})")
    }
}

/// Restores a saved game either via exact deterministic frame replay (for exact mid-match
/// board state) or instantaneously via `Game::new` for long Scenario sessions.
pub fn restore(save: &SaveGame) -> Result<(Game, InputRecorder), String> {
    if !save.rle_inputs.is_empty() && save.total_frames <= MAX_EXACT_REPLAY_FRAMES {
        let mut game = Game::boot(save.seed)?;
        game.engine.console = save.console;
        game.engine.network_line = true;
        let mut recorder = InputRecorder::new(save.seed, save.console);
        let mut ok = true;
        'replay: for &(count, pads) in &save.rle_inputs {
            for _ in 0..count {
                game.frame(pads);
                game.engine.network_line = true;
                recorder.record(pads);
                if matches!(game.status, Status::Stopped(_)) {
                    ok = false;
                    break 'replay;
                }
            }
        }
        if ok {
            return Ok((game, recorder));
        }
    }

    if save.level_mode == 0 && save.level >= 3 {
        let mut game = Game::new(save.level, save.difficulty, save.score, save.seed)?;
        game.engine.console = save.console;
        game.engine.network_line = true;
        let recorder = InputRecorder::new(save.seed, save.console);
        return Ok((game, recorder));
    }

    let mut game = Game::boot(save.seed)?;
    game.engine.console = save.console;
    game.engine.network_line = true;
    Ok((game, InputRecorder::new(save.seed, save.console)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_encode_decode_roundtrip() {
        let mut rec = InputRecorder::new(0x7FE7_B46A, 0x80);
        for _ in 0..60 {
            rec.record([0, 0]);
        }
        rec.record([0x80, 0]);
        rec.record([0x80, 0]);
        rec.record([0x04, 0x10]);

        let sample = SaveGame {
            rom_hash: 0x1234_5678_9ABC_DEF0,
            seed: rec.seed,
            console: rec.console,
            level_mode: 0,
            level: 6,
            difficulty: 2,
            score: 14_250,
            total_frames: rec.total_frames,
            rle_inputs: rec.runs.clone(),
        };

        let encoded = encode(&sample);
        let decoded = decode(&encoded).expect("decode save");
        assert_eq!(decoded, sample);
        assert_eq!(summary(&decoded), "STAGE 4  SCORE 14250  (00:01)");
    }
}
