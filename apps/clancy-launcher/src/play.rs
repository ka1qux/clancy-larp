//! PLAY: the choices as the game's own files take them (`settings.ini`, `menu_style.ini` in the
//! title's data folder), the environment `clancy.exe` is started with, and the start.

use std::path::{Path, PathBuf};

use crate::paths::{GAME_EXE, Layer};
use crate::settings::Settings;
use crate::system::{self, RES_SIZES};

/// Known offline store durable IDs offered as direct toggles in the launcher.
pub const STORE_ID_ULTIMATE_EDITION: &str = "9PN4LLBR8RCH";
pub const STORE_ID_VICE_CITY_PACK: &str = "9PLVSSH8849X";

pub fn has_fsr(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("fsr").join("amd_fidelityfx_loader_dx12.dll").is_file())
}

/// The folder of the older DLSS `version` (`deps::DLSS_OLDER`), if its upscaler is there.
pub fn dlss_older_dir(layer: Option<&Layer>, version: &str) -> Option<PathBuf> {
    let dir = layer?.bin.join(format!("dlss-{version}"));
    dir.join("nvngx_dlss.dll").is_file().then_some(dir)
}

pub fn has_dlss(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("dlss").join("nvngx_dlss.dll").is_file())
}

/// Whether DLSS answers here: its file, and a card it runs on (`nvidia`) or OptiScaler, which
/// answers for it on others (its `dxgi.dll` beside `clancy.exe`). Without either the layer has no
/// upscaler at all where DLSS is asked for, and the game draws at its whole output size: an AMD
/// card of 8 GB, its settings from a folder with OptiScaler, ran out of memory so.
pub fn dlss_answers(layer: Option<&Layer>, nvidia: bool) -> bool {
    has_dlss(layer) && (nvidia || layer.is_some_and(|l| l.bin.join("dxgi.dll").is_file()))
}

/// Whether every DLSS file is here, Ray Reconstruction's too (fetched with the others since
/// 1.9): a folder from before shows DLSS as incomplete on the Game page, whose button fetches
/// what is not there. The upscaler itself needs only [`has_dlss`].
pub fn has_dlss_all(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| ["nvngx_dlss.dll", "nvngx_dlssd.dll"].iter().all(|n| l.bin.join("dlss").join(n).is_file()))
}

/// Whether the Streamline backend can be picked: its files here, and DLSS's frame generation
/// asked for (Streamline makes DLSS's frames, no one else's).
pub fn streamline_usable(s: &Settings, layer: Option<&Layer>) -> bool {
    has_streamline(layer) && s.get("frame_generation").starts_with("dlss ")
}

/// A native-size upscaler choice as Series S made quality only after the game stopped at boot
/// that way (`stopped`: the last crash was +0x2219650, the title finding no room for it). Since
/// 1.9 native runs as Series S otherwise: it ran at 1080p and 1440p, on 8 and 16 GB.
pub fn upscaler_for_console(upscaler: &str, series_s: bool, stopped: bool) -> String {
    match upscaler.strip_suffix(" native") {
        Some(by) if series_s && stopped => format!("{by} quality"),
        _ => upscaler.to_owned(),
    }
}

/// Whether the last crash was the title finding no room for native size as Series S.
pub fn native_stopped_as_series_s(layer: Option<&Layer>) -> bool {
    crate::services::last_crash(layer).is_some_and(|c| c.what.contains("+0x2219650"))
}

/// NVIDIA Streamline in `bin\streamline` ([`crate::deps::Set::Streamline`]).
pub fn has_streamline(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("streamline").join("sl.interposer.dll").is_file())
}

/// SDL3 for other pads, in `bin\sdl` ([`crate::deps::Set::Sdl`]).
pub fn has_sdl(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("sdl").join("SDL3.dll").is_file())
}

/// FSR Ray Regeneration's denoiser beside FSR's files (fetched for an RX 9000 card only).
pub fn has_fsr_denoiser(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("fsr").join(crate::deps::FSR_DENOISER).is_file())
}

pub fn has_xess(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("xess").join("libxess_fg.dll").is_file() && l.bin.join("xess").join("libxell.dll").is_file())
}

/// Intel's upscaler, `libxess.dll`, in `bin\xess` ([`crate::deps::Set::XessSr`], beside the
/// frame generation's files).
pub fn has_xess_sr(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("xess").join("libxess.dll").is_file())
}

/// Intel's frame generation's multiplier for a choice of the picker (`xess 2x` to `4x`).
fn xess_factor(choice: &str) -> Option<&'static str> {
    match choice {
        "xess 2x" => Some("2"),
        "xess 3x" => Some("3"),
        "xess 4x" => Some("4"),
        _ => None,
    }
}

pub fn has_agility(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("D3D12").join("D3D12Core.dll").is_file())
}

/// An ordered list of `key = value` choices.
pub type Values = Vec<(&'static str, String)>;

/// The output size a resolution choice stands for: `monitor` the screen's own (if the game
/// takes it), `default` none, else the size itself.
pub fn resolution_of(choice: &str, monitor: &str) -> Option<String> {
    match choice {
        "default" | "" => None,
        "monitor" => system::monitor_resolution(monitor),
        size => Some(size.to_owned()),
    }
}

/// `CLANCY_RESOLUTION` for a size the game's own list does not have (the monitor's own,
/// 2560x1600 or 5120x2160): the layer takes any even size in its bounds.
pub fn resolution_variable(choice: &str, monitor: &str) -> Option<String> {
    resolution_of(choice, monitor).filter(|r| !RES_SIZES.contains(&r.as_str()))
}

fn mode_of(upscaler: &str, prefix: &str) -> Option<&'static str> {
    let mode = upscaler.strip_prefix(prefix)?;
    // Every mode the picker offers: the two ultra ones (1.6.4) fell to "off", the upscaler
    // and with it the frame generation's inputs gone.
    ["native", "ultra quality", "quality", "balanced", "performance", "ultra performance"].into_iter().find(|m| *m == mode)
}

fn frame_generation(file: &mut Values, choice: &str) {
    let (generator, factor) = match choice {
        "dlss 2x" => ("dlss", "2x"),
        "dlss 3x" => ("dlss", "3x"),
        "dlss 4x" => ("dlss", "4x"),
        "fsr 2x" => ("fsr", "2x"),
        "mvfg 2x" => ("mvfg", "2x"),
        "mvfg 3x" => ("mvfg", "3x"),
        "mvfg 4x" => ("mvfg", "4x"),
        // Intel's (2.0: the file's generator, as F10 shows it; the multiplier 2x to 4x is the
        // file's 2x to 4x, the frames made between the title's one to three).
        "xess 2x" => ("xess", "2x"),
        "xess 3x" => ("xess", "3x"),
        "xess 4x" => ("xess", "4x"),
        _ => {
            file.push(("frame_generation", "off".into()));
            return;
        }
    };
    file.push(("frame_generator", generator.into()));
    file.push(("frame_generation", factor.into()));
}

/// The menu's exposure steps; the slider's value goes to the nearest (the first of two as near).
fn exposure(value: &str) -> String {
    const STEPS: [f64; 13] = [-2.0, -1.5, -1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
    let v: f64 = value.trim().parse().unwrap_or(0.0);
    let mut near = STEPS[0];
    for s in STEPS {
        if (s - v).abs() < (near - v).abs() {
            near = s;
        }
    }
    if near == 0.0 {
        return "default".into();
    }
    // `+0.0#;-0.0#`: one decimal at least, two at most, the sign always.
    let two = format!("{:.2}", near.abs());
    let shown = if two.ends_with('0') { format!("{:.1}", near.abs()) } else { two };
    format!("{}{shown}", if near < 0.0 { '-' } else { '+' })
}

/// What `settings.ini` (`file`) and `menu_style.ini` (`menu`) of the title's data take.
pub fn menu_choices(s: &Settings, layer: Option<&Layer>) -> (Values, Values) {
    menu_choices_on(s, layer, crate::system::has_nvidia())
}

/// The upscaler and the frame generation a game started from the choices `s` runs with, in the
/// words of the crash report ([`crate::services::Stack`]): what the layer is asked for after the
/// fallbacks (DLSS with no DLSS here is FSR; Intel's frame generation not got is off), with the
/// versions `log` (the last run's `play.log`) says, or the one the choice names.
pub fn stack_of(s: &Settings, layer: Option<&Layer>, nvidia: bool, log: &str) -> crate::services::Stack {
    let (file, _) = menu_choices_on(s, layer, nvidia);
    let get = |key: &str| file.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
    let seen = crate::services::log_versions(log);
    let with = |name: &str, version: Option<String>, rest: Option<&str>| {
        [Some(name.to_owned()), version, rest.map(str::to_owned)].into_iter().flatten().collect::<Vec<_>>().join(" ")
    };
    let upscaler = match get("upscaler") {
        Some("dlss") => {
            let older = s.get("dlss_version");
            let version = if older != "newest" && dlss_older_dir(layer, older).is_some() { older } else { crate::deps::DLSS_VERSION };
            with("DLSS", Some(version.to_owned()), get("upscaler_mode"))
        }
        Some("fsr") => {
            let named = (s.get("fsr_version") == "3.1").then(|| "3.1".to_owned());
            with("FSR", seen.fsr.clone().or(named), get("upscaler_mode"))
        }
        Some("xess") => {
            let version = match &seen.xess {
                Some(crate::services::XessSeen::Ran { version, .. }) => version.clone(),
                _ => None,
            };
            with("XeSS", version, get("upscaler_mode"))
        }
        _ => "off (the game's own)".to_owned(),
    };
    let frame_generation = if let Some(factor) = xess_factor(s.get("frame_generation"))
        && has_xess(layer)
    {
        // As it ran, where the log says: 2x at most on a card whose limit stayed.
        let name = format!("XeSS {}x", seen.xess_multiplier.as_deref().unwrap_or(factor));
        match seen.xess_frame_generation {
            Some(v) => format!("{name} ({v})"),
            None => name,
        }
    } else {
        match (get("frame_generator"), get("frame_generation")) {
            (Some(generator), Some(factor)) if factor != "off" => {
                let name = match generator {
                    "dlss" => "DLSS",
                    "fsr" => "FSR",
                    "mvfg" => "MVFG",
                    other => other,
                };
                match (generator, &seen.fsr_frame_generation) {
                    ("fsr", Some(v)) => format!("{name} {factor} ({v})"),
                    _ => format!("{name} {factor}"),
                }
            }
            _ => "off".to_owned(),
        }
    };
    crate::services::Stack { upscaler, frame_generation }
}

/// [`menu_choices`] on a PC with an NVIDIA card or without one.
fn menu_choices_on(s: &Settings, layer: Option<&Layer>, nvidia: bool) -> (Values, Values) {
    let mut file: Values = Vec::new();
    let mut menu: Values = Vec::new();
    file.push(("language", if s.get("language") == "auto" { "default".into() } else { s.get("language").into() }));
    // A size the game's list has goes to its file; another (the monitor's own) goes by variable
    // only ([`resolution_variable`]), the file left at the game's own.
    let res = resolution_of(s.get("resolution"), s.get("monitor")).filter(|r| RES_SIZES.contains(&r.as_str()));
    file.push(("resolution", res.unwrap_or_else(|| "default".into())));
    // The menu's own steps go to the file (F10 can change them); any other rate is a variable.
    let rate = frame_rate(s.get("frame_rate"));
    file.push(("frame_rate", if RATE_STEPS.contains(&rate) { rate.to_string() } else { "default".into() }));
    // A DLSS choice with no DLSS here (the DLL not fetched, or another card now): the same mode by FSR.
    let series_s = s.get("console") == "series-s";
    let mut up = upscaler_for_console(s.get("upscaler"), series_s, series_s && native_stopped_as_series_s(layer));
    // Intel's upscaler (experimental) with its library not here: the card's maker's own in the
    // same mode, never another maker's. On an NVIDIA card DLSS where it answers, else (a GTX, or
    // DLSS not fetched) the game's own; on any other card FSR.
    if let Some(mode) = mode_of(&up, "xess ")
        && !has_xess_sr(layer)
    {
        up = match (nvidia, dlss_answers(layer, nvidia)) {
            (true, true) => format!("dlss {mode}"),
            (true, false) => "game taa".to_owned(),
            (false, _) => format!("fsr {mode}"),
        };
    }
    // Never FSR on an NVIDIA card (only its RTX cards are supported): FSR chosen there (before 2.0,
    // or on another card) is the same mode by DLSS.
    if nvidia && let Some(mode) = mode_of(&up, "fsr ") {
        up = format!("dlss {mode}");
    }
    // DLSS chosen where it does not answer: the same mode by FSR on another maker's card (the card
    // changed); on an NVIDIA card the game's own (a GTX, or DLSS not fetched).
    if let Some(mode) = mode_of(&up, "dlss ")
        && !dlss_answers(layer, nvidia)
    {
        up = if nvidia { "game taa".to_owned() } else { format!("fsr {mode}") };
    }
    // FSR's frame generation is not offered on an NVIDIA card either: off there.
    // Intel's without its libraries in `bin\xess` is off too. DLSS's where it does not answer (an
    // older choice, the card changed): the card maker's own, FSR's on another maker's card (where
    // FSR is here), off on an NVIDIA card.
    let fg = match s.get("frame_generation") {
        "fsr 2x" if nvidia => "off",
        x if x.starts_with("dlss ") && !dlss_answers(layer, nvidia) => {
            if !nvidia && has_fsr(layer) { "fsr 2x" } else { "off" }
        }
        x if xess_factor(x).is_some() && !has_xess(layer) => "off",
        x => x,
    };
    if let Some(mode) = mode_of(&up, "xess ") {
        file.push(("upscaler", "xess".into()));
        file.push(("upscaler_mode", mode.into()));
        file.push(("upscaler_sharpening", s.get("sharpening").into()));
        frame_generation(&mut file, fg);
    } else if let Some(mode) = mode_of(&up, "dlss ") {
        file.push(("upscaler", "dlss".into()));
        file.push(("upscaler_mode", mode.into()));
        file.push(("upscaler_sharpening", s.get("sharpening").into()));
        frame_generation(&mut file, fg);
    } else if let Some(mode) = mode_of(&up, "fsr ")
        && has_fsr(layer)
    {
        file.push(("upscaler", "fsr".into()));
        file.push(("upscaler_mode", mode.into()));
        file.push(("upscaler_sharpening", s.get("sharpening").into()));
        frame_generation(&mut file, fg);
    } else {
        file.push(("upscaler", "off".into()));
        file.push(("frame_generation", "off".into()));
    }
    file.push(("exposure", exposure(s.get("exposure"))));
    file.push(("texture_detail", s.get("texture_detail").into()));
    file.push(("texture_upgrades_a_frame", s.get("texture_upgrades").into()));
    file.push(("first_person", s.get("first_person").into()));
    file.push((WEATHER, s.get(WEATHER).into()));
    // V-Sync: the F10 menu's own switch (each present waits for the screen's refresh).
    file.push(("vsync", s.get("vsync").into()));
    if s.get("window_mode") != "fullscreen" {
        menu.push(("display_mode", s.get("window_mode").into()));
    }
    menu.push(("output", if s.on("hdr") { "1" } else { "0" }.into()));
    menu.push(("prompts", s.get("prompts").into()));
    menu.push(("controls", s.get("input").into()));
    menu.push(("ds_triggers", if s.on("ds_triggers") { "1" } else { "0" }.into()));
    menu.push(("perf_overlay", if s.on("perf_panel") { "1" } else { "0" }.into()));
    // Streamline only where it can run: its files here and DLSS's frame generation asked for.
    menu.push(("fg_backend", if streamline_usable(s, layer) && s.get("fg_backend") == "streamline" { "streamline" } else { "ngx" }.into()));
    (file, menu)
}

/// Whether the window mode asked for is Fullscreen while the title's `settings.ini` (`ini`'s
/// text) has HDR on: the mix a `settings.ini` brought from an older folder can carry, and that
/// stopped the game at its start (#1014). Nothing else says it.
pub fn fullscreen_with_hdr(s: &Settings, ini: &str) -> bool {
    s.get("window_mode") == "fullscreen" && crate::options::value_in(ini, "hdr").is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "true"))
}

/// [`fullscreen_with_hdr`] for the `settings.ini` of `game_dir`'s title in `layer`'s data folder
/// (false where the title's id is not known or the file is not there).
pub fn fullscreen_with_hdr_in(s: &Settings, layer: &Layer) -> bool {
    let Some(id) = crate::paths::title_id(s.get("game_dir")) else { return false };
    std::fs::read_to_string(layer.data.join(id).join("settings.ini")).is_ok_and(|t| fullscreen_with_hdr(s, &t))
}

/// The title's quality options that have an `ultra` level (settings.ini's [untested] page), as
/// the launcher's experimental ultra quality sets them.
pub const ULTRA_KEYS: &[&str] = &[
    "directional_shadow_quality", "global_illumination_quality", "lighting_quality", "local_shadow_quality",
    "mirror_quality", "particle_quality", "reflection_quality", "subsurface_scatter_quality", "tessellation",
    "volumetrics_quality", "water_quality", "alpha_transmission", "bvh_quality", "decal_quality",
    "deepsurface_quality", "fur_display_quality", "hair_gpu_memory_budget", "hair_simulation_quality",
    "texture_streaming_quality", "people_texture_limit", "people_props_texture_limit", "pom_quality",
    "rt_directional_shadows", "rt_local_shadows", "shadow_alpha_shadow_quality", "shadow_grass_shadows",
    "shadow_soft_shadows", "tree_quality", "imposter_quality", "vehicle_texture_limit",
    "volumetrics_lighting_quality", "water_lighting_quality", "water_simulation_quality",
    "water_surface_wave_sim_quality", "water_tessellation_quality", "weapon_texture_limit", "timecycle_quality",
];

