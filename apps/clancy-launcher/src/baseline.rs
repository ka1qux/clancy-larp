//! User-facing launcher settings metadata and last-applied preset baseline (`preset_baseline.ini`)
//! so the launcher can show only settings modified from factory defaults or from the last preset.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::paths::Root;
use crate::settings::{DEFAULTS, Settings};

/// How a launcher setting's value should be formatted for display in the modified-settings viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Picker,
    Toggle,
    FrameRate,
    Exposure,
    Text,
}

/// Metadata for a user-facing setting in `Settings`.
#[derive(Clone, Copy, Debug)]
pub struct SettingMeta {
    pub key: &'static str,
    pub page: &'static str,
    pub title_key: &'static str,
    pub kind: SettingKind,
}

/// Every user-facing launcher setting in page order (excludes internal paths, migration versions, and flags).
pub const USER_SETTINGS: &[SettingMeta] = &[
    // Home / Game
    SettingMeta { key: "console", page: "home", title_key: "console", kind: SettingKind::Picker },
    SettingMeta { key: "language", page: "home", title_key: "game_language", kind: SettingKind::Picker },
    SettingMeta { key: "prompts", page: "home", title_key: "prompts", kind: SettingKind::Picker },
    SettingMeta { key: "skip_intro", page: "home", title_key: "skip_intro", kind: SettingKind::Toggle },
    // Graphics
    SettingMeta { key: "window_mode", page: "graphics", title_key: "window", kind: SettingKind::Picker },
    SettingMeta { key: "monitor", page: "graphics", title_key: "monitor", kind: SettingKind::Picker },
    SettingMeta { key: "resolution", page: "graphics", title_key: "resolution", kind: SettingKind::Picker },
    SettingMeta { key: "screen_size", page: "graphics", title_key: "screen", kind: SettingKind::Toggle },
    SettingMeta { key: "frame_rate", page: "graphics", title_key: "rate", kind: SettingKind::FrameRate },
    SettingMeta { key: "vsync", page: "graphics", title_key: "vsync", kind: SettingKind::Toggle },
    SettingMeta { key: "even_pacing", page: "graphics", title_key: "pacing", kind: SettingKind::Toggle },
    SettingMeta { key: "hdr", page: "graphics", title_key: "hdr", kind: SettingKind::Toggle },
    SettingMeta { key: "exposure", page: "graphics", title_key: "exposure", kind: SettingKind::Exposure },
    SettingMeta { key: "upscaler", page: "graphics", title_key: "upscaler", kind: SettingKind::Picker },
    SettingMeta { key: "fsr_version", page: "graphics", title_key: "fsr_version", kind: SettingKind::Picker },
    SettingMeta { key: "dlss_version", page: "graphics", title_key: "dlss_version", kind: SettingKind::Picker },
    SettingMeta { key: "sharpening", page: "graphics", title_key: "sharpening", kind: SettingKind::Picker },
    SettingMeta { key: "frame_generation", page: "graphics", title_key: "framegen", kind: SettingKind::Picker },
    SettingMeta { key: "fg_backend", page: "graphics", title_key: "fg_backend", kind: SettingKind::Picker },
    SettingMeta { key: "anisotropy", page: "graphics", title_key: "aniso", kind: SettingKind::Toggle },
    SettingMeta { key: "amd_texture_distance", page: "graphics", title_key: "tex_distance", kind: SettingKind::Toggle },
    SettingMeta { key: "texture_detail", page: "graphics", title_key: "texture", kind: SettingKind::Picker },
    SettingMeta { key: "stream_budget", page: "graphics", title_key: "budget", kind: SettingKind::Picker },
    SettingMeta { key: "texture_upgrades", page: "graphics", title_key: "upgrades", kind: SettingKind::Picker },
    SettingMeta { key: "quality_ultra", page: "graphics", title_key: "ultra", kind: SettingKind::Toggle },
    // Controls
    SettingMeta { key: "input", page: "controls", title_key: "input", kind: SettingKind::Picker },
    SettingMeta { key: "first_person", page: "controls", title_key: "first_person", kind: SettingKind::Toggle },
    SettingMeta { key: "mouse_sens", page: "controls", title_key: "sens", kind: SettingKind::Picker },
    SettingMeta { key: "invert_y", page: "controls", title_key: "invert", kind: SettingKind::Toggle },
    SettingMeta { key: "ds_triggers", page: "controls", title_key: "triggers", kind: SettingKind::Toggle },
    SettingMeta { key: "sdl_pads", page: "controls", title_key: "sdl", kind: SettingKind::Toggle },
    // Mods
    SettingMeta { key: "mods", page: "game_mods", title_key: "mods_load", kind: SettingKind::Toggle },
    SettingMeta { key: "native_keys", page: "game_mods", title_key: "native_keys", kind: SettingKind::Toggle },
    // Support / Advanced
    SettingMeta { key: "perf_panel", page: "support", title_key: "perf", kind: SettingKind::Toggle },
    SettingMeta { key: "metrics", page: "support", title_key: "metrics", kind: SettingKind::Toggle },
    SettingMeta { key: "audio_lock", page: "support", title_key: "audio_lock", kind: SettingKind::Picker },
    SettingMeta { key: "weather_fix", page: "support", title_key: "weather", kind: SettingKind::Toggle },
    SettingMeta { key: "rt_omm", page: "support", title_key: "rt_omm", kind: SettingKind::Toggle },
    SettingMeta { key: "pipelines_all", page: "support", title_key: "all_pipes", kind: SettingKind::Toggle },
    SettingMeta { key: "pipeline_wait", page: "support", title_key: "wait", kind: SettingKind::Picker },
    SettingMeta { key: "priority", page: "support", title_key: "prio", kind: SettingKind::Toggle },
    SettingMeta { key: "mmcss", page: "support", title_key: "mmcss", kind: SettingKind::Toggle },
    SettingMeta { key: "store_ultimate", page: "support", title_key: "store_ultimate", kind: SettingKind::Toggle },
    SettingMeta { key: "store_vice_city", page: "support", title_key: "store_vice_city", kind: SettingKind::Toggle },
    SettingMeta { key: "store_owned", page: "support", title_key: "store_owned_title", kind: SettingKind::Text },
    SettingMeta { key: "extra", page: "support", title_key: "extra_title", kind: SettingKind::Text },
    SettingMeta { key: "save_backup", page: "support", title_key: "save_backup", kind: SettingKind::Toggle },
    SettingMeta { key: "memory_check", page: "support", title_key: "mem_check", kind: SettingKind::Toggle },
    SettingMeta { key: "close_on_play", page: "support", title_key: "close_on_play", kind: SettingKind::Toggle },
];