/// The ultra quality switch as settings.ini lines: on, every option of [`ULTRA_KEYS`] at `ultra`;
/// off, back to `default` (the title's own) only those that `current` (the file now) has at
/// `ultra`, so that an option set by hand in F10 to another level stays as it is.
fn ultra_values(on: bool, current: &str) -> Values {
    let at_ultra = |k: &str| {
        current.lines().rev().find_map(|l| {
            let (key, value) = l.split_once('=')?;
            key.trim().eq_ignore_ascii_case(k).then(|| value.trim().eq_ignore_ascii_case("ultra"))
        }) == Some(true)
    };
    ULTRA_KEYS
        .iter()
        .filter(|k| on || at_ultra(k))
        .map(|&k| (k, if on { "ultra" } else { "default" }.to_owned()))
        .collect()
}

/// The launcher's record, in the title's data folder, of the values it last wrote to
/// `settings.ini` and `menu_style.ini` at a Play ([`to_write`]).
const WRITTEN: &str = "launcher_written.ini";

/// Of `values` (for the file `name`, `settings` or `menu`), those to write at a Play: each that
/// differs from what the launcher wrote at the last one (`before`, [`WRITTEN`]'s text), or that
/// the file (`now`, its text) has no line for. A value the launcher's pages did not change is
/// left as the file has it, so that a change made in F10 since stays.
fn to_write(name: &str, values: &Values, before: &str, now: &str) -> Values {
    values
        .iter()
        .filter(|(k, v)| {
            crate::options::value_in(before, &format!("{name}.{k}")).as_deref() != Some(v.as_str())
                || crate::options::value_in(now, k).is_none()
        })
        .cloned()
        .collect()
}

/// What `controls.ini` takes of the launcher's choices: the mouse's sensitivity and its Y axis,
/// as F10's values have them (`1`, not `1.0`).
pub fn controls_choices(s: &Settings) -> Values {
    let sens = match s.get("mouse_sens") {
        "1.0" => "1",
        "2.0" => "2",
        v => v,
    };
    vec![("sensitivity", sens.to_owned()), ("invert_y", if s.on("invert_y") { "1" } else { "0" }.to_owned())]
}

/// [`WRITTEN`]'s text for the values of a Play: those of `settings.ini`, `menu_style.ini` and
/// `controls.ini`, each with whether its file was written; of one that was not, the lines of `before`.
fn written_text(before: &str, files: [(&Values, bool); 3]) -> String {
    let mut out = String::from("; What the Clancy launcher last wrote to settings.ini, menu_style.ini and controls.ini (it writes a\r\n; value again only when its pages change it, so that a change made in F10 stays).\r\n");
    for (name, (values, written)) in ["settings", "menu", "controls"].into_iter().zip(files) {
        if !written {
            for line in before.lines().filter(|l| l.strip_prefix(name).is_some_and(|r| r.starts_with('.'))) {
                out.push_str(&format!("{line}\r\n"));
            }
            continue;
        }
        for (k, v) in values {
            out.push_str(&format!("{name}.{k} = {v}\r\n"));
        }
    }
    out
}

/// `key`'s value in the file (`now`) where F10 changed it since the launcher wrote it at the last
/// Play (as [`WRITTEN`]'s text, `before`, has it).
fn changed_in_f10(name: &str, key: &str, before: &str, now: &str) -> Option<String> {
    let was = crate::options::value_in(before, &format!("{name}.{key}"))?;
    let is = crate::options::value_in(now, key)?;
    (!is.eq_ignore_ascii_case(&was)).then_some(is)
}

/// The launcher's choices F10 changed since the last Play, as the launcher keeps them: from
/// [`WRITTEN`]'s text (`before`), `settings.ini`'s and `menu_style.ini`'s (`settings`, `menu`);
/// `dlss`, whether a DLSS choice can be kept. Nothing before a Play of a launcher that keeps the
/// record (who changed what is not known then).
pub fn f10_changes(before: &str, settings: &str, menu: &str, controls: &str, dlss: bool) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    match changed_in_f10("controls", "sensitivity", before, controls).as_deref() {
        Some("1") => out.push(("mouse_sens", "1.0".into())),
        Some("2") => out.push(("mouse_sens", "2.0".into())),
        Some(v) => out.push(("mouse_sens", v.to_owned())),
        None => {}
    }
    match changed_in_f10("controls", "invert_y", before, controls).as_deref() {
        Some("1") => out.push(("invert_y", "on".into())),
        Some("0") => out.push(("invert_y", "off".into())),
        _ => {}
    }
    let st = |k: &str| changed_in_f10("settings", k, before, settings);
    let mn = |k: &str| changed_in_f10("menu", k, before, menu);
    let now = |k: &str| crate::options::value_in(settings, k);
    for (file_key, key) in [
        ("vsync", "vsync"),
        ("first_person", "first_person"),
        ("texture_detail", "texture_detail"),
        ("texture_upgrades_a_frame", "texture_upgrades"),
        ("upscaler_sharpening", "sharpening"),
    ] {
        if let Some(v) = st(file_key) {
            out.push((key, v));
        }
    }
    // On only where the file says on: off, `default` (the game's own: off, 2.0) or anything else is off.
    match st(WEATHER).as_deref() {
        Some("on" | "1") => out.push((WEATHER, "on".into())),
        Some(_) => out.push((WEATHER, "off".into())),
        None => {}
    }
    if let Some(v) = st("language") {
        out.push(("language", if v == "default" { "auto".into() } else { v }));
    }
    // Only the launcher's own caps: its picker would make any other its first.
    if let Some(v) = st("frame_rate").filter(|v| ["30", "40", "60"].contains(&v.as_str())) {
        out.push(("frame_rate", v));
    }
    const MODES: [&str; 6] = ["native", "ultra quality", "quality", "balanced", "performance", "ultra performance"];
    if st("upscaler").is_some() || st("upscaler_mode").is_some() {
        match (now("upscaler").as_deref(), now("upscaler_mode")) {
            (Some("off"), _) => out.push(("upscaler", "game taa".into())),
            (Some(by @ ("fsr" | "dlss" | "xess")), Some(mode)) if (by != "dlss" || dlss) && MODES.contains(&mode.as_str()) => {
                out.push(("upscaler", format!("{by} {mode}")));
            }
            _ => {}
        }
    }
    if st("frame_generation").is_some() || st("frame_generator").is_some() {
        match (now("frame_generation").as_deref(), now("frame_generator")) {
            (Some("off"), _) => out.push(("frame_generation", "off".into())),
            (Some(factor), Some(by)) => {
                let choice = format!("{by} {factor}");
                if ["dlss 2x", "dlss 3x", "dlss 4x", "fsr 2x", "mvfg 2x", "mvfg 3x", "mvfg 4x", "xess 2x", "xess 3x", "xess 4x"].contains(&choice.as_str()) && (by != "dlss" || dlss) {
                    out.push(("frame_generation", choice));
                }
            }
            _ => {}
        }
    }
    for (file_key, key) in [("prompts", "prompts"), ("controls", "input"), ("fg_backend", "fg_backend")] {
        if let Some(v) = mn(file_key) {
            out.push((key, v));
        }
    }
    for (file_key, key) in [("ds_triggers", "ds_triggers"), ("perf_overlay", "perf_panel"), ("output", "hdr")] {
        match mn(file_key).as_deref() {
            Some("1") => out.push((key, "on".into())),
            Some("0") => out.push((key, "off".into())),
            _ => {}
        }
    }
    out
}

/// [`f10_changes`] for `game_dir`'s title in `layer`'s data folder.
pub fn f10_changes_of(layer: &Layer, game_dir: &str, dlss: bool) -> Vec<(&'static str, String)> {
    let Some(id) = crate::paths::title_id(game_dir) else { return Vec::new() };
    let data = layer.data.join(id);
    let read = |name: &str| std::fs::read_to_string(data.join(name)).unwrap_or_default();
    let controls = crate::options::read_text(&crate::options::controls_path(layer));
    f10_changes(&read(WRITTEN), &read("settings.ini"), &read("menu_style.ini"), &controls, dlss)
}

/// The ultra quality switch turned off: the options it put at `ultra` back to the title's own,
/// in the `settings.ini` of `game_dir`'s title (nothing where its id is not known).
pub fn ultra_off(layer: &Layer, game_dir: &str) -> std::io::Result<()> {
    let Some(id) = crate::paths::title_id(game_dir) else { return Ok(()) };
    let ini = layer.data.join(id).join("settings.ini");
    let now = match std::fs::read_to_string(&ini) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let back = ultra_values(false, &now);
    if back.is_empty() { Ok(()) } else { set_ini_values(&ini, &back) }
}

/// The translator's version the shader cache keys on, as `clancy.exe shader-key` says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShaderKey {
    /// `manifest <baseline>.<epoch>` (the release check's manifest), or `sources <digest>`
    /// (every program keyed on the translator's sources): what the launcher keeps of the last
    /// start (`shaders_seen`).
    pub version: String,
    /// The programs of the release check's corpus.
    pub programs: usize,
    /// The programs whose output changed at each epoch.
    pub changed: Vec<(u32, usize)>,
}

/// What `layer`'s `clancy.exe shader-key` says; `None` where it cannot be asked (an older
/// executable).
pub fn shader_key(layer: &Layer) -> Option<ShaderKey> {
    use std::os::windows::process::CommandExt;
    let out = crate::paths::helper_output(std::process::Command::new(&layer.exe).arg("shader-key").creation_flags(0x0800_0000)).ok()?;
    if !out.status.success() {
        return None;
    }
    parse_shader_key(&String::from_utf8_lossy(&out.stdout))
}

/// `clancy.exe shader-key`'s lines (other lines, the D3D12 runtime's among them, passed over).
fn parse_shader_key(text: &str) -> Option<ShaderKey> {
    let mut key = ShaderKey::default();
    for line in text.lines().map(str::trim) {
        if let Some(version) = line.strip_prefix("key ") {
            key.version = version.to_owned();
        } else if let Some(n) = line.strip_prefix("programs ") {
            key.programs = n.parse().ok()?;
        } else if let Some(list) = line.strip_prefix("changed") {
            for pair in list.split_whitespace() {
                let (epoch, n) = pair.split_once(':')?;
                key.changed.push((epoch.parse().ok()?, n.parse().ok()?));
            }
        }
    }
    (!key.version.is_empty()).then_some(key)
}

/// Whether the start after `seen` (the version of the last start, `shaders_seen`; empty before
/// the first) translates enough shaders again to say so: every one where the cache keys on the
/// sources or the manifest's series is another, else those whose output changed at an epoch
/// after the one seen, said where they are at least a twentieth of the corpus (some of the
/// game's ~26,000 programs translated again take seconds, not minutes). A host the release
/// check did not translate for (`clancy shader-manifest`'s profiles) translates everything
/// again whenever the sources change, which this cannot tell.
pub fn shaders_notice(seen: &str, now: &ShaderKey) -> bool {
    if seen == now.version {
        return false;
    }
    let manifest = |v: &str| v.strip_prefix("manifest ")?.split_once('.').map(|(b, e)| (b.to_owned(), e.to_owned()));
    let (Some((base, _)), Some((seen_base, seen_epoch))) = (manifest(&now.version), manifest(seen)) else {
        return true;
    };
    let Ok(seen_epoch) = seen_epoch.parse::<u32>() else { return true };
    if base != seen_base {
        return true;
    }
    let changed: usize = now.changed.iter().filter(|(e, _)| *e > seen_epoch).map(|(_, n)| n).sum();
    changed * 20 >= now.programs.max(1)
}

/// Backups of the saves kept, the newest.
const SAVE_BACKUPS: usize = 5;

/// The title's saves (`data\<title>\saves` and `storage`) copied into
/// `backups\saves-<stamp>` before a start; the oldest beyond [`SAVE_BACKUPS`] removed.
/// Nothing when there are no saves yet. The saves are small (a few MB).
pub fn backup_saves(data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    let to = copy_saves(data, backups, stamp)?;
    if to.is_some() {
        prune_backups(backups)?;
    }
    Ok(to)
}

/// The weather fix: its choice, here and in `settings.ini`, and the variable that wins over it.
const WEATHER: &str = "weather_fix";
const WEATHER_VAR: &str = "CLANCY_WEATHER_FIX";

/// What the launcher did about the weather fix in a title's data folder, kept there (an older launcher
/// and F10 leave it alone): turned on once, and where the saves of before it were copied (`none`: there
/// were none).
const WEATHER_RECORD: &str = "launcher_weather.ini";
const TURNED_ON: &str = "turned_on";
const SAVES_KEPT: &str = "saves_kept";
/// The weather fix's line in [`WRITTEN`].
const WRITTEN_WEATHER: &str = "settings.weather_fix";

/// `key` of the title's [`WEATHER_RECORD`] in `data` (`None`: not there, or empty).
fn weather_recorded(data: &Path, key: &str) -> Option<String> {
    crate::options::value_in(&crate::options::read_text(&data.join(WEATHER_RECORD)), key).filter(|v| !v.is_empty())
}

fn record_weather(data: &Path, key: &'static str, value: &str) -> std::io::Result<()> {
    with_weather_record_locked(data, |text| Some(crate::options::with_value(text, key, value)))
}

/// The lock of [`WEATHER_RECORD`], beside it: its handle, held with no sharing, is the lock (the
/// file itself stays; neither the launcher nor the runtime removes it). The runtime takes the same.
const WEATHER_LOCK: &str = "launcher_weather.ini.lock";
/// The record written whole here first, then renamed over it (the runtime's name too).
const WEATHER_NEW: &str = "launcher_weather.ini.new";
/// How many times the lock is tried, 50 ms apart (10 s), before giving up without writing.
const WEATHER_LOCK_TRIES: u32 = 200;

/// [`WEATHER_RECORD`] in `data` changed under its lock, as the runtime changes it: the lock taken
/// (waited for while another program holds it, [`WEATHER_LOCK_TRIES`] times), the record read again
/// then (absent: empty), `change` given that text (its new text, or `None` to leave it), the new text
/// written to [`WEATHER_NEW`] and renamed over the record; nothing written where it would not change
/// (a file made read-only by hand stays). The lock let go, its file left. May wait up to 10 s.
fn with_weather_record_locked(data: &Path, change: impl FnOnce(&str) -> Option<String>) -> std::io::Result<()> {
    with_weather_record_locked_for(data, WEATHER_LOCK_TRIES, change)
}