/// Snapshot of launcher and game settings right after applying a profile, recommendation, or AA preset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetBaseline {
    pub name_key: String,
    pub launcher: BTreeMap<String, String>,
    pub game: BTreeMap<String, String>,
}

pub fn path(root: &Root) -> PathBuf {
    root.dir.join("preset_baseline.ini")
}

pub fn launcher_default(key: &str) -> &'static str {
    DEFAULTS.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| *v)
}

impl PresetBaseline {
    pub fn capture(name_key: &str, s: &Settings, game: BTreeMap<String, String>) -> Self {
        let mut launcher = BTreeMap::new();
        for m in USER_SETTINGS {
            launcher.insert(m.key.to_owned(), s.get(m.key).to_owned());
        }
        Self { name_key: name_key.to_owned(), launcher, game }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut name_key = String::new();
        let mut launcher = BTreeMap::new();
        let mut game = BTreeMap::new();
        let mut section = "";
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = match s.trim() {
                    "meta" => "meta",
                    "launcher" => "launcher",
                    "game" => "game",
                    _ => "",
                };
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match section {
                "meta" if k == "name_key" => name_key = v.to_owned(),
                "launcher" if !k.is_empty() => {
                    launcher.insert(k.to_owned(), v.to_owned());
                }
                "game" if !k.is_empty() => {
                    game.insert(k.to_owned(), v.to_owned());
                }
                _ => {}
            }
        }
        (!name_key.is_empty()).then_some(Self { name_key, launcher, game })
    }

    pub fn format(&self) -> String {
        let mut out = String::from("; Clancy launcher preset baseline\r\n[meta]\r\nname_key = ");
        out.push_str(&self.name_key);
        out.push_str("\r\n\r\n[launcher]\r\n");
        for (k, v) in &self.launcher {
            out.push_str(k);
            out.push_str(" = ");
            out.push_str(v);
            out.push_str("\r\n");
        }
        out.push_str("\r\n[game]\r\n");
        for (k, v) in &self.game {
            out.push_str(k);
            out.push_str(" = ");
            out.push_str(v);
            out.push_str("\r\n");
        }
        out
    }

    pub fn load(path: &Path) -> Option<Self> {
        std::fs::read_to_string(path).ok().and_then(|t| Self::parse(&t))
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.format())
    }

    pub fn remove(path: &Path) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn user_settings_exist_in_defaults_and_have_no_duplicates() {
        let mut seen = HashSet::new();
        for m in USER_SETTINGS {
            assert!(seen.insert(m.key), "duplicate USER_SETTINGS key: {}", m.key);
            assert!(DEFAULTS.iter().any(|(k, _)| *k == m.key), "missing in DEFAULTS: {}", m.key);
        }
    }

    #[test]
    fn preset_baseline_round_trips_launcher_and_game_values() {
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        s.set("frame_rate", "40");
        let mut game = BTreeMap::new();
        game.insert("crowd_density".to_owned(), "75%".to_owned());
        let base = PresetBaseline::capture("prof_balanced", &s, game);
        let parsed = PresetBaseline::parse(&base.format()).expect("parse baseline");
        assert_eq!(parsed, base);
        assert_eq!(parsed.launcher.get("upscaler").map(String::as_str), Some("dlss quality"));
        assert_eq!(parsed.game.get("crowd_density").map(String::as_str), Some("75%"));
    }
}