fn with_weather_record_locked_for(data: &Path, tries: u32, change: impl FnOnce(&str) -> Option<String>) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::create_dir_all(data)?;
    let lock = data.join(WEATHER_LOCK);
    let mut tried = 0;
    let _held = loop {
        match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(&lock) {
            Ok(f) => break f,
            // Held by another program (sharing, lock, access): tried again 50 ms later.
            Err(e) if matches!(e.raw_os_error(), Some(32 | 33 | 5)) => {
                tried += 1;
                if tried >= tries {
                    return Err(std::io::Error::other(format!("{} held by another program for {} s", lock.display(), u64::from(tries) * 50 / 1000)));
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    };
    let path = data.join(WEATHER_RECORD);
    let old = crate::options::read_text(&path);
    let Some(new) = change(&old) else { return Ok(()) };
    if new == old {
        return Ok(());
    }
    let tmp = data.join(WEATHER_NEW);
    let written = std::fs::write(&tmp, new.as_bytes()).and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Where the saves of before the weather fix were copied (`at`, or `none`), recorded under the lock:
/// the first to record it wins. Where the runtime (or another launcher) recorded it meanwhile, this
/// copy (`kept`) is taken away and it is a success: the saves are kept. A failure takes it away too.
fn record_saves_kept(data: &Path, at: &str, kept: Option<&Path>) -> std::io::Result<()> {
    let mut lost = false;
    let result = with_weather_record_locked(data, |text| {
        if crate::options::value_in(text, SAVES_KEPT).is_some_and(|v| !v.is_empty()) {
            lost = true;
            None
        } else {
            Some(crate::options::with_value(text, SAVES_KEPT, at))
        }
    });
    if (lost || result.is_err())
        && let Some(k) = kept
    {
        let _ = std::fs::remove_dir_all(k);
    }
    result
}

/// Whether the game's `settings.ini` at `path` holds nothing: not there, or with no `key = value` line
/// (comments and sections aside). One that is there but cannot be read is not empty.
pub fn game_settings_empty(path: &Path) -> bool {
    match std::fs::read(path) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(bytes) => !crate::options::decode(&bytes).lines().map(str::trim).any(|l| !l.is_empty() && !l.starts_with([';', '#', '[']) && l.contains('=')),
    }
}

/// Whether this folder's game was never started: its title's data has no record of a start (the
/// launcher writes [`WRITTEN`] at each, PLAY, a preparation or a benchmark; neither a reset nor a lost
/// `launcher.ini` takes it away), no save, an empty or missing `settings.ini`, and the folder no
/// `logs\play.log`.
pub fn never_played(home: &Path, data: &Path) -> bool {
    // Saves are counted in the data folder's titles (this one's `saves` among them).
    let saves = data.parent().map_or(0, |all| crate::services::saves_in(all).0);
    !data.join(WRITTEN).exists() && saves == 0 && game_settings_empty(&data.join("settings.ini")) && !home.join("logs").join("play.log").exists()
}

/// The title's data folder, where its id is known.
fn title_data(s: &Settings, layer: &Layer) -> Option<PathBuf> {
    crate::paths::title_id(s.get("game_dir")).map(|id| layer.data.join(id))
}

/// The draw distances the Light profile and the suggestion on small and weak cards wrote before 2.0,
/// all three at once: what neither does any more (they made things come in as the player moved).
const OLD_LIGHT: [(&str, &str); 3] = [("object_detail_distance", "0.75"), ("grass_lod", "0.5"), ("texture_distance_all", "0.75")];

/// The Ultimate Edition and the Vice City Pack turned on once for settings from before they were
/// on by default (`launcher.ini` with no `store_version`), and saved to `ini`; a choice made after
/// that stays.
pub fn store_on_once(s: &mut Settings, ini: &Path) {
    use crate::settings::STORE_VERSION;
    if s.get("store_version") == STORE_VERSION {
        return;
    }
    s.set("store_ultimate", "on");
    s.set("store_vice_city", "on");
    s.set("store_version", STORE_VERSION);
    let _ = s.save(ini);
}

/// Once, for settings from before 2.0 (`launcher.ini` with no `distances_version`): the title's
/// `settings.ini` with all three distances as [`OLD_LIGHT`] has them is put back to the title's own,
/// and said in `logs\launcher.log`. Any other mix was the player's and stays. Saved to `ini` once the
/// title's data was looked at; where it cannot be yet (no game folder found, a folder moved), or a
/// file could not be written, it is tried again at the next start.
pub fn distances_back_once(s: &mut Settings, layer: Option<&Layer>, ini: &Path) {
    use crate::settings::DISTANCES_VERSION;
    if s.get("distances_version") == DISTANCES_VERSION {
        return;
    }
    let Some((l, data)) = layer.and_then(|l| title_data(s, l).map(|d| (l, d))) else { return };
    let file = data.join("settings.ini");
    let text = crate::options::read_text(&file);
    let number = |v: &str| v.trim().parse::<f64>().ok();
    let old = OLD_LIGHT.iter().all(|(k, v)| crate::options::value_in(&text, k).is_some_and(|now| number(&now).is_some() && number(&now) == number(v)));
    if old {
        let back: Vec<(&str, String)> = OLD_LIGHT.iter().map(|(k, _)| (*k, "default".to_owned())).collect();
        if crate::options::set_values(&file, &back).is_err() {
            return;
        }
        launcher_log(&l.home, "the draw distances of the old Light profile (0.75, 0.5, 0.75) put back to the game's own");
    }
    s.set("distances_version", DISTANCES_VERSION);
    let _ = s.save(ini);
}

/// Once, for settings from before 2.0 (`launcher.ini` with no `effects_version`): motion blur `off`
/// in the title's `settings.ini` where the launcher may have written it (the suggestion of 7 or later,
/// 1.9.6 on, once offered: the ones before never turned it off; or the PS5 Pro profile, all of whose
/// other options are still as it set them) is put
/// back to the game's own, and said in `logs\launcher.log`. Off with neither, it was the player's and
/// stays. Saved to `ini` once the title's data was looked at; else tried again at the next start.
pub fn effects_back_once(s: &mut Settings, layer: Option<&Layer>, ini: &Path) {
    use crate::settings::EFFECTS_VERSION;
    if s.get("effects_version") == EFFECTS_VERSION {
        return;
    }
    let Some((l, data)) = layer.and_then(|l| title_data(s, l).map(|d| (l, d))) else { return };
    let file = data.join("settings.ini");
    let text = crate::options::read_text(&file);
    let is = |k: &str, v: &str| crate::options::value_in(&text, k).is_some_and(|now| now.trim().eq_ignore_ascii_case(v));
    let suggested = s.get("reco_version").trim().parse::<u32>().is_ok_and(|v| v >= 7);
    // The profile's frame rate was 60 before 2.0 (it has no reader in the game).
    let ps5_pro = crate::system::PS5_PRO.iter().all(|(k, v)| is(k, v) || *k == "desired_fps");
    if is("motion_blur", "off") && (suggested || ps5_pro) {
        if crate::options::set_values(&file, &[("motion_blur", "default".to_owned())]).is_err() {
            return;
        }
        launcher_log(&l.home, "motion blur, turned off by an older suggestion or the PS5 Pro profile, put back to the game's own");
    }
    s.set("effects_version", EFFECTS_VERSION);
    let _ = s.save(ini);
}

/// Once, for settings from before the launcher's default of 30 (2.0, the owner's; `launcher.ini` with
/// no `rate_version`): a cap of 60, the launcher's default until then and so not known to be the
/// player's, becomes 30 and is said in `logs\launcher.log`. Not where
/// F10 changed the cap in the title's `settings.ini` since the last Play: that one is the player's.
/// `true` when it was put back (Home says so once). Saved to `ini`; without `clancy.exe`, tried again at
/// the next start.
pub fn rate_back_once(s: &mut Settings, layer: Option<&Layer>, ini: &Path) -> bool {
    use crate::settings::RATE_VERSION;
    if s.get("rate_version") == RATE_VERSION {
        return false;
    }
    let Some(l) = layer else { return false };
    let f10 = title_data(s, l).is_some_and(|d| {
        let read = |name: &str| std::fs::read_to_string(d.join(name)).unwrap_or_default();
        let written = crate::options::value_in(&read(WRITTEN), "settings.frame_rate");
        let now = crate::options::value_in(&read("settings.ini"), "frame_rate");
        matches!((written, now), (Some(w), Some(n)) if !w.trim().eq_ignore_ascii_case(n.trim()))
    });
    let back = s.get("frame_rate").trim() == "60" && !f10;
    if back {
        s.set("frame_rate", DEFAULT_RATE.to_string());
        launcher_log(&l.home, "the frame rate cap of 60, the launcher's default before 2.0, set to 30");
    }
    s.set("rate_version", RATE_VERSION);
    let _ = s.save(ini);
    back
}

/// A line in `logs\launcher.log`: what the launcher changed by itself.
pub(crate) fn launcher_log(home: &Path, what: &str) {
    use std::io::Write;
    let logs = home.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(logs.join("launcher.log")) {
        let _ = write!(f, "{} {what}\r\n", crate::paths::stamp_now());
    }
}

/// Settings from before 2.0 (`launcher.ini` with no `weather_version`) given the version once, and saved
/// to `ini`; their choice of the weather fix kept as it is. It is never turned on by the launcher (2.0,
/// the owner's: off by default, as it writes the season into the saves); the record says the choice is
/// settled, for an older launcher that drops the version.
pub fn weather_version_once(s: &mut Settings, layer: Option<&Layer>, ini: &Path) {
    use crate::settings::WEATHER_VERSION;
    if s.get("weather_version") == WEATHER_VERSION {
        return;
    }
    let data = layer.and_then(|l| title_data(s, l));
    s.set("weather_version", WEATHER_VERSION);
    if s.save(ini).is_ok()
        && let Some(d) = data.filter(|d| d.is_dir())
    {
        let _ = record_weather(&d, TURNED_ON, "1");
    }
}

/// This version's choice about the weather fix is saved in `ini` (`launcher.ini`): the title's data says
/// so too, for the day an older launcher drops it from there. Not where it could not be saved, or the
/// turning on would be lost with it.
pub fn weather_settled(s: &Settings, layer: &Layer, ini: &Path) {
    let saved = ini.is_file() && Settings::load(ini).get("weather_version") == crate::settings::WEATHER_VERSION;
    if saved && let Some(d) = title_data(s, layer) {
        let _ = record_weather(&d, TURNED_ON, "1");
    }
}

/// An older launcher going in over this one: with the weather fix on (here or in F10) and no copy of the
/// saves made yet, its game would have it on without one. Off there, in every file it reads, and turned
/// on again back here. Otherwise the choice stays, and is known here as made.
pub fn weather_before_older(s: &mut Settings, layer: Option<&Layer>) {
    let data = layer.and_then(|l| title_data(s, l));
    let wanted = data.as_deref().map_or_else(|| s.on(WEATHER), |d| weather_wanted(s, d));
    let kept = data.as_deref().is_some_and(|d| weather_recorded(d, SAVES_KEPT).is_some());
    if !wanted || kept {
        // F10's off, not taken here yet (the launcher open since): the older one would pass its own on.
        if !wanted {
            s.set(WEATHER, "off");
        }
        if let Some(d) = &data {
            let _ = record_weather(d, TURNED_ON, "1");
        }
        return;
    }
    s.set(WEATHER, "off");
    s.set("weather_version", "");
    if let Some(d) = data.filter(|d| d.is_dir()) {
        let _ = record_weather(&d, TURNED_ON, "0");
        // Both, or this launcher would take the file's as F10's own change.
        if set_ini_values(&d.join("settings.ini"), &vec![(WEATHER, "off".into())]).is_ok() {
            let _ = set_ini_values(&d.join(WRITTEN), &vec![(WRITTEN_WEATHER, "off".into())]);
        }
    }
}

/// Whether the next game would have the weather fix: `settings.ini`'s, or the page's choice where that is
/// what the Play writes there ([`to_write`]).
fn weather_wanted(s: &Settings, data: &Path) -> bool {
    let read = |name: &str| std::fs::read_to_string(data.join(name)).unwrap_or_default();
    let (before, now) = (read(WRITTEN), read("settings.ini"));
    if !to_write("settings", &vec![(WEATHER, s.get(WEATHER).to_owned())], &before, &now).is_empty() {
        return s.on(WEATHER);
    }
    // On only where the file says so: not said, or `default`, is the game's own, off (2.0).
    matches!(crate::options::value_in(&now, WEATHER).as_deref(), Some("on" | "1"))
}

/// Whether the game about to start is told to go without the weather fix (the variable, for that game
/// alone), by what `settings.ini` says once the Play has written it: on there (not said, or `default`,
/// is `clancy.exe`'s own, off since 2.0), but with no copy of the saves of before it, or with the page's
/// off not written (a file made read-only by hand). Without the title's id, always.
pub fn weather_withheld(s: &Settings, layer: &Layer) -> bool {
    let Some(data) = title_data(s, layer) else { return true };
    let file = std::fs::read_to_string(data.join("settings.ini")).unwrap_or_default();
    let on = matches!(crate::options::value_in(&file, WEATHER).as_deref(), Some("on" | "1"));
    on && (weather_recorded(&data, SAVES_KEPT).is_none() || !weather_wanted(s, &data))
}

/// Why a game goes without the weather fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoWeather {
    /// The title's id is not known (no `MicrosoftGame.config`): nor are its saves.
    NoId,
    /// The saves could not be copied: why.
    NotCopied(String),
}

/// Before the first game with the weather fix (it changes the season the saves keep, with no way back):
/// the title's saves copied into `backups\before-weather-fix-<stamp>`, once for a data folder. A failure
/// is tried again at the next Play.
pub fn keep_saves_before_weather(s: &Settings, layer: &Layer, stamp: &str) -> Result<(), NoWeather> {
    let Some(data) = title_data(s, layer) else {
        return if s.on(WEATHER) { Err(NoWeather::NoId) } else { Ok(()) };
    };
    if !weather_wanted(s, &data) || weather_recorded(&data, SAVES_KEPT).is_some() {
        return Ok(());
    }
    let failed = |e: std::io::Error| NoWeather::NotCopied(e.to_string());
    // Copied first, out of the record's lock (as the runtime does); then recorded under it.
    let kept = backup_before_weather(&data, &layer.home.join("backups"), stamp).map_err(failed)?;
    let at = kept.as_ref().map_or_else(|| "none".to_owned(), |k| k.display().to_string());
    // Not recorded, it would be copied again at each Play: taken away ([`record_saves_kept`]).
    record_saves_kept(&data, &at, kept.as_deref()).map_err(failed)
}

/// Other saves about to be put in the title's data folder: copied too before a game with the weather
/// fix. Said before they are: a change cut short has changed them too.
pub fn weather_saves_changing(data: &Path) {
    // Emptied under the lock, where it has a value (read again there): the one write that may replace one.
    let _ = with_weather_record_locked(data, |text| {
        crate::options::value_in(text, SAVES_KEPT).filter(|v| !v.is_empty()).map(|_| crate::options::with_value(text, SAVES_KEPT, ""))
    });
}

/// [`weather_saves_changing`] for every title of the data folder `all`.
pub fn weather_saves_changing_in(all: &Path) {
    for title in std::fs::read_dir(all).into_iter().flatten().flatten().filter(|e| e.path().is_dir()) {
        weather_saves_changing(&title.path());
    }
}

/// The title's saves copied into `backups\before-weather-fix-<stamp>`: nothing removes it, not being one
/// of the five. Nothing when there are no saves yet; a copy cut short is taken away again.
fn backup_before_weather(data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    let to = backups.join(format!("before-weather-fix-{stamp}"));
    copy_saves_to(data, &to).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&to);
    })
}

/// The title's saves (`saves` and `storage` of `data`) copied into `backups\saves-<stamp>`;
/// nothing when there are none.
fn copy_saves(data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    copy_saves_to(data, &backups.join(format!("saves-{stamp}")))
}

/// [`copy_saves`], into the folder `to`.
fn copy_saves_to(data: &Path, to: &Path) -> std::io::Result<Option<PathBuf>> {
    let parts: Vec<&str> = SAVE_PARTS.into_iter().filter(|p| data.join(p).is_dir()).collect();
    if parts.is_empty() {
        return Ok(None);
    }
    for p in &parts {
        copy_tree(&data.join(p), &to.join(p))?;
    }
    Ok(Some(to.to_path_buf()))
}

/// The backups of the saves beyond [`SAVE_BACKUPS`], the oldest, removed.
fn prune_backups(backups: &Path) -> std::io::Result<()> {
    let mut kept: Vec<PathBuf> = std::fs::read_dir(backups)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("saves-")))
        .collect();
    kept.sort();
    while kept.len() > SAVE_BACKUPS {
        let _ = std::fs::remove_dir_all(kept.remove(0));
    }
    Ok(())
}

/// What of a title's data folder is its saves: the saves themselves and its persistent local
/// storage.
const SAVE_PARTS: [&str; 2] = ["saves", "storage"];

/// The folder holding the title's saves (its `saves` folder in it) that a folder picked to
/// import from stands for: a backup (`backups\saves-<stamp>`), a title's data folder, another
/// install (Clancy or a fork: `data\<title>`), its `data` folder, or the `saves` folder itself.
pub fn saves_source(picked: &Path, title: &str) -> Option<PathBuf> {
    let base = match picked.file_name() {
        Some(n) if n.eq_ignore_ascii_case("saves") => picked.parent()?,
        _ => picked,
    };
    [base.to_path_buf(), base.join(title), base.join("data").join(title)].into_iter().find(|c| c.join("saves").is_dir())
}

/// The saves of `from` (a [`saves_source`]) put in place of the title's in `data`, after those
/// are copied into `backups\saves-<stamp>`. Each part goes in whole, copied beside and then
/// renamed over: a merge could keep a container's newer version (the highest wins,
/// `xgamesave`) over the one imported. A part `from` lacks stays as it is. The backups beyond
/// [`SAVE_BACKUPS`] are pruned after the import, since `from` may be one of them. The backup
/// made, if there were saves to keep.
pub fn replace_saves(from: &Path, data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    let kept = copy_saves(data, backups, stamp)?;
    for p in SAVE_PARTS {
        let source = from.join(p);
        if !source.is_dir() {
            continue;
        }
        let new = data.join(format!("{p}.import"));
        if new.exists() {
            std::fs::remove_dir_all(&new)?;
        }
        copy_tree(&source, &new)?;
        let to = data.join(p);
        if to.exists() {
            std::fs::remove_dir_all(&to)?;
        }
        std::fs::rename(&new, &to)?;
    }
    if kept.is_some() {
        prune_backups(backups)?;
    }
    Ok(kept)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let path = e.path();
        if path.is_dir() {
            copy_tree(&path, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&path, to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// The frame-rate caps the title's menu (F10) and `settings.ini` take.
const RATE_STEPS: [u32; 5] = [30, 40, 60, 120, 240];
/// The frame-rate caps the launcher offers: any whole number between.
pub const RATE_RANGE: std::ops::RangeInclusive<u32> = 15..=240;

/// The launcher's frame-rate cap where none is chosen (a new folder, and the value for `default` or
/// anything out of [`RATE_RANGE`]): 30 since 2.0 (the owner's), written as 30, frame generation
/// multiplying it on the screen.
pub const DEFAULT_RATE: u32 = 30;

/// The frame-rate cap a settings value asks for, within [`RATE_RANGE`]; `None` for anything else
/// (`default` among them).
pub fn chosen_rate(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok().filter(|r| RATE_RANGE.contains(r))
}

/// The frame-rate cap a settings value comes to: its own ([`chosen_rate`]), else [`DEFAULT_RATE`].
pub fn frame_rate(value: &str) -> u32 {
    chosen_rate(value).unwrap_or(DEFAULT_RATE)
}

/// `values` set in the ini file at `path`, every other line kept: the last line of a key
/// replaced (case ignored), a key with none appended. UTF-8 with no byte-order mark. A file
/// that would not change is not written (one made read-only by hand stays as it is).
pub fn set_ini_values(path: &Path, values: &Values) -> std::io::Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let old = std::fs::read_to_string(path).ok();
    let mut lines: Vec<String> = old.as_deref().map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default();
    for (k, v) in values {
        let line = format!("{k} = {v}");
        let at = lines.iter().rposition(|l| {
            let t = l.trim_start();
            t.len() >= k.len() && t[..k.len()].eq_ignore_ascii_case(k) && t[k.len()..].trim_start().starts_with('=')
        });
        match at {
            Some(i) => lines[i] = line,
            None => lines.push(line),
        }
    }
    let mut text = lines.join("\r\n");
    text.push_str("\r\n");
    if old.as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// The environment `clancy.exe` starts with, in order (a later name replaces an earlier one, the
/// case of names ignored). Without what the window knows of the card ([`dlssint8::Gate`], given by
/// [`start`] and [`prepare`]) it has no DLSS INT8 package.
///
/// [`dlssint8::Gate`]: crate::dlssint8::Gate
pub fn environment(s: &Settings, layer: &Layer, files_written: bool, stamp: &str) -> Vec<(String, String)> {
    environment_for(s, layer, files_written, stamp, None)
}

/// [`environment`] for the game, with DLSS INT8 as `int8` allows it; `None` for a command
/// `clancy.exe` runs for the launcher, which loads no package.
fn environment_for(s: &Settings, layer: &Layer, files_written: bool, stamp: &str, int8: Option<&crate::dlssint8::Gate>) -> Vec<(String, String)> {
    let mut e: Vec<(String, String)> = Vec::new();
    let set = |e: &mut Vec<(String, String)>, k: &str, v: String| {
        e.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
        e.push((k.to_owned(), v));
    };
    let bin = &layer.bin;
    set(&mut e, "CLANCY_GAME_DIR", s.get("game_dir").trim().to_owned());
    set(&mut e, "CLANCY_DATA_DIR", layer.data.display().to_string());
    set(&mut e, "CLANCY_CACHE_DIR", crate::paths::cache_dir(&layer.home, s.get("cache_dir")).display().to_string());
    if let Some(r) = &layer.replace {
        set(&mut e, "CLANCY_SHADER_REPLACE", r.display().to_string());
    }
    if s.on("skip_intro") {
        set(&mut e, "CLANCY_SKIP_INTRO", "1".into());
    }
    if s.get("window_mode") == "fullscreen" {
        set(&mut e, "CLANCY_DISPLAY_MODE", "fullscreen".into());
    }
    if s.on("screen_size") {
        set(&mut e, "CLANCY_DISPLAY_SIZE", "host".into());
    }
    if has_dlss(Some(layer)) {
        set(&mut e, "CLANCY_DLSS_PATH", bin.join("dlss").display().to_string());
    }
    // Intel's frame generation is asked for in the file (`frame_generator = xess`, 2.0); its
    // libraries' folder is given all the same (clancy.exe looks in `bin\xess` by itself).
    // `CLANCY_XESS_FG` is not passed: it would win over the file, and F10 could not change it.
    // Intel's library's folder, for its frame generation or its upscaler (`upscaler = xess` in the
    // file, or `CLANCY_UPSCALER` below where there is no file).
    let xess_up = mode_of(s.get("upscaler"), "xess ").is_some() && has_xess_sr(Some(layer));
    if (xess_factor(s.get("frame_generation")).is_some() && has_xess(Some(layer))) || xess_up {
        set(&mut e, "CLANCY_XESS_PATH", bin.join("xess").display().to_string());
    }
    if let Some(size) = resolution_variable(s.get("resolution"), s.get("monitor")) {
        set(&mut e, "CLANCY_RESOLUTION", size);
    }
    // The monitor the game is shown on, where it is not the primary (`clancy_gpu` `monitor`).
    if s.get("monitor") != "primary" && !s.get("monitor").is_empty() {
        set(&mut e, "CLANCY_MONITOR", s.get("monitor").into());
    }
    if has_fsr(Some(layer)) {
        set(&mut e, "CLANCY_FSR_PATH", bin.join("fsr").display().to_string());
        if s.get("fsr_version") == "3.1" {
            set(&mut e, "CLANCY_FSR_VERSION", "3".into());
        }
    }
    // Off by default in the layer, asked for on the Graphics page: a 16x anisotropy floor for the
    // game's anisotropic samplers, and texture distance 1.5 (the layer gives it only on AMD cards
    // of 11 GB or more).
    if s.on("anisotropy") {
        set(&mut e, "CLANCY_ANISOTROPY", "16".into());
    }
    if s.on("amd_texture_distance") {
        set(&mut e, "CLANCY_AMD_TEXTURE_DISTANCE", "1".into());
    }
    if !files_written {
        // No title id to find the game's files by: the choices as variables.
        let (file, menu) = menu_choices(s, Some(layer));
        let names = [
            ("language", "CLANCY_LANGUAGE"),
            ("resolution", "CLANCY_RESOLUTION"),
            ("upscaler", "CLANCY_UPSCALER"),
            ("frame_rate", "CLANCY_FRAME_RATE"),
            ("output", "CLANCY_HDR"),
            ("upscaler_sharpening", "CLANCY_SHARPENING"),
            ("exposure", "CLANCY_EXPOSURE"),
            ("frame_generation", "CLANCY_FRAME_GENERATION"),
            ("frame_generator", "CLANCY_FRAME_GENERATOR"),
            ("texture_detail", "CLANCY_TEXTURE_DETAIL"),
            ("first_person", "CLANCY_FIRST_PERSON"),
            ("display_mode", "CLANCY_DISPLAY_MODE"),
            ("prompts", "CLANCY_PROMPTS"),
            ("controls", "CLANCY_CONTROLS"),
            ("ds_triggers", "CLANCY_DS_TRIGGERS"),
            ("perf_overlay", "CLANCY_PERF_OVERLAY"),
        ];
        for (k, v) in file.iter().chain(menu.iter()) {
            if *k == "upscaler_mode" {
                let scale = match v.as_str() {
                    "native" => "1",
                    "quality" => "0.667",
                    "balanced" => "0.58",
                    "performance" => "0.5",
                    "ultra quality" => "0.77",
                    "ultra performance" => "0.333",
                    _ => continue,
                };
                set(&mut e, "CLANCY_UPSCALER_SCALE", scale.into());
                continue;
            }
            if v != "default"
                && let Some((_, name)) = names.iter().find(|(n, _)| n == k)
            {
                set(&mut e, name, v.clone());
            }
        }
    }
    // With the game's files written, the mouse is in controls.ini ([`controls_choices`]).
    if !files_written && s.get("mouse_sens") != "1.0" {
        set(&mut e, "CLANCY_MOUSE_SENS", s.get("mouse_sens").into());
    }
    if !files_written && s.on("invert_y") {
        set(&mut e, "CLANCY_MOUSE_INVERT_Y", "1".into());
    }
    match s.get("audio_lock") {
        "on" => set(&mut e, "CLANCY_AUDIO_LOCK", "1".into()),
        "off" => set(&mut e, "CLANCY_AUDIO_LOCK", "0".into()),
        _ => {}
    }
    // The weather fix is in settings.ini, where F10 changes it too (the variable would win over both).
    // Without the title's id its saves are not known, nor copied before it: off.
    if !files_written {
        set(&mut e, WEATHER_VAR, "0".into());
    }
    // Opacity micromaps: on by default where the card has ray tracing tier 1.2 (the layer checks
    // it and leaves them off below it); the switch turned off asks them off.
    if !s.on("rt_omm") {
        set(&mut e, "CLANCY_RT_OMM", "0".into());
    }
    // A cap between the menu's steps (45, 50, 75...): the variable takes any whole number.
    let rate = frame_rate(s.get("frame_rate"));
    if !RATE_STEPS.contains(&rate) {
        set(&mut e, "CLANCY_FRAME_RATE", rate.to_string());
    }
    // Nintendo and other pads through SDL3 (its own folder, so that it is read only when asked
    // for: with it the DualSense's trigger effects and light bar are not sent).
    if s.on("sdl_pads") && has_sdl(Some(layer)) {
        set(&mut e, "CLANCY_SDL_PATH", bin.join("sdl").display().to_string());
    }
    // An older DLSS upscaler, picked on the Graphics page and fetched: NGX's folder is its own
    // (the newest frame generation is beside it). The convolutional model (3.x) has no preset M:
    // its own default is asked.
    let version = s.get("dlss_version");
    if version != "newest"
        && let Some(dir) = dlss_older_dir(Some(layer), version)
    {
        set(&mut e, "CLANCY_DLSS_PATH", dir.display().to_string());
        if version.starts_with("3.") {
            set(&mut e, "CLANCY_DLSS_PRESET", "0".into());
        }
    }
    // Native keyboard and mouse controls in the game's folder: they answer the keys, so the
    // layer's own keyboard and mouse to controller mapping is off (the pads stay).
    if native_keys_active(s) {
        set(&mut e, "CLANCY_CONTROLS", "pad".into());
    }
    // Frame pacing: on, the layer's own (adaptive, its default since 2.0: nothing to say); off, the
    // frame-rate cap's clock alone.
    if !s.on("frame_pacing") {
        set(&mut e, "CLANCY_PACING", "off".into());
    }
    if s.on("metrics") {
        set(&mut e, "CLANCY_METRICS", layer.home.join("logs").join(format!("metrics-{stamp}.csv")).display().to_string());
    }
    if s.on("pipelines_all") {
        set(&mut e, "CLANCY_PIPELINES_ALL", "1".into());
    }
    // The process above the desktop's other programs, and its presenting thread in Windows'
    // Games task (Advanced). The Games task is the layer's own default (2.0): on, nothing is said;
    // off is said (`0`), else its default would hold.
    if s.on("priority") {
        set(&mut e, "CLANCY_PRIORITY", "above_normal".into());
    }
    if !s.on("mmcss") {
        set(&mut e, "CLANCY_MMCSS", "0".into());
    }
    if s.get("pipeline_wait") != "off" {
        set(&mut e, "CLANCY_PIPELINE_WAIT_MS", s.get("pipeline_wait").into());
    }
    // The most threads that compile shaders (Advanced), in the game and in Prepare shaders alike;
    // 0 leaves the layer's own count.
    if let Some(n) = shader_threads(s.get("shader_threads")) {
        set(&mut e, "CLANCY_SHADER_THREADS", n.to_string());
    }
    // The Mods page's switch: no mod of the mods folders loaded (`clancy.exe`'s `load_mods`).
    if !s.on("mods") {
        set(&mut e, "CLANCY_NO_MODS", "1".into());
    }
    let mut store_owned: Vec<String> = Vec::new();
    if s.on("store_ultimate") {
        store_owned.push(STORE_ID_ULTIMATE_EDITION.to_owned());
    }
    if s.on("store_vice_city") {
        store_owned.push(STORE_ID_VICE_CITY_PACK.to_owned());
    }
    for id in s.get("store_owned").split(',').map(str::trim).filter(|id| !id.is_empty()) {
        if !store_owned.iter().any(|existing| existing == id) {
            store_owned.push(id.to_owned());
        }
    }
    if !store_owned.is_empty() {
        set(&mut e, "CLANCY_OWNED", store_owned.join(","));
    }
    for piece in s.get("extra").split(';') {
        let Some((name, value)) = piece.split_once('=') else { continue };
        let name = name.trim();
        let ok = name.len() > 7
            && name[..7].eq_ignore_ascii_case("CLANCY_")
            && name[7..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if ok {
            set(&mut e, &name.to_ascii_uppercase(), value.trim().to_owned());
        }
    }
    // DLSS INT8 (Mods, experimental): only on an NVIDIA RTX 20 or 30 card whose clancy.exe loads
    // it, with its files checked (the window's `Gate`).
    if let Some(gate) = int8 {
        with_int8(&mut e, crate::dlssint8::variables(s, &crate::dlssint8::folder(layer), gate));
    }
    e
}

/// The DLSS INT8 package's variables put in `e`. With its frame generation `CLANCY_FG_BACKEND` is
/// left out (one of `extra` too): `clancy.exe` then picks Streamline for it, which it goes through.
fn with_int8(e: &mut Vec<(String, String)>, int8: Vec<(String, String)>) {
    if crate::dlssint8::makes_frames(&int8) {
        e.retain(|(n, _)| !n.eq_ignore_ascii_case("CLANCY_FG_BACKEND"));
    }
    for (k, v) in int8 {
        e.retain(|(n, _)| !n.eq_ignore_ascii_case(&k));
        e.push((k, v));
    }
}

/// The shader threads a choice asks for: a number over 0; `0` (automatic) and anything else none.
pub fn shader_threads(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok().filter(|&n| n > 0)
}

/// The environment of the game's start ([`environment`]) for a command `clancy.exe` runs for the
/// launcher (the keys' catalogue and their writes, what it can do): it finds the game's files as
/// the game does (`CLANCY_GAME_DIR`, `CLANCY_DATA_DIR`). What is only for a running game is left
/// out: the metrics file (a command must not start one), the process priority and the Games task.
pub fn helper_environment(s: &Settings, layer: &Layer) -> Vec<(String, String)> {
    const GAME_ONLY: [&str; 3] = ["CLANCY_METRICS", "CLANCY_PRIORITY", "CLANCY_MMCSS"];
    let mut e = environment_for(s, layer, crate::paths::title_id(s.get("game_dir")).is_some(), &crate::paths::stamp_now(), None);
    e.retain(|(k, _)| !GAME_ONLY.iter().any(|g| k.eq_ignore_ascii_case(g)));
    e
}

/// `cmd` with the environment `env`, as the game gets it: the launcher's own `CLANCY_*` variables
/// are not passed on, only those of `env`.
pub fn with_environment(cmd: &mut std::process::Command, env: &[(String, String)]) {
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("CLANCY_") {
            cmd.env_remove(&k);
        }
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
}

/// The game's command line after `clancy.exe`.
pub fn arguments(s: &Settings) -> Vec<String> {
    let mut a = vec![
        "run".to_owned(),
        Path::new(s.get("game_dir").trim()).join(GAME_EXE).display().to_string(),
        "--execute".to_owned(),
        "--console".to_owned(),
        s.get("console").to_owned(),
    ];
    if let Some(mb) = stream_budget(s.get("stream_budget")) {
        a.push("--stream-budget".to_owned());
        a.push(mb.to_string());
    }
    a
}

/// The stream budget a settings value asks for: any number of megabytes from 2000 to 16000 (the
/// picker's 2000, 2500 and 3000, or one typed into the settings file, as 2800 in #129, which was
/// dropped before); `default` and anything else leave the automatic budget. Lower budgets are not
/// passed: they starve the title's scripted prestreams into its own stop (0x80000003 at
/// +0x2279daa, #95, #17 at 1500).
fn stream_budget(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok().filter(|mb| (2000..=16000).contains(mb))
}

/// Writes the game's files (where the title id is known) and starts `clancy.exe` with the
/// environment, its output into `logs\play.log` and `logs\play-out.log`, no console window.
/// Starts the game with the choices `s`. Ok: the game's settings files that could not be
/// written, each with why (none: all were); the game starts with those as they were. `int8`: what
/// the window knows for DLSS INT8 (the card, clancy.exe's word, its files checked).
#[cfg_attr(test, allow(dead_code))]
pub fn start(s: &Settings, layer: &Layer, int8: &crate::dlssint8::Gate) -> anyhow::Result<Vec<String>> {
    launch(s, layer, Run::Play, int8).map(|(unwritten, _)| unwritten)
}

/// What [`launch`] starts.
enum Run<'a> {
    Play,
    /// A preparation of the shaders, its window minimised or not.
    Prepare(bool),
    /// `clancy.exe benchmark` with these arguments of its own: it starts the game as PLAY does, on a
    /// copy of the player's data, and prints its result (stdout piped).
    Bench(&'a [String]),
}

/// The benchmark ([`crate::bench`]): the game's files written and its environment given as for
/// PLAY, `clancy.exe benchmark <bench> -- <PLAY's arguments>`; its stdout piped (the result), its
/// errors to `logs\benchmark.log`.
#[cfg_attr(test, allow(dead_code))]
pub fn benchmark(s: &Settings, layer: &Layer, int8: &crate::dlssint8::Gate, bench: &[String]) -> anyhow::Result<std::process::Child> {
    launch(s, layer, Run::Bench(bench), int8).map(|(_, child)| child)
}

/// Starts the game only to make its shaders (`CLANCY_PRELOAD=1`): it makes every pipeline the
/// list of earlier games names, writes them to the shader cache and leaves before any input, so
/// that the next game is not held compiling them (after a driver update, say). Its output goes
/// to `logs\prepare.log` and `logs\prepare-out.log`, the last game's logs kept. `minimized`: a
/// `clancy.exe` that says its progress ([`crate::caps::PRELOAD_PROGRESS`]) minimises the game's
/// window once it makes pipelines ([`crate::preload::WINDOW_VAR`]); an older one is not told.
#[cfg_attr(test, allow(dead_code))]
pub fn prepare(s: &Settings, layer: &Layer, int8: &crate::dlssint8::Gate, minimized: bool) -> anyhow::Result<std::process::Child> {
    launch(s, layer, Run::Prepare(minimized), int8).map(|(_, child)| child)
}

/// The weather fix off in this run alone, whatever `settings.ini` says.
fn without_weather(env: &mut Vec<(String, String)>) {
    env.retain(|(k, _)| !k.eq_ignore_ascii_case(WEATHER_VAR));
    env.push((WEATHER_VAR.to_owned(), "0".to_owned()));
}

/// The game's environment `env` made a preparation's: `CLANCY_PRELOAD=1`, and the window minimised
/// where asked for (never passed otherwise).
fn preload_environment(env: &mut Vec<(String, String)>, minimized: bool) {
    let (window, value) = crate::preload::WINDOW_VAR;
    env.retain(|(k, _)| k != "CLANCY_PRELOAD" && k != window);
    env.push(("CLANCY_PRELOAD".to_owned(), "1".to_owned()));
    // It plays nothing: nothing of it may reach a save.
    without_weather(env);
    if minimized {
        env.push((window.to_owned(), value.to_owned()));
    }
}

/// The environment of a run about to start, its files written: a game's, or a preparation's
/// (`preparing`: whether its window is minimised).
fn run_environment(s: &Settings, layer: &Layer, preparing: Option<bool>, stamp: &str, int8: &crate::dlssint8::Gate) -> Vec<(String, String)> {
    let mut env = environment_for(s, layer, title_data(s, layer).is_some(), stamp, Some(int8));
    if weather_withheld(s, layer) {
        without_weather(&mut env);
    }
    if let Some(minimized) = preparing {
        preload_environment(&mut env, minimized);
    }
    env
}

/// Whether earlier games left a list of pipelines for [`prepare`] to make.
pub fn has_pipeline_list(s: &Settings, layer: &Layer) -> bool {
    let list = crate::paths::cache_dir(&layer.home, s.get("cache_dir")).join("pipelines").join("created-pipelines.bin");
    std::fs::metadata(list).is_ok_and(|m| m.len() > 0)
}

/// Whether the native keyboard and mouse controls are asked for and set up in the game's folder.
pub fn native_keys_active(s: &Settings) -> bool {
    let game = s.get("game_dir").trim();
    s.on("native_keys") && !game.is_empty() && crate::nativekeys::installed(Path::new(game))
}

#[cfg_attr(test, allow(dead_code))]
fn launch(s: &Settings, layer: &Layer, run: Run, int8: &crate::dlssint8::Gate) -> anyhow::Result<(Vec<String>, std::process::Child)> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut unwritten = Vec::new();
    for d in ["data", "cache", "logs"] {
        std::fs::create_dir_all(layer.home.join(d))?;
    }
    std::fs::create_dir_all(&layer.data)?;
    let id = crate::paths::title_id(s.get("game_dir"));
    if let Some(id) = &id {
        let (file, menu) = menu_choices(s, Some(layer));
        let data = layer.data.join(id);
        // The saves as they are before this start (a save cut short, a script gone wrong).
        if s.on("save_backup")
            && let Err(e) = backup_saves(&data, &layer.home.join("backups"), &crate::paths::stamp_now())
        {
            eprintln!("saves not backed up: {e}");
        }
        let ini = data.join("settings.ini");
        let mut file = file;
        // Ultra only while the switch is on: turned off, [`ultra_off`] put the options back once,
        // so that a level chosen on the Game options page (or in F10) stays.
        if s.on("quality_ultra") {
            file.extend(ultra_values(true, ""));
        }
        // Only what the launcher's pages changed since the last Play (or what the file lacks):
        // a change made in F10 since then stays.
        let menu_ini = data.join("menu_style.ini");
        let kept = data.join(WRITTEN);
        let before = std::fs::read_to_string(&kept).unwrap_or_default();
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        // The mouse as F10 keeps it, in controls.ini (a variable would fix F10's rows).
        let controls_ini = crate::options::controls_path(layer);
        let controls = controls_choices(s);
        // A file that cannot be written (made read-only by hand, #569) does not stop the Play: the
        // game takes it as it is, and its record is left as it was, so the next Play tries again.
        let wrote = [
            ("settings.ini", set_ini_values(&ini, &to_write("settings", &file, &before, &read(&ini)))),
            ("menu_style.ini", set_ini_values(&menu_ini, &to_write("menu", &menu, &before, &read(&menu_ini)))),
            (
                "controls.ini",
                crate::options::set_values(&controls_ini, &to_write("controls", &controls, &before, &crate::options::read_text(&controls_ini))),
            ),
        ];
        let done = [wrote[0].1.is_ok(), wrote[1].1.is_ok(), wrote[2].1.is_ok()];
        let record = written_text(&before, [(&file, done[0]), (&menu, done[1]), (&controls, done[2])]);
        for (name, r) in wrote {
            if let Err(e) = r {
                eprintln!("{name} not written, the game takes it as it is: {e}");
                unwritten.push(format!("{name} ({e})"));
            }
        }
        // Read-only by hand like the others: the next Play compares with the older record.
        if let Err(e) = std::fs::write(&kept, record) {
            eprintln!("{WRITTEN} not written: {e}");
        }
    }
    let preparing = if let Run::Prepare(minimized) = run { Some(minimized) } else { None };
    let env = run_environment(s, layer, preparing, &crate::paths::stamp_now(), int8);
    let logs = layer.home.join("logs");
    let name = match run {
        Run::Play => "play",
        Run::Prepare(_) => "prepare",
        Run::Bench(_) => "benchmark",
    };
    let mut err = std::fs::File::create(logs.join(format!("{name}.log")))?;
    // DLSS INT8 turned on and not passed: the log says why (the card not read yet, another card...).
    if let Some(why) = crate::dlssint8::skipped(s, int8) {
        use std::io::Write;
        let _ = writeln!(err, "launcher: DLSS INT8 is on but not used for this run: {why}");
    }
    let mut cmd = std::process::Command::new(&layer.exe);
    match run {
        // The benchmark's own arguments, then PLAY's after `--` (without its `run`).
        Run::Bench(bench) => {
            cmd.args(bench).arg("--").args(arguments(s).into_iter().skip(1)).stdout(std::process::Stdio::piped());
        }
        _ => {
            cmd.args(arguments(s)).stdout(std::fs::File::create(logs.join(format!("{name}-out.log")))?);
        }
    }
    cmd.current_dir(&layer.home).stderr(err).creation_flags(CREATE_NO_WINDOW);
    // The launcher's own CLANCY_* variables are not passed on: only what it sets.
    with_environment(&mut cmd, &env);
    let child = cmd.spawn()?;
    Ok((unwritten, child))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preparation_asks_for_its_window_minimised_only_where_told() {
        let base = vec![("CLANCY_GAME_DIR".to_owned(), "D:\\g".to_owned()), ("CLANCY_PRELOAD_WINDOW".to_owned(), "hidden".to_owned())];
        let mut env = base.clone();
        preload_environment(&mut env, true);
        assert_eq!(&env[1..], [("CLANCY_PRELOAD".to_owned(), "1".to_owned()), ("CLANCY_WEATHER_FIX".to_owned(), "0".to_owned()), ("CLANCY_PRELOAD_WINDOW".to_owned(), "minimized".to_owned())]);
        let mut env = base;
        preload_environment(&mut env, false);
        assert!(env.iter().any(|(k, v)| k == "CLANCY_PRELOAD" && v == "1"));
        assert!(!env.iter().any(|(k, _)| k == "CLANCY_PRELOAD_WINDOW"), "an older clancy.exe is not told");
    }

    #[test]
    fn the_shader_notice_follows_the_programs_translated_again() {
        let out = "D3D12 runtime: asking Windows for SDK version 616\nkey manifest 0123abcd.3\nprograms 1000\nchanged 1:400 2:10 3:60\n";
        let now = parse_shader_key(out).expect("read");
        assert_eq!(now.version, "manifest 0123abcd.3");
        assert_eq!((now.programs, now.changed.clone()), (1000, vec![(1, 400), (2, 10), (3, 60)]));
        // The first start, and the first after a launcher of the constant (1.7.5 and before).
        assert!(shaders_notice("", &now));
        assert!(shaders_notice("1.7.3", &now));
        // Seen already.
        assert!(!shaders_notice("manifest 0123abcd.3", &now));
        // From epoch 2: 60 of 1,000 changed (a twentieth is 50).
        assert!(shaders_notice("manifest 0123abcd.2", &now));
        // From epoch 2 with only 10 at epoch 3: too few to say.
        let few = ShaderKey { changed: vec![(1, 400), (3, 10)], ..now.clone() };
        assert!(!shaders_notice("manifest 0123abcd.2", &few));
        // Another series: everything again.
        assert!(shaders_notice("manifest ffffffff.3", &few));
        // Keyed on the sources: each other build translates everything again.
        let sources = parse_shader_key("key sources 290cb6fb8c87a80d\n").expect("read");
        assert!(shaders_notice("manifest 0123abcd.3", &sources));
        assert!(!shaders_notice("sources 290cb6fb8c87a80d", &sources));
        // No key line: nothing known.
        assert_eq!(parse_shader_key("D3D12 runtime\n"), None);
    }

    #[test]
    fn fullscreen_with_hdr_in_the_settings_file_is_told_and_nothing_else() {
        let mut s = Settings::default();
        let on = "[picture]\r\nvsync = on\r\nhdr = on\r\n";
        let off = "hdr = off\r\n; hdr = on\r\n";
        s.set("window_mode", "fullscreen");
        assert!(fullscreen_with_hdr(&s, on));
        assert!(!fullscreen_with_hdr(&s, off));
        assert!(!fullscreen_with_hdr(&s, "vsync = on\r\n"));
        assert!(!fullscreen_with_hdr(&s, ""));
        for mode in ["borderless", "windowed"] {
            s.set("window_mode", mode);
            assert!(!fullscreen_with_hdr(&s, on), "{mode}");
        }
    }

    #[test]
    fn a_play_writes_only_what_the_launcher_changed_or_the_file_lacks() {
        let file: Values = vec![("upscaler", "fsr".into()), ("vsync", "off".into()), ("exposure", "default".into())];
        let menu: Values = vec![("prompts", "auto".into())];
        // The first Play: everything.
        assert_eq!(to_write("settings", &file, "", ""), file);
        let before = written_text("", [(&file, true), (&menu, true), (&Vec::new(), true)]);
        // F10 changed vsync since: kept; the launcher changed the upscaler: written.
        let now = "[picture]\r\nupscaler = fsr\r\nvsync = on\r\nexposure = default\r\n";
        let mut next = file.clone();
        next[0].1 = "dlss".into();
        assert_eq!(to_write("settings", &next, &before, now), vec![("upscaler", "dlss".to_owned())]);
        // A line gone from the file: written again.
        assert_eq!(to_write("settings", &file, &before, "vsync = on\r\n"), vec![("upscaler", "fsr".to_owned()), ("exposure", "default".to_owned())]);
        // The menu's file apart from the settings file.
        assert!(to_write("menu", &menu, &before, "prompts = xbox\r\n").is_empty());
        assert_eq!(to_write("menu", &menu, "", "prompts = xbox\r\n"), menu);
    }

    #[test]
    fn what_f10_changed_since_the_last_play_comes_back_to_the_launcher() {
        let file: Values = vec![
            ("upscaler", "fsr".into()),
            ("upscaler_mode", "native".into()),
            ("frame_generation", "off".into()),
            ("vsync", "off".into()),
            ("language", "default".into()),
        ];
        let menu: Values = vec![("prompts", "auto".into()), ("output", "0".into())];
        let before = written_text("", [(&file, true), (&menu, true), (&Vec::new(), true)]);
        let same = "upscaler = fsr\nupscaler_mode = native\nframe_generation = off\nvsync = off\nlanguage = default\n";
        // Nothing changed; and no record: nothing known.
        assert!(f10_changes(&before, same, "prompts = auto\noutput = 0\n", "", true).is_empty());
        assert!(f10_changes("", "vsync = on\n", "", "", true).is_empty());
        // F10 changed these since.
        let settings = "upscaler = dlss\nupscaler_mode = quality\nframe_generation = 2x\nframe_generator = dlss\nvsync = on\nlanguage = pt-BR\n";
        let got = f10_changes(&before, settings, "prompts = playstation\noutput = 1\n", "", true);
        for want in [
            ("vsync", "on"),
            ("language", "pt-BR"),
            ("upscaler", "dlss quality"),
            ("frame_generation", "dlss 2x"),
            ("prompts", "playstation"),
            ("hdr", "on"),
        ] {
            assert!(got.contains(&(want.0, want.1.to_owned())), "{want:?} in {got:?}");
        }
        // No DLSS here: a DLSS choice is not taken.
        let got = f10_changes(&before, settings, "", "", false);
        assert!(!got.iter().any(|(k, _)| *k == "upscaler" || *k == "frame_generation"), "{got:?}");
        // The upscaler off: the game's TAA.
        let got = f10_changes(&before, &same.replace("upscaler = fsr", "upscaler = off"), "", "", true);
        assert_eq!(got, vec![("upscaler", "game taa".to_owned())]);
        // The mouse, from controls.ini.
        let mut s = Settings::default();
        s.set("mouse_sens", "2.0");
        let controls = controls_choices(&s);
        assert_eq!(controls, vec![("sensitivity", "2".to_owned()), ("invert_y", "0".to_owned())]);
        let before = written_text("", [(&file, true), (&menu, true), (&controls, true)]);
        let got = f10_changes(&before, "", "", "; keys\r\nsensitivity = 0.75\r\ninvert_y = 1\r\n", true);
        assert_eq!(got, vec![("mouse_sens", "0.75".to_owned()), ("invert_y", "on".to_owned())]);
    }

    #[test]
    fn a_stream_budget_is_any_number_from_2000_to_16000() {
        assert_eq!(super::stream_budget("2800"), Some(2800));
        assert_eq!(super::stream_budget(" 3000 "), Some(3000));
        assert_eq!(super::stream_budget("2000"), Some(2000));
        assert_eq!(super::stream_budget("1500"), None);
        assert_eq!(super::stream_budget("default"), None);
        assert_eq!(super::stream_budget("20000"), None);
    }
    use std::path::PathBuf;

    fn layer_in(dir: &Path, fsr: bool, dlss: bool) -> Layer {
        let bin = dir.join("bin");
        if fsr {
            std::fs::create_dir_all(bin.join("fsr")).unwrap();
            std::fs::write(bin.join("fsr").join("amd_fidelityfx_loader_dx12.dll"), b"x").unwrap();
        }
        if dlss {
            std::fs::create_dir_all(bin.join("dlss")).unwrap();
            std::fs::write(bin.join("dlss").join("nvngx_dlss.dll"), b"x").unwrap();
        }
        Layer { exe: bin.join("clancy.exe"), bin, replace: None, home: dir.to_path_buf(), data: dir.join("data") }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-play-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn an_older_dlss_is_asked_only_once_it_is_here() {
        let d = scratch("dlss-older");
        let layer = layer_in(&d, false, true);
        let mut s = Settings::default();
        let get = |e: &[(String, String)], k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        // The newest: `bin\dlss`.
        let newest = Some(layer.bin.join("dlss").display().to_string());
        let e = environment(&s, &layer, true, "20260101-000000");
        assert_eq!(get(&e, "CLANCY_DLSS_PATH"), newest);
        // An older one picked but not fetched: still the newest.
        s.set("dlss_version", "3.7.20");
        assert_eq!(get(&environment(&s, &layer, true, "20260101-000000"), "CLANCY_DLSS_PATH"), newest);
        // Fetched: its folder, and NGX's default preset for the convolutional model.
        let dir = layer.bin.join("dlss-3.7.20");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("nvngx_dlss.dll"), b"x").unwrap();
        let e = environment(&s, &layer, true, "20260101-000000");
        assert_eq!(get(&e, "CLANCY_DLSS_PATH"), Some(dir.display().to_string()));
        assert_eq!(get(&e, "CLANCY_DLSS_PRESET").as_deref(), Some("0"));
        // 310.5.3 has preset M: only the folder.
        let dir = layer.bin.join("dlss-310.5.3");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("nvngx_dlss.dll"), b"x").unwrap();
        s.set("dlss_version", "310.5.3");
        let e = environment(&s, &layer, true, "20260101-000000");
        assert_eq!(get(&e, "CLANCY_DLSS_PATH"), Some(dir.display().to_string()));
        assert_eq!(get(&e, "CLANCY_DLSS_PRESET"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_size_off_the_games_list_goes_by_variable_only() {
        assert_eq!(resolution_of("default", "primary"), None);
        assert_eq!(resolution_variable("2560x1440", "primary"), None);
        assert_eq!(resolution_variable("2560x1600", "primary").as_deref(), Some("2560x1600"));
        assert!(system::fits_output(5120, 2160) && !system::fits_output(1024, 768) && !system::fits_output(2561, 1440));
    }

    #[test]
    fn the_ultra_upscaler_modes_keep_the_upscaler_on() {
        for by in ["dlss", "fsr"] {
            for mode in ["native", "ultra quality", "quality", "balanced", "performance", "ultra performance"] {
                assert_eq!(mode_of(&format!("{by} {mode}"), &format!("{by} ")), Some(mode), "{by} {mode}");
            }
        }
        assert_eq!(mode_of("fsr nonsense", "fsr "), None);
    }

    #[test]
    fn ultra_quality_sets_every_option_and_takes_back_only_its_own() {
        let on = ultra_values(true, "");
        assert_eq!(on.len(), ULTRA_KEYS.len());
        assert!(on.iter().all(|(_, v)| v == "ultra"));
        let now = "[untested]\r\ntree_quality = ultra\r\nwater_quality = high\r\nmirror_quality = default\r\n";
        assert_eq!(ultra_values(false, now), vec![("tree_quality", "default".to_owned())]);
        assert!(ultra_values(false, "").is_empty());
    }

    #[test]
    fn saves_are_imported_whole_after_the_ones_here_are_backed_up() {
        let d = std::env::temp_dir().join(format!("clancy-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let write = |p: PathBuf, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        // Another install, and the saves here (a container's newer version than the import's).
        let other = d.join("other");
        write(other.join("data").join("7952987A").join("saves").join("c").join("v1").join("0"), "theirs");
        write(other.join("data").join("7952987A").join("storage").join("s"), "their storage");
        let data = d.join("home").join("data").join("7952987A");
        write(data.join("saves").join("c").join("v2").join("0"), "ours");
        write(data.join("storage").join("s"), "our storage");
        write(data.join("settings.ini"), "kept");
        // Found from the install, its data folder, the title's folder and its saves folder.
        let from = other.join("data").join("7952987A");
        for picked in [other.clone(), other.join("data"), from.clone(), from.join("saves")] {
            assert_eq!(saves_source(&picked, "7952987A").as_deref(), Some(from.as_path()), "{picked:?}");
        }
        assert_eq!(saves_source(&d, "7952987A"), None);
        let backups = d.join("home").join("backups");
        let kept = replace_saves(&from, &data, &backups, "1").unwrap().unwrap();
        // The import whole: our newer version gone, theirs alone; the settings untouched.
        assert!(!data.join("saves").join("c").join("v2").exists());
        assert_eq!(std::fs::read_to_string(data.join("saves").join("c").join("v1").join("0")).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(data.join("storage").join("s")).unwrap(), "their storage");
        assert_eq!(std::fs::read_to_string(data.join("settings.ini")).unwrap(), "kept");
        assert!(!data.join("saves.import").exists());
        // Ours backed up, and found again there to go back to.
        assert_eq!(std::fs::read_to_string(kept.join("saves").join("c").join("v2").join("0")).unwrap(), "ours");
        assert_eq!(saves_source(&kept, "7952987A").as_deref(), Some(kept.as_path()));
        replace_saves(&kept, &data, &backups, "2").unwrap();
        assert_eq!(std::fs::read_to_string(data.join("saves").join("c").join("v2").join("0")).unwrap(), "ours");
        assert!(!data.join("saves").join("c").join("v1").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn saves_are_backed_up_and_only_the_newest_five_kept() {
        let d = scratch("backup");
        let data = d.join("data");
        std::fs::create_dir_all(data.join("saves").join("a")).unwrap();
        std::fs::write(data.join("saves").join("a").join("x.bin"), b"save").unwrap();
        let backups = d.join("backups");
        assert_eq!(backup_saves(&d.join("none"), &backups, "0").unwrap(), None);
        for i in 0..7 {
            let to = backup_saves(&data, &backups, &format!("2026121{i}")).unwrap().unwrap();
            assert_eq!(std::fs::read(to.join("saves").join("a").join("x.bin")).unwrap(), b"save");
        }
        let left: Vec<_> = std::fs::read_dir(&backups).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), 5);
        assert!(!left.contains(&"saves-20261210".to_owned()) && left.contains(&"saves-20261216".to_owned()));
    }

    #[test]
    fn the_saves_of_before_the_weather_fix_are_no_rotations() {
        let d = scratch("weather-backup");
        let (data, backups) = (d.join("data"), d.join("backups"));
        assert_eq!(backup_before_weather(&data, &backups, "1").unwrap(), None);
        std::fs::create_dir_all(data.join("saves")).unwrap();
        std::fs::write(data.join("saves").join("x.bin"), b"winter").unwrap();
        let to = backup_before_weather(&data, &backups, "1").unwrap().unwrap();
        for i in 0..7 {
            backup_saves(&data, &backups, &format!("2026121{i}")).unwrap();
        }
        assert_eq!(std::fs::read(to.join("saves").join("x.bin")).unwrap(), b"winter");
        // Import takes it back as it takes a backup.
        assert_eq!(saves_source(&to, "7952987A"), Some(to));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn native_upscaling_as_series_s_is_quality() {
        // 1.9: native as Series S, made quality only after it stopped the game at boot.
        assert_eq!(upscaler_for_console("dlss native", true, false), "dlss native");
        assert_eq!(upscaler_for_console("fsr native", true, true), "fsr quality");
        assert_eq!(upscaler_for_console("dlss native", true, true), "dlss quality");
        assert_eq!(upscaler_for_console("fsr native", false, true), "fsr native");
        assert_eq!(upscaler_for_console("dlss balanced", true, true), "dlss balanced");
        assert_eq!(upscaler_for_console("game taa", true, true), "game taa");
    }

    #[test]
    fn a_frame_rate_between_the_menu_steps_is_a_variable() {
        assert_eq!(frame_rate("45"), 45);
        assert_eq!(frame_rate(" 60 "), 60);
        assert_eq!(frame_rate("15"), 15);
        assert_eq!(frame_rate("14"), DEFAULT_RATE);
        assert_eq!(frame_rate("241"), DEFAULT_RATE);
        assert_eq!(frame_rate("x"), DEFAULT_RATE);
        assert_eq!((frame_rate("default"), chosen_rate("default"), chosen_rate("30")), (30, None, Some(30)));
        let mut s = Settings::default();
        // A new folder: 30 (2.0), written as 30; a `default` from elsewhere is 30 as well.
        assert_eq!(s.get("frame_rate"), "30");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "30".to_owned())));
        s.set("frame_rate", "default");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "30".to_owned())));
        // A cap the player chose stays as chosen.
        s.set("frame_rate", "120");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "120".to_owned())));
        s.set("frame_rate", "45");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "default".to_owned())));
        s.set("frame_rate", "40");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "40".to_owned())));
    }

    #[test]
    fn exposure_goes_to_the_nearest_menu_step() {
        assert_eq!(exposure("0"), "default");
        assert_eq!(exposure("0.1"), "default");
        assert_eq!(exposure("0.3"), "+0.25");
        assert_eq!(exposure("1.2"), "+1.0");
        assert_eq!(exposure("-2.0"), "-2.0");
        assert_eq!(exposure("0.6"), "+0.5");
    }

    #[test]
    fn dlss_on_another_card_is_the_same_fsr_mode_unless_optiscaler_answers() {
        let d = scratch("dlss-amd");
        let layer = layer_in(&d, true, true);
        let mut s = Settings::default();
        s.set("upscaler", "dlss performance");
        let chosen = |nvidia: bool| {
            let (file, _) = menu_choices_on(&s, Some(&layer), nvidia);
            let get = |k: &str| file.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap_or_default();
            (get("upscaler"), get("upscaler_mode"))
        };
        assert_eq!(chosen(true), ("dlss".to_owned(), "performance".to_owned()));
        assert_eq!(chosen(false), ("fsr".to_owned(), "performance".to_owned()));
        std::fs::write(layer.bin.join("dxgi.dll"), b"optiscaler").unwrap();
        assert_eq!(chosen(false), ("dlss".to_owned(), "performance".to_owned()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn fsr_chosen_on_an_nvidia_card_runs_as_dlss_or_the_games_own() {
        let d = scratch("fsr-on-nvidia");
        let mut s = Settings::default();
        s.set("upscaler", "fsr balanced");
        s.set("frame_generation", "fsr 2x");
        let get = |file: &Values, k: &str| file.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        // An RTX with DLSS: the same mode by DLSS, FSR's frame generation off.
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&d, true, true)), true);
        assert_eq!((get(&file, "upscaler"), get(&file, "upscaler_mode")), (Some("dlss".into()), Some("balanced".into())));
        assert_eq!(get(&file, "frame_generation"), Some("off".into()));
        assert_eq!(get(&file, "frame_generator"), None);
        // Without DLSS (a GTX): the game's own.
        let gtx = scratch("fsr-on-gtx");
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&gtx, true, false)), true);
        assert_eq!(get(&file, "upscaler"), Some("off".into()));
        // Another card: FSR as chosen, its frame generation too.
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&gtx, true, false)), false);
        assert_eq!((get(&file, "upscaler"), get(&file, "frame_generator")), (Some("fsr".into()), Some("fsr".into())));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&gtx);
    }

    #[test]
    fn dlss_without_its_dll_is_the_same_fsr_mode_on_another_card_the_games_own_on_nvidia() {
        let d = scratch("dlss");
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        s.set("frame_generation", "mvfg 3x");
        // Another maker's card now (the card changed): the same mode by FSR.
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&d, true, false)), false);
        let get = |k: &str| file.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("upscaler"), Some("fsr"));
        assert_eq!(get("upscaler_mode"), Some("quality"));
        assert_eq!(get("frame_generator"), Some("mvfg"));
        assert_eq!(get("frame_generation"), Some("3x"));
        // An NVIDIA card without DLSS fetched: the game's own, never FSR.
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&d, true, false)), true);
        assert!(file.contains(&("upscaler", "off".into())), "{file:?}");
        assert!(file.contains(&("frame_generation", "off".into())));
        let d2 = scratch("nofsr");
        let (file, menu) = menu_choices_on(&s, Some(&layer_in(&d2, false, false)), true);
        assert!(file.contains(&("upscaler", "off".into())));
        assert!(file.contains(&("frame_generation", "off".into())));
        assert!(menu.contains(&("display_mode", "borderless".into())));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }

    #[test]
    fn ini_values_replace_the_last_line_of_a_key_and_keep_the_rest() {
        let d = scratch("ini");
        let p = d.join("x").join("settings.ini");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "keep = 1\nResolution = a\nresolution = b\n").unwrap();
        set_ini_values(&p, &vec![("resolution", "2560x1440".into()), ("hdr", "1".into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert_eq!(t, "keep = 1\r\nResolution = a\r\nresolution = 2560x1440\r\nhdr = 1\r\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_read_only_ini_that_would_not_change_is_not_written() {
        let d = scratch("readonly");
        let p = d.join("settings.ini");
        std::fs::write(&p, "pom_quality = ultra\r\nvsync = 1\r\n").unwrap();
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&p, perm.clone()).unwrap();
        // Nothing to write, or the same values: no write, so no error.
        assert!(set_ini_values(&p, &Vec::new()).is_ok());
        assert!(set_ini_values(&p, &vec![("vsync", "1".into())]).is_ok());
        assert!(crate::options::set_values(&p, &[("vsync", "1".into())]).is_ok());
        // A change: the write is refused, and the file is as it was.
        assert!(set_ini_values(&p, &vec![("vsync", "0".into())]).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "pom_quality = ultra\r\nvsync = 1\r\n");
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&p, perm).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn intels_upscaler_is_written_once_its_library_is_here_else_the_cards_own() {
        let d = scratch("xess-sr");
        let mut s = Settings::default();
        s.set("upscaler", "xess balanced");
        let get = |v: &Values, k: &str| v.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        // Not here: the card maker's own in the same mode, never another maker's: DLSS on an
        // NVIDIA card where it answers, else the game's own (a GTX); FSR on any other card. No
        // folder asked of the layer.
        let layer = layer_in(&d, true, true);
        let (file, _) = menu_choices_on(&s, Some(&layer), true);
        assert_eq!((get(&file, "upscaler"), get(&file, "upscaler_mode")), (Some("dlss".into()), Some("balanced".into())));
        let (file, _) = menu_choices_on(&s, Some(&layer), false);
        assert_eq!((get(&file, "upscaler"), get(&file, "upscaler_mode")), (Some("fsr".into()), Some("balanced".into())));
        let gtx = scratch("xess-sr-gtx");
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&gtx, true, false)), true);
        assert_eq!((get(&file, "upscaler"), get(&file, "upscaler_mode")), (Some("off".into()), None));
        let _ = std::fs::remove_dir_all(&gtx);
        let e = environment(&s, &layer, true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_XESS_PATH"));
        // Here: XeSS in the file on any card, with its sharpening and frame generation, and its folder.
        let xess = d.join("bin").join("xess");
        std::fs::create_dir_all(&xess).unwrap();
        std::fs::write(xess.join("libxess.dll"), b"x").unwrap();
        for nvidia in [true, false] {
            let (file, _) = menu_choices_on(&s, Some(&layer), nvidia);
            assert_eq!((get(&file, "upscaler"), get(&file, "upscaler_mode")), (Some("xess".into()), Some("balanced".into())));
            assert!(get(&file, "upscaler_sharpening").is_some() && get(&file, "frame_generation").is_some());
        }
        let e = environment(&s, &layer, true, "20260101-000000");
        let var = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(var("CLANCY_XESS_PATH"), Some(xess.display().to_string()));
        assert_eq!(var("CLANCY_XESS_FG"), None);
        // No title id to write the file by: the choice goes by variable.
        let e = environment(&s, &layer, false, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "CLANCY_UPSCALER" && v == "xess"), "{e:?}");
        // The report names it, with the version the log says.
        let log = "INFO clancy_gpu::xess: XeSS: a context made version=\"2.0.2\" quality=\"balanced\" render=1488x840 takes=1x1 to 2x2 output=2560x1440 flags=0x2\n";
        assert_eq!(stack_of(&s, Some(&layer), false, log).upscaler, "XeSS 2.0.2 balanced");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_older_dlss_frame_generation_becomes_the_card_makers_own() {
        let d = scratch("dlss-fg-amd");
        let mut s = Settings::default();
        s.set("upscaler", "fsr quality");
        s.set("frame_generation", "dlss 3x");
        let get = |v: &Values, k: &str| v.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        let fg = |file: &Values| (get(file, "frame_generator"), get(file, "frame_generation"));
        // Another maker's card with FSR: FSR's, never DLSS's.
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&d, true, true)), false);
        assert_eq!(fg(&file), (Some("fsr".into()), Some("2x".into())));
        // An NVIDIA card where DLSS does not answer (not fetched): off, never FSR's.
        let gtx = scratch("dlss-fg-gtx");
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&gtx, true, false)), true);
        assert_eq!(fg(&file), (None, Some("off".into())));
        // Where it answers: as chosen.
        s.set("upscaler", "dlss quality");
        let (file, _) = menu_choices_on(&s, Some(&layer_in(&d, true, true)), true);
        assert_eq!(fg(&file), (Some("dlss".into()), Some("3x".into())));
        let _ = std::fs::remove_dir_all(&gtx);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn xess_picked_in_the_f10_menu_comes_back_to_the_launcher() {
        let file: Values = vec![("upscaler", "fsr".into()), ("upscaler_mode", "quality".into())];
        let before = written_text("", [(&file, true), (&Vec::new(), true), (&Vec::new(), true)]);
        let changes = f10_changes(&before, "upscaler = xess\nupscaler_mode = performance\n", "", "", false);
        assert!(changes.contains(&("upscaler", "xess performance".to_owned())), "{changes:?}");
    }

    #[test]
    fn intel_frame_generation_is_written_to_the_file_once_got() {
        let d = scratch("xess");
        let mut s = Settings::default();
        s.set("upscaler", "fsr quality");
        s.set("frame_generation", "xess 3x");
        let get = |v: &Values, k: &str| v.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        // Not got: off in the file, nothing asked of the layer.
        let layer = layer_in(&d, true, false);
        let (file, _) = menu_choices_on(&s, Some(&layer), false);
        assert_eq!((get(&file, "frame_generation"), get(&file, "frame_generator")), (Some("off".into()), None));
        let e = environment(&s, &layer, true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_XESS_FG" || n == "CLANCY_XESS_PATH"));
        // Got: the file's generator and its 3x (two frames made to each of the title's), its folder,
        // and never the variable that would hold F10.
        let xess = d.join("bin").join("xess");
        std::fs::create_dir_all(&xess).unwrap();
        std::fs::write(xess.join("libxess_fg.dll"), b"x").unwrap();
        std::fs::write(xess.join("libxell.dll"), b"x").unwrap();
        let (file, _) = menu_choices_on(&s, Some(&layer), false);
        assert_eq!((get(&file, "frame_generator"), get(&file, "frame_generation")), (Some("xess".into()), Some("3x".into())));
        let e = environment(&s, &layer, true, "20260101-000000");
        let var = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(var("CLANCY_XESS_FG"), None);
        assert_eq!(var("CLANCY_XESS_PATH"), Some(xess.display().to_string().as_str()));
        // F10's XeSS comes back to the launcher.
        let before = written_text("", [(&vec![("frame_generator", "fsr".to_owned()), ("frame_generation", "2x".to_owned())], true), (&Vec::new(), true), (&Vec::new(), true)]);
        let back = f10_changes(&before, "frame_generator = xess\nframe_generation = 4x\n", "", "", false);
        assert!(back.contains(&("frame_generation", "xess 4x".to_owned())), "{back:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_report_names_the_upscaler_and_the_frame_generation_a_game_ran_with() {
        let d = scratch("stack");
        let layer = layer_in(&d, true, true);
        let mut s = Settings::default();
        // FSR, no frame generation; the version the log of the last run says.
        s.set("upscaler", "fsr quality");
        let log = "FSR: the title's upscaler context made flags=0x29 headers=\"4.1.1\" runs=\"4.1.2\"\n";
        let stack = stack_of(&s, Some(&layer), false, log);
        assert_eq!((stack.upscaler.as_str(), stack.frame_generation.as_str()), ("FSR 4.1.2 quality", "off"));
        // Without the log, FSR's version is what the choice says, or none.
        assert_eq!(stack_of(&s, Some(&layer), false, "").upscaler, "FSR quality");
        s.set("fsr_version", "3.1");
        assert_eq!(stack_of(&s, Some(&layer), false, "").upscaler, "FSR 3.1 quality");
        // Intel's frame generation: asked for and got, with its version; not got, off.
        s.set("frame_generation", "xess 2x");
        assert_eq!(stack_of(&s, Some(&layer), false, "").frame_generation, "off");
        let xess = layer.bin.join("xess");
        std::fs::create_dir_all(&xess).unwrap();
        std::fs::write(xess.join("libxess_fg.dll"), b"x").unwrap();
        std::fs::write(xess.join("libxell.dll"), b"x").unwrap();
        let log = "XeSS frame generation: its swap chain presents version=\"1.3.1\" asked=2 most=2 multiplier=2\n";
        assert_eq!(stack_of(&s, Some(&layer), false, log).frame_generation, "XeSS 2x (1.3.1)");
        assert_eq!(stack_of(&s, Some(&layer), false, "").frame_generation, "XeSS 2x");
        // 4x asked for and 2x got: what ran; then changed from the menu.
        s.set("frame_generation", "xess 4x");
        assert_eq!(stack_of(&s, Some(&layer), false, log).frame_generation, "XeSS 2x (1.3.1)");
        let menu = format!("{log}XeSS frame generation: another multiplier from the menu from=2 multiplier=3 asked=3\n");
        assert_eq!(stack_of(&s, Some(&layer), false, &menu).frame_generation, "XeSS 3x (1.3.1)");
        // DLSS and its frame generation on an NVIDIA card; with no DLSS to answer, FSR (and its generator).
        s.set("upscaler", "dlss balanced");
        s.set("frame_generation", "mvfg 3x");
        let stack = stack_of(&s, Some(&layer), true, "");
        assert_eq!((stack.upscaler.as_str(), stack.frame_generation.as_str()), (format!("DLSS {} balanced", crate::deps::DLSS_VERSION).as_str(), "MVFG 3x"));
        assert_eq!(stack_of(&s, Some(&layer), false, "").upscaler, "FSR 3.1 balanced");
        s.set("frame_generation", "fsr 2x");
        let log = "FSR frame generation: context made picture=1920x1080 version=3.1.6 card_memory_mb=95\n";
        assert_eq!(stack_of(&s, Some(&layer), false, log).frame_generation, "FSR 2x (3.1.6)");
        // The game's own upscaler: off, and no frame generation with it.
        s.set("upscaler", "game taa");
        let stack = stack_of(&s, Some(&layer), false, log);
        assert_eq!((stack.upscaler.as_str(), stack.frame_generation.as_str()), ("off (the game's own)", "off"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The weather fix is a choice of settings.ini, F10's change of it kept and taken back; the variable
    /// is only for the runs that go without it.
    #[test]
    fn the_weather_fix_is_one_choice_with_f10() {
        let d = scratch("weather");
        let layer = layer_in(&d, false, false);
        let mut s = Settings::default();
        let var = |e: &[(String, String)]| e.iter().find(|(n, _)| n == "CLANCY_WEATHER_FIX").map(|(_, v)| v.clone());
        for choice in ["on", "off"] {
            s.set("weather_fix", choice);
            let (file, _) = menu_choices(&s, Some(&layer));
            assert!(file.contains(&("weather_fix", choice.to_owned())));
            assert_eq!(var(&environment(&s, &layer, true, "1")), None, "settings.ini says it");
            assert_eq!(var(&environment(&s, &layer, false, "1")).as_deref(), Some("0"), "no id: its saves are not known");
        }
        let mut env = vec![("CLANCY_WEATHER_FIX".to_owned(), "1".to_owned())];
        preload_environment(&mut env, false);
        assert_eq!(var(&env).as_deref(), Some("0"), "a preparation never has it");
        // Written on; F10 turned it off: not written again, and the launcher takes it.
        let before = "settings.weather_fix = on\n";
        let on: Values = vec![("weather_fix", "on".to_owned())];
        assert!(to_write("settings", &on, before, "weather_fix = off\n").is_empty());
        assert_eq!(f10_changes(before, "weather_fix = off\n", "", "", false), [("weather_fix", "off".to_owned())]);
        // The game's own (`default`) is off since 2.0: taken as off.
        assert_eq!(f10_changes("settings.weather_fix = off\n", "weather_fix = default\n", "", "", false), [("weather_fix", "off".to_owned())]);
        assert_eq!(f10_changes("settings.weather_fix = on\n", "weather_fix = default\n", "", "", false), [("weather_fix", "off".to_owned())]);
        assert!(f10_changes(before, "weather_fix = on\n", "", "", false).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn weather_file_on(data: &Path) -> bool {
        let text = std::fs::read_to_string(data.join("settings.ini")).unwrap_or_default();
        matches!(crate::options::value_in(&text, "weather_fix").as_deref(), Some("on" | "1"))
    }

    /// Every way settings.ini can be when a game starts: with the weather fix on in it, the game is told
    /// off unless the saves were copied and that is the player's choice; not said, or `default`, is the
    /// game's own, off (2.0), and nothing is said to it.
    #[test]
    fn no_game_has_the_weather_fix_without_a_copy_of_the_saves() {
        let d = scratch("weather-env");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        let layer = layer_in(&d, false, false);
        let data = layer.data.join("7952987A");
        std::fs::create_dir_all(&data).unwrap();
        let mut s = Settings::default();
        s.set("game_dir", game.display().to_string());
        let gate = crate::dlssint8::Gate::default();
        let var = |s: &Settings, preparing| run_environment(s, &layer, preparing, "1", &gate).into_iter().filter(|(n, _)| n == "CLANCY_WEATHER_FIX").map(|(_, v)| v).collect::<Vec<_>>();
        assert_eq!(var(&s, None), ["0"], "no title id");
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        // The page's choice, the file as the game will read it, the copy made: told off or not.
        for (page, file, copied, off) in [
            ("on", "weather_fix = on\n", false, true),
            ("on", "weather_fix = on\n", true, false),
            // F10's off stays.
            ("on", "weather_fix = off\n", true, false),
            ("on", "weather_fix = off\n", false, false),
            ("off", "weather_fix = off\n", false, false),
            // The page's off that could not be written: read-only, with the line on.
            ("off", "weather_fix = on\n", true, true),
            // The game's own (default or not said): off since 2.0, nothing to say.
            ("off", "weather_fix = default\n", true, false),
            ("off", "", true, false),
            ("off", "", false, false),
        ] {
            s.set("weather_fix", page);
            std::fs::write(data.join("settings.ini"), file).unwrap();
            // What the launcher last wrote: on, before the page's choice of now.
            std::fs::write(data.join(WRITTEN), "settings.weather_fix = on\n").unwrap();
            record_weather(&data, SAVES_KEPT, if copied { "none" } else { "" }).unwrap();
            let want: &[&str] = if off { &["0"] } else { &[] };
            assert_eq!(var(&s, None), want, "{page}, {file:?}, copied {copied}");
            assert_eq!(var(&s, Some(false)), ["0"], "a preparation never has it");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The record keeps the lines of a file that could not be written, and takes those of the others.
    #[test]
    fn the_record_is_of_the_files_written() {
        let one = |k: &'static str, v: &str| -> Values { vec![(k, v.to_owned())] };
        let before = "settings.vsync = on\nmenu.prompts = auto\ncontrols.invert_y = 0\n";
        let text = written_text(before, [(&one("vsync", "off"), true), (&one("prompts", "xbox"), false), (&one("invert_y", "1"), true)]);
        let at = |k: &str| crate::options::value_in(&text, k);
        assert_eq!((at("settings.vsync").as_deref(), at("menu.prompts").as_deref(), at("controls.invert_y").as_deref()), (Some("off"), Some("auto"), Some("1")));
    }

    /// The old Light profile's three distances, all of them, go back to the game's own once; any other
    /// mix stays, and a version said does nothing.
    #[test]
    fn the_store_content_is_on_by_default_and_turned_on_once_for_older_settings() {
        let d = scratch("storeon");
        let ini = d.join("launcher.ini");
        // New settings: on, nothing to do.
        let fresh = Settings::default();
        assert!(fresh.on("store_ultimate") && fresh.on("store_vice_city") && fresh.get("store_version") == crate::settings::STORE_VERSION);
        // Saved before 2.0, both off: turned on once, and saved.
        let mut old = Settings::parse("store_ultimate = off\r\nstore_vice_city = off\r\n");
        assert_eq!(old.get("store_version"), "");
        store_on_once(&mut old, &ini);
        assert!(old.on("store_ultimate") && old.on("store_vice_city"));
        assert_eq!(Settings::load(&ini).get("store_version"), crate::settings::STORE_VERSION);
        // Turned off after that: stays off.
        let mut later = Settings::parse(&format!("store_ultimate = off\r\nstore_version = {}\r\n", crate::settings::STORE_VERSION));
        store_on_once(&mut later, &ini);
        assert!(!later.on("store_ultimate"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_old_light_distances_go_back_once() {
        let d = scratch("distances");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        let layer = layer_in(&d, false, false);
        let data = layer.data.join("7952987A");
        std::fs::create_dir_all(&data).unwrap();
        let ini = d.join("launcher.ini");
        let file = data.join("settings.ini");
        let old = || Settings::parse(&format!("game_dir = {}\r\n", game.display()));
        let at = |k: &str| crate::options::value_in(&crate::options::read_text(&file), k);
        for (text, back) in [
            ("object_detail_distance = 0.75\ngrass_lod = 0.50\ntexture_distance_all = 0.75\nvsync = on\n", true),
            ("object_detail_distance = 0.75\ngrass_lod = 1\ntexture_distance_all = 0.75\n", false),
            ("object_detail_distance = 1.5\ngrass_lod = 0.5\ntexture_distance_all = 0.75\n", false),
            ("grass_lod = 0.5\n", false),
        ] {
            std::fs::write(&file, text).unwrap();
            let mut s = old();
            assert!(s.get("distances_version").is_empty());
            distances_back_once(&mut s, Some(&layer), &ini);
            assert_eq!(s.get("distances_version"), crate::settings::DISTANCES_VERSION);
            assert_eq!(at("object_detail_distance").as_deref() == Some("default"), back, "{text}");
            assert_eq!(at("grass_lod").as_deref() == Some("default"), back, "{text}");
            if back {
                assert_eq!(at("vsync").as_deref(), Some("on"));
                assert!(std::fs::read_to_string(d.join("logs").join("launcher.log")).unwrap().contains("Light"));
            }
            // Once: the same file again is left alone.
            std::fs::write(&file, "object_detail_distance = 0.75\ngrass_lod = 0.5\ntexture_distance_all = 0.75\n").unwrap();
            distances_back_once(&mut s, Some(&layer), &ini);
            assert_eq!(at("grass_lod").as_deref(), Some("0.5"));
        }
        // The title's data not found yet: nothing kept, looked at again at the next start.
        let mut s = Settings::parse("game_dir = D:\\nowhere\r\n");
        distances_back_once(&mut s, Some(&layer), &ini);
        assert!(s.get("distances_version").is_empty());
        let mut s = old();
        distances_back_once(&mut s, None, &ini);
        assert!(s.get("distances_version").is_empty());
        // A new install has the version: nothing done.
        assert_eq!(Settings::default().get("distances_version"), crate::settings::DISTANCES_VERSION);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Motion blur put back once where the launcher may have turned it off (the suggestion seen, or
    /// the PS5 Pro profile still as it wrote it); a player's own off stays; the data not found, again later.
    /// Frame pacing on (the default): the layer's own (adaptive), nothing said; off: the cap's clock
    /// alone. Never the even pacing, which holds no frame where the game polls.
    #[test]
    fn frame_pacing_on_is_the_layers_own_and_off_is_the_clock_alone() {
        let d = scratch("pacing");
        let layer = layer_in(&d, false, false);
        let mut s = Settings::default();
        assert!(s.on("frame_pacing"));
        let var = |s: &Settings, k: &str| environment(s, &layer, true, "20260101-000000").into_iter().find(|(n, _)| n == k).map(|(_, v)| v);
        assert_eq!(var(&s, "CLANCY_PACING"), None);
        assert_eq!(var(&s, "CLANCY_EVEN_PACING"), None);
        s.set("frame_pacing", "off");
        assert_eq!(var(&s, "CLANCY_PACING").as_deref(), Some("off"));
        assert_eq!(var(&s, "CLANCY_EVEN_PACING"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cap_of_60_from_before_the_default_of_30_goes_back_once() {
        let d = scratch("rate-back");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        let layer = layer_in(&d, false, false);
        let data = layer.data.join("7952987A");
        std::fs::create_dir_all(&data).unwrap();
        let ini = d.join("launcher.ini");
        let log = || std::fs::read_to_string(d.join("logs").join("launcher.log")).unwrap_or_default();
        for (rate, written, file, back) in [
            // 60, the old default (or a 60 chosen: not told apart), the file as the launcher wrote it: back.
            ("60", "settings.frame_rate = 60\n", "frame_rate = 60\n", true),
            // Never played: back.
            ("60", "", "", true),
            // F10 changed the cap since the last Play: the player's, it stays.
            ("60", "settings.frame_rate = 60\n", "frame_rate = 40\n", false),
            // Any other cap is the player's: it stays.
            ("30", "settings.frame_rate = 30\n", "frame_rate = 30\n", false),
            ("45", "", "", false),
            ("120", "settings.frame_rate = 120\n", "frame_rate = 120\n", false),
        ] {
            let _ = std::fs::remove_file(d.join("logs").join("launcher.log"));
            std::fs::write(data.join(WRITTEN), written).unwrap();
            std::fs::write(data.join("settings.ini"), file).unwrap();
            let mut s = Settings::parse(&format!("game_dir = {}\r\nframe_rate = {rate}\r\n", game.display()));
            assert!(s.get("rate_version").is_empty());
            assert_eq!(rate_back_once(&mut s, Some(&layer), &ini), back, "{rate} {file}");
            assert_eq!(s.get("frame_rate"), if back { "30" } else { rate }, "{rate} {file}");
            assert_eq!(s.get("rate_version"), crate::settings::RATE_VERSION);
            assert_eq!(log().contains("frame rate cap of 60"), back);
            assert_eq!(Settings::load(&ini).get("frame_rate"), s.get("frame_rate"), "saved");
            // Once: a 60 chosen after it stays.
            s.set("frame_rate", "60");
            assert!(!rate_back_once(&mut s, Some(&layer), &ini));
            assert_eq!(s.get("frame_rate"), "60");
        }
        // Without clancy.exe: nothing kept, looked at again at the next start.
        let mut s = Settings::parse("frame_rate = 60\r\n");
        assert!(!rate_back_once(&mut s, None, &ini));
        assert_eq!((s.get("frame_rate"), s.get("rate_version")), ("60", ""));
        // No title id yet (no game folder): the launcher's own 60 goes back all the same.
        assert!(rate_back_once(&mut s, Some(&layer), &ini));
        assert_eq!(s.get("frame_rate"), "30");
        // A new install: 30, and the version.
        let new = Settings::default();
        assert_eq!((new.get("frame_rate"), new.get("rate_version")), ("30", crate::settings::RATE_VERSION));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn motion_blur_the_launcher_turned_off_goes_back_once() {
        let d = scratch("effects-back");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        let layer = layer_in(&d, false, false);
        let data = layer.data.join("7952987A");
        std::fs::create_dir_all(&data).unwrap();
        let ini = d.join("launcher.ini");
        let file = data.join("settings.ini");
        let at = |k: &str| crate::options::value_in(&crate::options::read_text(&file), k);
        let ps5: String = crate::system::PS5_PRO.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        for (reco, text, back) in [
            // The suggestion seen: its off goes back.
            ("7", "motion_blur = off\nvsync = on\n".to_owned(), true),
            // Never seen, but the PS5 Pro profile's options all as it wrote them: back.
            ("", format!("motion_blur = off\n{ps5}"), true),
            // Neither: the player's own off stays.
            ("", "motion_blur = off\nvsync = on\n".to_owned(), false),
            // A suggestion of before 7 (1.9.6) never turned it off: the player's, it stays.
            ("6", "motion_blur = off\nvsync = on\n".to_owned(), false),
            // 8 (a card under 10 GB, 2.0): the launcher's.
            ("8", "motion_blur = off\n".to_owned(), true),
            // On, or the game's own: nothing to do.
            ("7", "motion_blur = on\n".to_owned(), false),
        ] {
            std::fs::write(&file, &text).unwrap();
            let mut s = Settings::parse(&format!("game_dir = {}\r\nreco_version = {reco}\r\n", game.display()));
            assert!(s.get("effects_version").is_empty());
            effects_back_once(&mut s, Some(&layer), &ini);
            assert_eq!(s.get("effects_version"), crate::settings::EFFECTS_VERSION);
            assert_eq!(at("motion_blur").as_deref() == Some("default"), back, "{reco} {text}");
            if back {
                assert!(std::fs::read_to_string(d.join("logs").join("launcher.log")).unwrap().contains("motion blur"));
            }
            // Once: the same file again is left alone.
            std::fs::write(&file, "motion_blur = off\n").unwrap();
            effects_back_once(&mut s, Some(&layer), &ini);
            assert_eq!(at("motion_blur").as_deref(), Some("off"));
        }
        // The title's data not found yet: nothing kept, looked at again at the next start.
        let mut s = Settings::parse("game_dir = D:\\nowhere\r\nreco_version = 7\r\n");
        effects_back_once(&mut s, Some(&layer), &ini);
        assert!(s.get("effects_version").is_empty());
        // A new install has the version: nothing done.
        assert_eq!(Settings::default().get("effects_version"), crate::settings::EFFECTS_VERSION);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn weather_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-weather-lock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn hold_lock(data: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(data.join(WEATHER_LOCK)).unwrap()
    }

    /// A live lock (another program holds it): the write waits, then gives up without writing; the
    /// record as it was, no `.new` left.
    #[test]
    fn a_held_weather_lock_is_waited_for_then_nothing_is_written() {
        let d = weather_dir("held");
        std::fs::write(d.join(WEATHER_RECORD), "turned_on = 1\r\n").unwrap();
        let held = hold_lock(&d);
        let r = with_weather_record_locked_for(&d, 3, |t| Some(crate::options::with_value(t, SAVES_KEPT, "x")));
        assert!(r.as_ref().is_err_and(|e| e.to_string().contains("held by another program")), "{r:?}");
        assert_eq!(std::fs::read_to_string(d.join(WEATHER_RECORD)).unwrap(), "turned_on = 1\r\n");
        assert!(!d.join(WEATHER_NEW).exists());
        drop(held);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The lock let go while it waits: written then.
    #[test]
    fn a_weather_lock_let_go_while_waiting_is_taken() {
        let d = weather_dir("let-go");
        let held = hold_lock(&d);
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(held);
        });
        record_weather(&d, TURNED_ON, "1").unwrap();
        t.join().unwrap();
        assert_eq!(weather_recorded(&d, TURNED_ON).as_deref(), Some("1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// No lock file yet (made, and left), or one left by a program gone (not held: taken at once).
    #[test]
    fn a_weather_lock_file_left_or_missing_is_taken_and_stays() {
        let d = weather_dir("left");
        assert!(!d.join(WEATHER_LOCK).exists());
        record_weather(&d, TURNED_ON, "1").unwrap();
        assert!(d.join(WEATHER_LOCK).exists(), "the lock's file stays");
        assert!(!d.join(WEATHER_NEW).exists());
        // Left there by a program that let go of it: nothing to wait for.
        let at = std::time::Instant::now();
        record_weather(&d, TURNED_ON, "0").unwrap();
        assert!(at.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(weather_recorded(&d, TURNED_ON).as_deref(), Some("0"));
        assert!(d.join(WEATHER_LOCK).exists() && !d.join(WEATHER_NEW).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Read again under the lock: a key the other side wrote meanwhile stays, each way.
    #[test]
    fn the_weather_record_is_read_again_under_its_lock() {
        let d = weather_dir("reread");
        let _ = crate::options::read_text(&d.join(WEATHER_RECORD));
        std::fs::write(d.join(WEATHER_RECORD), "saves_kept = X\r\n").unwrap();
        record_weather(&d, TURNED_ON, "1").unwrap();
        assert_eq!((weather_recorded(&d, SAVES_KEPT).as_deref(), weather_recorded(&d, TURNED_ON).as_deref()), (Some("X"), Some("1")));
        std::fs::write(d.join(WEATHER_RECORD), "turned_on = 0\r\n").unwrap();
        record_saves_kept(&d, "Y", None).unwrap();
        assert_eq!((weather_recorded(&d, SAVES_KEPT).as_deref(), weather_recorded(&d, TURNED_ON).as_deref()), (Some("Y"), Some("0")));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The first to record where the saves were copied wins: a copy made meanwhile is taken away, and
    /// it is a success.
    #[test]
    fn the_first_copy_of_the_saves_recorded_wins() {
        let d = weather_dir("first");
        let first = r"C:\x\backups\before-weather-fix-1";
        std::fs::write(d.join(WEATHER_RECORD), format!("turned_on = 1\r\nsaves_kept = {first}\r\n")).unwrap();
        let mine = d.join("before-weather-fix-2");
        std::fs::create_dir_all(mine.join("saves")).unwrap();
        record_saves_kept(&d, &mine.display().to_string(), Some(&mine)).unwrap();
        assert_eq!(weather_recorded(&d, SAVES_KEPT).as_deref(), Some(first));
        assert!(!mine.exists(), "the second copy taken away");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Emptied before other saves come in: the value gone, the other lines kept; nothing written where
    /// it is empty already.
    #[test]
    fn the_saves_copy_is_forgotten_before_other_saves_come_in() {
        let d = weather_dir("empty");
        std::fs::write(d.join(WEATHER_RECORD), "turned_on = 1\r\nsaves_kept = C:\\x\r\n").unwrap();
        weather_saves_changing(&d);
        let text = std::fs::read_to_string(d.join(WEATHER_RECORD)).unwrap();
        assert_eq!(text, "turned_on = 1\r\nsaves_kept = \r\n");
        assert_eq!(weather_recorded(&d, SAVES_KEPT), None);
        assert!(d.join(WEATHER_LOCK).exists() && !d.join(WEATHER_NEW).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The runtime's text and the launcher's read the same: a key's last line, `key = value`, CRLF.
    #[test]
    fn the_weather_record_reads_the_same_from_both_sides() {
        // As the runtime writes it: the launcher's lines kept, its saves_kept one line at the end.
        let runtime = "turned_on = 1\r\nsaves_kept = C:\\b\\before-weather-fix-3\r\n";
        assert_eq!(crate::options::value_in(runtime, TURNED_ON).as_deref(), Some("1"));
        assert_eq!(crate::options::value_in(runtime, SAVES_KEPT).as_deref(), Some(r"C:\b\before-weather-fix-3"));
        // As the launcher writes it: the last line of the key replaced, an earlier one tolerated.
        let launcher = crate::options::with_value("saves_kept = old\r\nturned_on = 1\r\nsaves_kept = C:\\a\r\n", SAVES_KEPT, "none");
        assert_eq!(launcher, "saves_kept = old\r\nturned_on = 1\r\nsaves_kept = none\r\n");
        assert_eq!(crate::options::value_in(&launcher, SAVES_KEPT).as_deref(), Some("none"));
    }

    /// No change, no write: a read-only record with the same value is left as it is, and it is fine.
    #[test]
    fn a_weather_record_that_would_not_change_is_not_written() {
        let d = weather_dir("same");
        let path = d.join(WEATHER_RECORD);
        std::fs::write(&path, "turned_on = 1\r\n").unwrap();
        let mut p = std::fs::metadata(&path).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&path, p.clone()).unwrap();
        record_weather(&d, TURNED_ON, "1").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "turned_on = 1\r\n");
        assert!(!d.join(WEATHER_NEW).exists());
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        std::fs::set_permissions(&path, p).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Never turned on by the launcher (2.0): settings from before keep their choice and get the version;
    /// a new folder has it off.
    #[test]
    fn the_weather_fix_is_never_turned_on_by_the_launcher() {
        let d = scratch("weather-never");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        let layer = layer_in(&d, false, false);
        let ini = d.join("launcher.ini");
        assert!(!Settings::default().on("weather_fix"), "off by default");
        for (before, after) in [("off", false), ("on", true)] {
            let mut s = Settings::parse(&format!("game_dir = {}\r\nweather_fix = {before}\r\n", game.display()));
            assert!(s.get("weather_version").is_empty());
            weather_version_once(&mut s, Some(&layer), &ini);
            assert_eq!(s.on("weather_fix"), after, "{before}: the player's choice kept");
            assert_eq!(s.get("weather_version"), crate::settings::WEATHER_VERSION);
            assert_eq!(Settings::load(&ini).on("weather_fix"), after);
        }
        // Settings from before with no line at all: the default, off.
        let mut s = Settings::parse(&format!("game_dir = {}\r\n", game.display()));
        weather_version_once(&mut s, Some(&layer), &ini);
        assert!(!s.on("weather_fix"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Turned on by the player; an older launcher that drops the version does not have it turned on
    /// again over the player's choice, unless it went in before any copy of the saves.
    #[test]
    fn the_weather_fix_turned_on_goes_through_older_launchers_too() {
        let d = scratch("weather-once");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        let layer = layer_in(&d, false, false);
        let data = layer.data.join("7952987A");
        std::fs::create_dir_all(data.join("saves")).unwrap();
        std::fs::write(data.join("saves").join("x.bin"), b"winter").unwrap();
        let ini = d.join("launcher.ini");
        let old = |weather: &str| Settings::parse(&format!("game_dir = {}\r\nweather_fix = {weather}\r\n", game.display()));
        // Turned on by the player.
        let mut s = old("on");
        weather_version_once(&mut s, Some(&layer), &ini);
        assert!(s.on("weather_fix") && Settings::load(&ini).on("weather_fix"));
        // An older version before any game with it: off there, on again back here.
        weather_before_older(&mut s, Some(&layer));
        assert!(!s.on("weather_fix"));
        // Turned on again by the player, back here.
        let mut s = old("on");
        weather_version_once(&mut s, Some(&layer), &ini);
        assert!(s.on("weather_fix"));
        // A Play whose copy failed left it on in settings.ini: an older version finds it off there, and
        // its off is not taken here as F10's.
        std::fs::write(data.join("settings.ini"), "weather_fix = on\n").unwrap();
        std::fs::write(data.join(WRITTEN), "settings.weather_fix = on\n").unwrap();
        weather_before_older(&mut s, Some(&layer));
        let read = |name: &str| std::fs::read_to_string(data.join(name)).unwrap();
        assert_eq!(crate::options::value_in(&read("settings.ini"), "weather_fix").as_deref(), Some("off"));
        assert!(f10_changes(&read(WRITTEN), &read("settings.ini"), "", "", false).is_empty());
        let mut s = old("on");
        weather_version_once(&mut s, Some(&layer), &ini);
        assert!(s.on("weather_fix"));
        // The saves copied: an older version may have it on.
        assert!(weather_withheld(&s, &layer) || !weather_file_on(&data));
        keep_saves_before_weather(&s, &layer, "1").unwrap();
        assert!(!weather_withheld(&s, &layer) && layer.home.join("backups").join("before-weather-fix-1").is_dir());
        weather_before_older(&mut s, Some(&layer));
        assert!(s.on("weather_fix"));
        // F10 turned it off with this launcher open: off for the older one too.
        std::fs::write(data.join("settings.ini"), "weather_fix = off\n").unwrap();
        std::fs::write(data.join(WRITTEN), "settings.weather_fix = on\n").unwrap();
        weather_before_older(&mut s, Some(&layer));
        assert!(!s.on("weather_fix") && s.get("weather_version") == crate::settings::WEATHER_VERSION);
        // The choice could not be saved: not settled, or the turning on would be lost.
        record_weather(&data, TURNED_ON, "").unwrap();
        weather_settled(&s, &layer, &d.join("not there.ini"));
        assert_eq!(weather_recorded(&data, TURNED_ON), None);
        weather_settled(&s, &layer, &ini);
        assert_eq!(weather_recorded(&data, TURNED_ON).as_deref(), Some("1"));
        // Turned off here, then the version dropped by an older launcher: still off.
        let mut s = old("off");
        weather_version_once(&mut s, Some(&layer), &ini);
        assert!(!s.on("weather_fix") && s.get("weather_version") == crate::settings::WEATHER_VERSION);
        // Turned on in F10 with the page's choice off, and other saves since: copied before that game.
        std::fs::write(data.join(WRITTEN), "settings.weather_fix = off\n").unwrap();
        std::fs::write(data.join("settings.ini"), "weather_fix = on\n").unwrap();
        weather_saves_changing_in(&layer.data);
        assert!(weather_withheld(&s, &layer));
        keep_saves_before_weather(&s, &layer, "2").unwrap();
        assert!(!weather_withheld(&s, &layer) && layer.home.join("backups").join("before-weather-fix-2").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn anisotropy_and_amd_texture_distance_are_asked_for_only_when_turned_on() {
        let d = scratch("aniso");
        let mut s = Settings::default();
        assert_eq!((s.get("anisotropy"), s.get("amd_texture_distance")), ("off", "off"));
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_ANISOTROPY" || n == "CLANCY_AMD_TEXTURE_DISTANCE"));
        s.set("anisotropy", "on");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "CLANCY_ANISOTROPY" && v == "16"));
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_AMD_TEXTURE_DISTANCE"));
        s.set("amd_texture_distance", "on");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "CLANCY_AMD_TEXTURE_DISTANCE" && v == "1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The priority is asked for when turned on; the Games task (MMCSS), the layer's own default
    /// since 2.0, is said only when turned off (`0`: unsaid, the layer's default would hold).
    #[test]
    fn priority_is_asked_for_when_on_and_the_games_task_is_turned_off_when_off() {
        let d = scratch("priority");
        let mut s = Settings::default();
        assert!(s.on("mmcss"), "on by default, as the layer's");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_MMCSS"), "on: the layer's own, nothing said");
        s.set("priority", "off");
        s.set("mmcss", "off");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_PRIORITY"));
        assert!(e.iter().any(|(n, v)| n == "CLANCY_MMCSS" && v == "0"), "off: said, {e:?}");
        s.set("priority", "on");
        s.set("mmcss", "on");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "CLANCY_PRIORITY" && v == "above_normal"));
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_MMCSS"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mods_are_kept_out_only_when_the_switch_is_off() {
        let d = scratch("mods");
        let mut s = Settings::default();
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "CLANCY_NO_MODS"));
        s.set("mods", "off");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "CLANCY_NO_MODS" && v == "1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The cores for compiling shaders (Advanced) reach the game, and Prepare shaders (the same
    /// environment, [`launch`]), only where a number of them was chosen: 0 is the layer's own count.
    #[test]
    fn the_shader_threads_are_passed_only_when_not_automatic() {
        let d = scratch("shader-threads");
        let layer = layer_in(&d, false, false);
        let threads = |s: &Settings| environment(s, &layer, true, "20260101-000000").into_iter().find(|(n, _)| n == "CLANCY_SHADER_THREADS").map(|(_, v)| v);
        let mut s = Settings::default();
        assert_eq!(s.get("shader_threads"), "0");
        assert_eq!(threads(&s), None);
        s.set("shader_threads", "4");
        assert_eq!(threads(&s).as_deref(), Some("4"));
        s.set("shader_threads", "16");
        assert_eq!(threads(&s).as_deref(), Some("16"));
        // Not a number (a hand-edited file): automatic.
        for odd in ["", "all", "-2", "0"] {
            s.set("shader_threads", odd);
            assert_eq!(threads(&s), None, "{odd:?}");
        }
        // The commands the launcher asks of clancy.exe get the same environment.
        s.set("shader_threads", "6");
        assert!(helper_environment(&s, &layer).iter().any(|(n, v)| n == "CLANCY_SHADER_THREADS" && v == "6"));
        // But not what only a running game takes: the metrics file, the priority, the Games task
        // (said when turned off).
        s.set("metrics", "on");
        s.set("priority", "on");
        s.set("mmcss", "off");
        s.set("extra", "CLANCY_METRICS=x.csv");
        let game = environment(&s, &layer, true, "20260101-000000");
        assert!(["CLANCY_METRICS", "CLANCY_PRIORITY", "CLANCY_MMCSS"].iter().all(|k| game.iter().any(|(n, _)| n == k)));
        let helper = helper_environment(&s, &layer);
        assert!(!helper.iter().any(|(n, _)| ["CLANCY_METRICS", "CLANCY_PRIORITY", "CLANCY_MMCSS"].contains(&n.as_str())), "{helper:?}");
        assert!(helper.iter().any(|(n, _)| n == "CLANCY_DATA_DIR"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// DLSS INT8's variables go in as `dlssint8::variables` gives them; with its frame generation no
    /// `CLANCY_FG_BACKEND` is passed, whoever asked for one. Without a card known (no hardware read
    /// yet, a command for the launcher) none is passed at all.
    #[test]
    fn dlss_int8_frame_generation_leaves_the_backend_to_clancy() {
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        let with = |fg: &str| {
            let mut e = vec![pair("CLANCY_GAME_DIR", "D:\\G"), pair("clancy_fg_backend", "ngx")];
            with_int8(&mut e, vec![pair("CLANCY_DLSS_INT8", "auto-performance"), pair("CLANCY_DLSS_INT8_DIR", "C:\\C\\bin\\dlss-int8"), pair("CLANCY_DLSS_INT8_FG", fg)]);
            e
        };
        let on = with("1");
        assert!(!on.iter().any(|(n, _)| n.eq_ignore_ascii_case("CLANCY_FG_BACKEND")), "{on:?}");
        assert!(on.iter().any(|(n, v)| n == "CLANCY_DLSS_INT8_FG" && v == "1"));
        let off = with("0");
        assert!(off.iter().any(|(n, v)| n == "clancy_fg_backend" && v == "ngx"), "{off:?}");
        let mut e = vec![pair("CLANCY_FG_BACKEND", "streamline")];
        with_int8(&mut e, Vec::new());
        assert_eq!(e, [pair("CLANCY_FG_BACKEND", "streamline")], "nothing asked: nothing changed");
        let d = scratch("int8-env");
        let layer = layer_in(&d, false, false);
        let mut s = Settings::default();
        s.set("dlss_int8", "on");
        s.set("dlss_int8_fg", "on");
        s.set("extra", "CLANCY_FG_BACKEND=ngx");
        for e in [environment(&s, &layer, true, "20260101-000000"), helper_environment(&s, &layer)] {
            assert!(!e.iter().any(|(n, _)| n.starts_with("CLANCY_DLSS_INT8")), "{e:?}");
        }
        // The game's start, with what the window knows: the card, clancy.exe's word, the files.
        let gate = crate::dlssint8::Gate { gpu: Some("NVIDIA GeForce RTX 3080".into()), cap: true, checked: true };
        let game = environment_for(&s, &layer, true, "20260101-000000", Some(&gate));
        let get = |k: &str| game.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str());
        assert_eq!((get("CLANCY_DLSS_INT8"), get("CLANCY_DLSS_INT8_FG"), get("CLANCY_FG_BACKEND")), (Some("auto-performance"), Some("1"), None));
        assert_eq!(get("CLANCY_DLSS_INT8_DIR"), Some(layer.bin.join("dlss-int8").display().to_string().as_str()));
        for other in [crate::dlssint8::Gate { cap: false, ..gate.clone() }, crate::dlssint8::Gate { checked: false, ..gate.clone() }, crate::dlssint8::Gate { gpu: None, ..gate.clone() }] {
            let e = environment_for(&s, &layer, true, "20260101-000000", Some(&other));
            assert!(!e.iter().any(|(n, _)| n.starts_with("CLANCY_DLSS_INT8")), "{other:?}");
            assert!(e.iter().any(|(n, v)| n == "CLANCY_FG_BACKEND" && v == "ngx"), "the player's own stays without the package");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extra_variables_come_last_and_replace_earlier_ones() {
        let d = scratch("env");
        let mut s = Settings::default();
        s.set("game_dir", "D:\\G");
        s.set("audio_lock", "off");
        s.set("extra", "clancy_audio_lock=1; CLANCY_X = y ;bad=1; CLANCY_=z");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("CLANCY_GAME_DIR"), Some("D:\\G"));
        assert_eq!(get("CLANCY_AUDIO_LOCK"), Some("1"));
        assert_eq!(get("CLANCY_X"), Some("y"));
        assert_eq!(e.iter().filter(|(n, _)| n.eq_ignore_ascii_case("CLANCY_AUDIO_LOCK")).count(), 1);
        assert!(get("BAD").is_none() && get("CLANCY_").is_none());
        let a = arguments(&s);
        assert_eq!(a[0], "run");
        assert_eq!(a[3..5], ["--console".to_owned(), "series-x".to_owned()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn store_owned_combines_toggles_and_extra_ids_without_duplicates() {
        let d = scratch("owned");
        let layer = layer_in(&d, false, false);
        let owned_env = |s: &Settings| {
            environment(s, &layer, true, "20260101-000000")
                .into_iter()
                .find(|(n, _)| n == "CLANCY_OWNED")
                .map(|(_, v)| v)
        };

        // Unchecked toggles (on by default since 2.0) + empty text field: CLANCY_OWNED is not set.
        let mut s = Settings::default();
        s.set("store_ultimate", "off");
        s.set("store_vice_city", "off");
        assert_eq!(owned_env(&s), None);

        // Ultimate Edition toggle alone.
        s.set("store_ultimate", "on");
        assert_eq!(owned_env(&s).as_deref(), Some(STORE_ID_ULTIMATE_EDITION));

        // Vice City Pack toggle alone.
        s.set("store_ultimate", "off");
        s.set("store_vice_city", "on");
        assert_eq!(owned_env(&s).as_deref(), Some(STORE_ID_VICE_CITY_PACK));

        // Both toggles enabled.
        s.set("store_ultimate", "on");
        assert_eq!(
            owned_env(&s).as_deref(),
            Some("9PN4LLBR8RCH,9PLVSSH8849X")
        );

        // Combined with extra IDs (including duplicates of toggle IDs and custom IDs).
        s.set(
            "store_owned",
            " 9PN4LLBR8RCH , 9NBLGGH4R2V6 , 9PLVSSH8849X , 9NBLGGH4R2V6 , 9P1234567890 , ",
        );
        assert_eq!(
            owned_env(&s).as_deref(),
            Some("9PN4LLBR8RCH,9PLVSSH8849X,9NBLGGH4R2V6,9P1234567890")
        );

        // Toggles unchecked with only extra IDs.
        s.set("store_ultimate", "off");
        s.set("store_vice_city", "off");
        s.set("store_owned", " 9NBLGGH4R2V6 , 9P1234567890 , ");
        assert_eq!(
            owned_env(&s).as_deref(),
            Some("9NBLGGH4R2V6,9P1234567890")
        );

        let _ = std::fs::remove_dir_all(&d);
    }
}
