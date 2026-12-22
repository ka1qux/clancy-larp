//! The layer's settings for the title (`clancy_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`clancy_game::settings::When::Reset`).

mod catalogue;
mod cost;
mod display;
mod extra;
mod file;
mod hdrcal;
mod look;
mod menu;
mod script;
mod share;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use clancy_game::hooks::SettingsManager;
use clancy_game::settings::{BLOCK_SIZE, Kind, SETTINGS, Setting, Target, When, size, size_of};

pub use catalogue::text as catalogue;
pub use look::Mouse as MenuMouse;
pub use menu::{
    BACK, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, TOGGLE, UP, from_pad,
    input_with_state, is_open, mouse as menu_mouse,
};
#[cfg(test)]
pub(crate) use menu::{SWALLOW_MAX, Swallow};

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
}

impl Opt {
    /// The number this run writes, if any: the variable's, the file's or menu's value, else the
    /// layer's default for a field of the title's that has one ([`Self::default_number`]).
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
            .or_else(|| self.default_number())
    }

    /// The number the layer puts in the title's block where nothing chose a value, for a field of
    /// the title's whose default is the layer's (`Target::layer_default`: the frame-rate cap, 30).
    /// `None` for the others: left at default they keep the title's own value, and the layer's
    /// own options take no number from the block.
    fn default_number(&self) -> Option<f64> {
        if !self.def.target.in_block() {
            return None;
        }
        let text = self.def.target.layer_default()?;
        self.def.choices.iter().find(|c| c.text == text).map(|c| c.value)
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        self.when_to(self.wanted, live)
    }

    /// When a change to `pick` takes effect in this run: as [`Self::when`],
    /// except for the upscaler and its mode. The layer changes DLSS, FSR and
    /// DittoSR among themselves at once (`clancy_gpu::dlss::changes_live`);
    /// a change to or from the title's own upscaler, and of the mode, take
    /// the title's frame reset, asked for while the title is steady
    /// (`clancy_gpu::dlss::reset_live`), or wait for the next start with
    /// `CLANCY_UPSCALER_LIVE=upscalers`.
    fn when_to(&self, pick: Pick, live: bool) -> When {
        match self.def.when {
            _ if self.def.target == Target::Upscaler && clancy_gpu::dlss::live_change() && clancy_gpu::dlss::live() => {
                if clancy_gpu::dlss::changes_live(pick.map(|i| self.def.choices[i].value as u32)) {
                    When::Now
                } else if clancy_gpu::dlss::reset_live() {
                    When::Reset
                } else if clancy_gpu::dlss::reset_held_on_amd() {
                    When::Start(clancy_game::settings::UPSCALER_AMD_AT_START)
                } else {
                    When::Start(clancy_game::settings::UPSCALER_OWN_AT_START)
                }
            }
            _ if self.def.target == Target::UpscalerScale && clancy_gpu::dlss::reset_live() => When::Reset,
            _ if self.def.target == Target::UpscalerScale && clancy_gpu::dlss::reset_held_on_amd() => {
                When::Start(clancy_game::settings::UPSCALER_AMD_AT_START)
            }
            _ if matches!(self.def.target, Target::HudPlacement | Target::HudScale)
                && clancy_gpu::hud_layout::virtual_hud() =>
            {
                if clancy_gpu::hud_layout::live() {
                    When::Reset
                } else {
                    When::Start("the experimental HUD frame reset is unavailable")
                }
            }
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset if matches!(self.def.target, Target::Upscaler | Target::UpscalerScale) && !clancy_gpu::dlss::live() => {
                When::Start("neither DLSS nor FSR is there, or no hook of the title's frame reset")
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// Display text for the F10 overlay menu (localised, unlike [`Self::text`]).
    fn display_text(&self, pick: Pick) -> String {
        match pick {
            // Intel's swap chain presents (started by `CLANCY_XESS_FG`): it is the generator, whatever the file says.
            // Intel's swap chain presents, started by `CLANCY_XESS_FG` with the file saying nothing: it is the default.
            None if self.def.target == Target::FrameGenerator
                && clancy_gpu::dlssfg::xess_presents()
                && clancy_gpu::dlssfg::xess_by_variable() =>
            {
                clancy_core::i18n::text("menu.choice.xess").to_owned()
            }
            Some(i) => display_choice(self.def.target, self.def.choices[i].text),
            None if let Some(ours) = self.def.target.layer_default() => {
                let default_word = clancy_core::i18n::text("menu.value.default");
                let ours_label = match self.def.target {
                    Target::Upscaler | Target::FrameGenerator => {
                        clancy_core::i18n::text("menu.default.dlss_or_fsr").to_owned()
                    }
                    _ => display_choice(self.def.target, ours),
                };
                format!("{default_word} ({ours_label})")
            }
            None => {
                let title_word = clancy_core::i18n::text("menu.value.title");
                match self.title {
                    Some(v) => format!("{title_word} ({})", self.number(v)),
                    None => title_word.to_owned(),
                }
            }
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);
/// The title's settings manager update's condition was hooked: a change
/// made while the title runs takes effect at once, and [`asking`] runs
/// every frame (the LOD scale's hold rides on it).
static LIVE: AtomicBool = AtomicBool::new(false);
/// The key of the option whose value the world LOD scale is held at
/// ([`lod_scale_once`]): `object_detail_distance`, `lod_scale` before #2309
/// renamed it (the file's old key is read as this one,
/// `clancy_game::settings`).
const LOD_KEY: &str = "object_detail_distance";

/// The texture distance of all textures (`tex_lod_scale_global`).
const TEXTURE_DISTANCE_KEY: &str = "texture_distance_all";

/// The texture distance an AMD card with at least 11 GB (11,264 MB) of its own memory takes when
/// the option is at the game's default or 1: 1.5, textures detailed further away, for more of the
/// card's memory. Off by default: only `CLANCY_AMD_TEXTURE_DISTANCE=1` (or `on`, `true`) asks for
/// it, the launcher's "Sharper distant textures" option. `None` on other cards, before the device
/// is made, or not asked for. The default for AMD cards of 11 GB and more.
fn raised_texture_distance() -> Option<f64> {
    texture_distance_for(clancy_gpu::host_card(), texture_distance_switched_off())
}

/// The raise is off: `CLANCY_AMD_TEXTURE_DISTANCE` did not ask for it ([`texture_distance_off`]),
/// read once.
fn texture_distance_switched_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| texture_distance_off(std::env::var("CLANCY_AMD_TEXTURE_DISTANCE").ok().as_deref()))
}

/// The raise was put into a block the title applies (at its apply, [`applying`]).
static TEXTURE_DISTANCE_APPLIED: AtomicBool = AtomicBool::new(false);
/// The frame's ask ([`asking`]) decided, once, whether a raise the title's applies missed is
/// handed over: set once the device is made.
static TEXTURE_DISTANCE_DECIDED: AtomicBool = AtomicBool::new(false);
/// That raise waits for [`hand_over`] (with [`QUEUED`]).
static TEXTURE_DISTANCE_WAITING: AtomicBool = AtomicBool::new(false);

/// Says, once, that the title was given the raise.
fn texture_distance_said(raised: f64) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            raised,
            "settings: texture distance, all, at {raised} on this AMD card of 11 GB or more (CLANCY_AMD_TEXTURE_DISTANCE=1)"
        );
    }
}

/// The raise the frame's ask hands over, if any: the title's first apply went by before the
/// device was made (so without the raise), the card is now known and takes it, no variable fixes
/// the option, and the user's value (`user`, the pick waiting or running) is the game's default
/// or 1.
fn texture_distance_to_queue(
    card: Option<(bool, u64)>,
    off: bool,
    title_applied: bool,
    already_applied: bool,
    fixed_by_env: bool,
    user: Option<f64>,
) -> Option<f64> {
    if !title_applied || already_applied || fixed_by_env || user.is_some_and(|v| v != 1.0) {
        return None;
    }
    texture_distance_for(card, off)
}

#[test]
fn texture_distance_is_queued_once_the_card_is_known_after_an_apply_without_it() {
    const GB: u64 = 1 << 30;
    let amd = Some((true, 16 * GB));
    // The first apply came before the device: queued, at the default or 1.
    assert_eq!(texture_distance_to_queue(amd, false, true, false, false, None), Some(1.5));
    assert_eq!(texture_distance_to_queue(amd, false, true, false, false, Some(1.0)), Some(1.5));
    // The user's own other value, or a variable's, is kept.
    assert_eq!(texture_distance_to_queue(amd, false, true, false, false, Some(2.0)), None);
    assert_eq!(texture_distance_to_queue(amd, false, true, false, false, Some(0.5)), None);
    assert_eq!(texture_distance_to_queue(amd, false, true, false, true, None), None);
    // No apply yet: the first one raises it itself. One already raised it: nothing more.
    assert_eq!(texture_distance_to_queue(amd, false, false, false, false, None), None);
    assert_eq!(texture_distance_to_queue(amd, false, true, true, false, None), None);
    // Switched off, another card, or the card still unknown.
    assert_eq!(texture_distance_to_queue(amd, true, true, false, false, None), None);
    assert_eq!(texture_distance_to_queue(Some((true, 8 * GB)), false, true, false, false, None), None);
    assert_eq!(texture_distance_to_queue(Some((false, 16 * GB)), false, true, false, false, None), None);
    assert_eq!(texture_distance_to_queue(None, false, true, false, false, None), None);
}

/// At the frame's ask, once the device is made: the raise queued for [`hand_over`] if the title's
/// applies so far came before the card was known ([`texture_distance_to_queue`]). Decided once.
fn queue_texture_distance() {
    if TEXTURE_DISTANCE_DECIDED.load(Ordering::Relaxed) {
        return;
    }
    if texture_distance_switched_off() {
        // Not asked for (the default): nothing is ever queued.
        TEXTURE_DISTANCE_DECIDED.store(true, Ordering::Relaxed);
        return;
    }
    let Some(card) = clancy_gpu::host_card() else { return };
    if TEXTURE_DISTANCE_DECIDED.swap(true, Ordering::Relaxed) {
        return;
    }
    let guard = state();
    let Some(s) = guard.as_ref() else { return };
    let Some(o) = s.opts.iter().find(|o| o.def.key == TEXTURE_DISTANCE_KEY) else { return };
    let user = o.queued.unwrap_or(o.running).map(|i| o.def.choices[i].value);
    if texture_distance_to_queue(
        Some(card),
        texture_distance_switched_off(),
        s.applied,
        TEXTURE_DISTANCE_APPLIED.load(Ordering::Acquire),
        o.env.is_some(),
        user,
    )
    .is_some()
    {
        TEXTURE_DISTANCE_WAITING.store(true, Ordering::Release);
        QUEUED.store(true, Ordering::Release);
    }
}

/// Whether `CLANCY_AMD_TEXTURE_DISTANCE`'s text leaves the raise off: unset (the default), `0`,
/// `off` or any other text; only `1`, `on`, `true` or `yes` ask for it.
fn texture_distance_off(text: Option<&str>) -> bool {
    !text.is_some_and(|t| matches!(t.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// [`raised_texture_distance`] for a card (AMD's, its memory in bytes).
fn texture_distance_for(card: Option<(bool, u64)>, off: bool) -> Option<f64> {
    const LEAST: u64 = 11_264 << 20;
    let (amd, memory) = card?;
    (!off && amd && memory >= LEAST).then_some(1.5)
}

#[test]
fn texture_distance_is_raised_on_amd_cards_of_11_gb_and_more_only() {
    const GB: u64 = 1 << 30;
    assert_eq!(texture_distance_for(Some((true, 12 * GB)), false), Some(1.5));
    assert_eq!(texture_distance_for(Some((true, 11 * GB)), false), Some(1.5));
    assert_eq!(texture_distance_for(Some((true, 10 * GB)), false), None);
    assert_eq!(texture_distance_for(Some((true, 8 * GB)), false), None);
    assert_eq!(texture_distance_for(Some((false, 16 * GB)), false), None);
    assert_eq!(texture_distance_for(Some((true, 16 * GB)), true), None);
    assert_eq!(texture_distance_for(None, false), None);
}

#[test]
fn texture_distance_is_off_unless_the_variable_asks_for_it() {
    // Unset is the default: off, so no card's option is raised.
    assert!(texture_distance_off(None));
    assert_eq!(texture_distance_for(Some((true, 16 << 30)), texture_distance_off(None)), None);
    for off in ["0", "off", " OFF ", "no", "false", "", "2"] {
        assert!(texture_distance_off(Some(off)), "{off}");
    }
    for on in ["1", "on", " ON ", "true", "yes"] {
        assert!(!texture_distance_off(Some(on)), "{on}");
    }
    // The one-time queue follows the same default.
    let off = texture_distance_off(None);
    assert_eq!(texture_distance_to_queue(Some((true, 16 << 30)), off, true, false, false, None), None);
    let on = texture_distance_off(Some("1"));
    assert_eq!(texture_distance_to_queue(Some((true, 16 << 30)), on, true, false, false, None), Some(1.5));
}
/// The world LOD scale the [`LOD_KEY`] option asked for, as f32 bits (`0` =
/// nothing asked): the title's LOD start-up stores 1.0 over it and a
/// subsystem init 0.0, and its per-frame consumer divides by it, so
/// [`lod_scale_once`] puts the asked value back. Set at each of the title's
/// applies ([`applying`]) and when a live change is handed over
/// ([`asking`]), which the title's set may take as no change (no apply
/// follows then).
static LOD_WANT: AtomicU32 = AtomicU32::new(0);
/// Where the title keeps that scale in the image (the table's global; `0`
/// until `apps/clancy` `hooks.rs` `lod_scale` installed it).
static LOD_SCALE_AT: AtomicUsize = AtomicUsize::new(0);
/// Corrections said so far, to the log's sixteen lines a run.
static LOD_SAID: AtomicU8 = AtomicU8::new(0);
/// Whether the F10 settings menu overlay is currently open (lock-free read).
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
/// Configured title RT denoiser patch mode (`0` on, `1` reflections filters off,
/// `2` reflections filters + reflection history off, `3` all reflection + GI off).
static TITLE_DENOISERS: AtomicU32 = AtomicU32::new(0);

/// Configured title RT denoiser patch mode: `0` = on (default), `1` = reflections
/// spatial filters off, `2` = reflections raw (filters + reflection history off, GI
/// history kept), `3` = off (reflection + GI filters and temporal history off).
pub fn title_denoisers() -> u32 {
    TITLE_DENOISERS.load(Ordering::Relaxed)
}

pub(super) fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

pub(super) fn set_menu_open(open: bool) {
    MENU_OPEN.store(open, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn set_menu_open_for_test(open: bool) {
    set_menu_open(open);
}

/// The settings of this run, locked.
///
/// For test authors: a test that installs or changes [`STATE`] (through this,
/// or through [`applying`], [`asking`] or the menu's input), or reads or writes
/// [`LOD_WANT`], [`LOD_SCALE_AT`] or [`QUEUED`], must hold `test_globals()`
/// for its whole run. The harness runs tests on parallel threads, and this
/// lock alone does not keep another test's state from replacing its own.
fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held by every test that installs [`STATE`] or reads or writes the LOD
/// hold's globals ([`LOD_WANT`], [`LOD_SCALE_AT`], [`QUEUED`]): the test
/// harness runs tests on parallel threads, and these are the process's.
#[cfg(test)]
pub(crate) fn test_globals() -> std::sync::MutexGuard<'static, ()> {
    static HELD: Mutex<()> = Mutex::new(());
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

fn output_size_alias(text: &str) -> &str {
    let t = text.trim();
    if t.eq_ignore_ascii_case("4k") || t.eq_ignore_ascii_case("2160p") {
        "3840x2160"
    } else if t.eq_ignore_ascii_case("1440p") {
        "2560x1440"
    } else if t.eq_ignore_ascii_case("1080p") {
        "1920x1080"
    } else if t.eq_ignore_ascii_case("936p") {
        "1664x936"
    } else if t.eq_ignore_ascii_case("720p") {
        "1280x720"
    } else {
        t
    }
}

/// An output size typed as `<width>x<height>`: from 1280x720 to 7680x4320, both sides even.
fn any_output_size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.trim().split_once(['x', 'X'])?;
    let (w, h): (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    ((1280..=7680).contains(&w) && (720..=4320).contains(&h) && w.is_multiple_of(2) && h.is_multiple_of(2)).then_some((w, h))
}

/// One of the title's sizes as a number, from its text (`2560x1440`) or
/// shorthand (`1440p`), or any other size within [`any_output_size`]'s bounds
/// (a monitor's own: 2560x1600, 5120x2160); `None` if it is neither.
fn output_size_value(s: &Setting, text: &str) -> Option<f64> {
    let key = output_size_alias(text);
    s.choices
        .iter()
        .find(|c| c.text.eq_ignore_ascii_case(key))
        .map(|c| c.value)
        .or_else(|| any_output_size(key).map(|(w, h)| size(w, h)))
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    let lookup = if matches!(s.target, Target::OutputSize { .. }) {
        output_size_alias(value)
    } else if s.target == Target::TitleDenoisers
        && (value.eq_ignore_ascii_case("reflections_raw") || value.eq_ignore_ascii_case("reflections-raw"))
    {
        "reflections raw"
    } else {
        value
    };
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(lookup))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    let var = s.env?;
    env_with(s, var, &|name| std::env::var(name).ok())
}

/// [`env`] with the variable's text taken by `lookup` (a closure, so a test
/// can inject it and no process-global variable is set).
fn env_with(
    s: &Setting,
    var: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, f64)> {
    let text = if matches!(s.target, Target::OutputSize { .. }) {
        // The first variable that is set and whose trimmed text is a value
        // this option takes; empty/blank values are treated as unset, and
        // an invalid value logs a warning under its own variable name before
        // falling through so a valid `CLANCY_RESOLUTION` still counts.
        for name in ["CLANCY_NATIVE_OUTPUT", "CLANCY_NATIVE_SIZE", var] {
            let Some(raw) = lookup(name) else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(value) = output_size_value(s, trimmed) {
                return Some((trimmed.to_owned(), value));
            }
            tracing::warn!("settings: {name}={trimmed} is not a value this option takes, not used");
        }
        return None;
    } else {
        lookup(var)?
    };
    let value = match s.target {
        // One of the option's own values, by its text (as `settings.ini`
        // takes it), or a part of the output's size.
        Target::UpscalerScale => {
            let t = text.trim();
            s.choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value)
                .or_else(|| t.parse::<f64>().ok().filter(|v| (0.33..=1.0).contains(v)))
        }
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|r| (1..=1000).contains(r))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // (`off` or `0`) also leaves the title's upscaler unhooked
        // (`clancy_gpu::dlss::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "1" => Some(1.0),
            "2" => Some(2.0),
            "3" => Some(3.0),
            "4" => Some(4.0),
            "5" if s.target == Target::FrameGenerator => Some(5.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        Target::Exposure => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (-2.0..=2.0).contains(v)),
        },
        // One of the option's own values, by its text.
        Target::HudPlacement | Target::HudScale | Target::Reflex | Target::Fov(_) | Target::Crowd | Target::Traffic => {
            s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value)
        }
        // Also the switch's old numbers, which the documented variable
        // takes: 0 off, 1 on.
        Target::AntiLag2 | Target::ReflexWarp => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // The same, or the variable's numbers: 0 none, 1 or 2 one picture
        // to each frame, 3 two, 4 three, 5 four, 6 five.
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" => Some(1.0),
            "3" => Some(2.0),
            "4" => Some(3.0),
            "5" => Some(4.0),
            "6" => Some(5.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // One of the title's sizes, by its text (`2560x1440`) or shorthand (`1440p`), or any
        // other size within [`any_output_size`]'s bounds: the ultrawide patches and the
        // interface's scale are made from the size itself.
        Target::OutputSize { .. } => output_size_value(s, text.trim()),
        // The levels down, 0 to 2 (0 or 1 for a switch), or one of the
        // option's own values.
        Target::TextureDetail | Target::FirstPerson => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        Target::DlssRr | Target::FsrRayRegen | Target::NeuralRendering | Target::NvapiCvv | Target::HdrOutput | Target::Vignette | Target::FilmGrain | Target::LensFlares | Target::DepthOfField | Target::HeatHaze | Target::VSync => {
            switch_value(&text)
        }
        // The words `clancy_gpu`'s FSR 4 model takes, `auto` its own pick (0).
        Target::Fsr4Model => fsr4_model_value(&text),
        // The pass's words (`off`, `notch`, `temporal`, `on`) or their numbers.
        Target::DlssStabilise => clancy_gpu::stabilise::Mode::of_text(&text).map(|m| f64::from(m as u8)),
        Target::TitleDenoisers => match text.trim().to_ascii_lowercase().as_str() {
            "on" | "1" | "true" | "yes" => Some(0.0),
            "reflections" => Some(1.0),
            "reflections_raw" | "reflections raw" | "reflections-raw" => Some(2.0),
            "off" | "0" | "false" | "no" => Some(3.0),
            _ => None,
        },
        // Nits, any number of the variable's range (`clancy_gpu::hdr`).
        Target::HdrPaperWhite => nits_value(&text, 80.0, 500.0),
        Target::HdrPeakNits => nits_value(&text, 200.0, 10_000.0),
        Target::WeatherFix | Target::RainFix | Target::GiAfterUltra | Target::UltrawideMenus => match text.trim().to_ascii_lowercase().as_str() {
            "0" | "off" | "false" | "no" => Some(0.0),
            "1" | "on" | "true" | "yes" => Some(1.0),
            _ => None,
        },
        Target::Language => {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("system") {
                Some(-1.0)
            } else {
                clancy_core::i18n::language_tag(trimmed)
                    .and_then(|tag| s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(tag)))
                    .map(|c| c.value)
            }
        }
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// The FSR 4 model as `CLANCY_FSR4_MODEL` gives it: `auto` (or `default`) 0, `int8` 1,
/// `int8-rdna2` (or `rdna2`) 2, `lite` (or `int8-lite`) 3, any case, the spaces around it left out.
fn fsr4_model_value(text: &str) -> Option<f64> {
    match text.trim().to_ascii_lowercase().as_str() {
        "auto" | "default" => Some(0.0),
        "int8" => Some(1.0),
        "int8-rdna2" | "int8_rdna2" | "rdna2" => Some(2.0),
        "lite" | "int8-lite" | "int8_lite" => Some(3.0),
        _ => None,
    }
}

/// A choice the settings menu does not offer on this card: AMD's FSR on an NVIDIA card and NVIDIA's DLSS on an AMD
/// card, as upscaler and as frame generator (the owner's rule; the launcher hides them too).
pub(super) fn choice_hidden(target: Target, text: &str) -> bool {
    let (nvidia, amd) = clancy_gpu::dlssfg::card_maker();
    hidden_for(target, text, nvidia, amd)
}

fn hidden_for(target: Target, text: &str, nvidia: bool, amd: bool) -> bool {
    match (target, text) {
        (Target::Upscaler | Target::FrameGenerator, "fsr") => nvidia,
        (Target::Upscaler | Target::FrameGenerator, "dlss") => amd,
        _ => false,
    }
}

/// The next index of `count` (0: the default, `i + 1`: choice `i`) after `now`, back or on, past those `hidden`.
pub(super) fn step(count: usize, now: usize, back: bool, hidden: impl Fn(usize) -> bool) -> usize {
    let mut at = now;
    for _ in 0..count {
        at = if back { (at + count - 1) % count } else { (at + 1) % count };
        if !hidden(at) {
            return at;
        }
    }
    now
}

/// The index among all of an option's values (0: the default) of the `visible`-th one this card is offered: the lists of
/// the menu leave the hidden ones out ([`choice_hidden`]).
pub(super) fn raw_index(def: &Setting, visible: usize) -> usize {
    raw_index_with(def, visible, |at| index_hidden(def, at))
}

fn raw_index_with(def: &Setting, visible: usize, hidden: impl Fn(usize) -> bool) -> usize {
    (0..=def.choices.len()).filter(|&at| !hidden(at)).nth(visible).unwrap_or(visible.min(def.choices.len()))
}

/// Whether index `at` of an option's values (0: the default) is a hidden choice ([`choice_hidden`]).
pub(super) fn index_hidden(def: &Setting, at: usize) -> bool {
    at > 0 && choice_hidden(def.target, def.choices[at - 1].text)
}

/// Whether option `def` is left out of the menu on this PC: the FSR 4 model, FSR Ray
/// Regeneration and the neural rendering network on any card that is not AMD's (never offered on
/// NVIDIA's or Intel's).
pub(super) fn hidden(def: &Setting) -> bool {
    match def.target {
        Target::Fsr4Model => !clancy_gpu::fsr::fsr4_model_offered(),
        Target::FsrRayRegen => !clancy_gpu::rayregen::offered(),
        Target::NeuralRendering => !clancy_gpu::nrnet::offered(),
        Target::DlssStabilise => !clancy_gpu::stabilise::offered(),
        _ => false,
    }
}

/// A switch's value as a variable gives it: `0`, `off`, `false`, `no` or
/// `1`, `on`, `true`, `yes`, any case, the spaces around it left out.
fn switch_value(text: &str) -> Option<f64> {
    match text.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => Some(0.0),
        "1" | "on" | "true" | "yes" => Some(1.0),
        _ => None,
    }
}

/// A variable's number of nits, brought within `least` to `most` (as
/// `clancy_gpu::hdr` always took these variables); none if it is no number.
fn nits_value(text: &str, least: f64, most: f64) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(least, most))
}

/// The screen effect an option of the title's looks is the switch of.
fn screen_effect(target: Target) -> Option<crate::screenfx::Effect> {
    use crate::screenfx::Effect;
    match target {
        Target::Vignette => Some(Effect::Vignette),
        Target::FilmGrain => Some(Effect::FilmGrain),
        Target::LensFlares => Some(Effect::LensFlares),
        Target::DepthOfField => Some(Effect::DepthOfField),
        Target::HeatHaze => Some(Effect::HeatHaze),
        _ => None,
    }
}

/// Whether a screen effect's value leaves it out: only an explicit off. At
/// default, as on, it is as the title draws it.
fn screen_effect_left_out(value: Option<f64>) -> bool {
    value == Some(0.0)
}

/// The strength the upscaler's sharpening is asked for: the value chosen,
/// else the default.
fn sharpening_asked(value: Option<f64>) -> f64 {
    value.unwrap_or(clancy_gpu::sharpen::DEFAULT)
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use clancy_gpu::reflex::{self, Mode};
    match target {
        Target::Reflex => reflex::set(match value {
            Some(0.0) => Mode::Off,
            Some(2.0) => Mode::Boost,
            _ => Mode::On,
        }),
        Target::ReflexWarp => clancy_gpu::latewarp::set(value == Some(1.0)),
        Target::AntiLag2 => clancy_gpu::antilag::set(value.map(|v| v != 0.0)),
        Target::FrameGeneration => {
            clancy_gpu::dlssfg::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => clancy_gpu::dlss::ask_upscaler(value.map(|v| v as u32)),
        Target::DlssRr => clancy_gpu::dlssd::set(value == Some(1.0)),
        Target::FsrRayRegen => clancy_gpu::rayregen::set(value == Some(1.0)),
        Target::NeuralRendering => clancy_gpu::nrnet::set(value == Some(1.0)),
        Target::Fsr4Model => clancy_gpu::fsr::ask_fsr4_model(value.map(|v| v as u32)),
        Target::DlssStabilise => clancy_gpu::stabilise::ask(clancy_gpu::stabilise::Mode::of_value(value)),
        Target::TitleDenoisers => {
            TITLE_DENOISERS.store(value.map_or(0, |v| (v as u32).min(3)), Ordering::Relaxed);
        }
        // Native size as Series S too (1.9): it ran at 1080p and 1440p, on 8 and 16 GB; the
        // launcher goes back to quality after a stop at boot there (+0x2219650).
        Target::UpscalerScale => clancy_gpu::dlss::ask_scale(value.unwrap_or(0.5)),
        Target::Sharpening => clancy_gpu::sharpen::ask(sharpening_asked(value)),
        Target::Exposure => clancy_gpu::planes::ask_exposure(value.unwrap_or(0.0)),
        Target::HdrOutput => clancy_gpu::hdr::ask_hdr(value.map(|v| v >= 0.5)),
        Target::HdrPaperWhite => clancy_gpu::hdr::ask_paper_white(value.map(|v| v as f32)),
        Target::HdrPeakNits => clancy_gpu::hdr::ask_max_nits(value.map(|v| v as f32)),
        Target::HudPlacement => clancy_gpu::hud_layout::ask_placement(value.unwrap_or(0.0)),
        Target::HudScale => clancy_gpu::hud_layout::ask_scale(value.unwrap_or(1.0)),
        Target::UltrawideMenus => clancy_gpu::hud_layout::ask_wide_menus(value),
        Target::FrameGenerator => clancy_gpu::dlssfg::ask_generator(value.map(|v| v as u32)),
        Target::TextureDetail => clancy_gpu::cardmem::ask_texture_drop(value.unwrap_or(0.0) as u32),
        Target::NvapiCvv => clancy_gpu::nvapi::ask(value.is_some_and(|v| v >= 0.5)),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        Target::WeatherFix => crate::weather::set(value.map(|v| v >= 0.5)),
        Target::RainFix => crate::rain::set(value.map(|v| v >= 0.5)),
        Target::GiAfterUltra => crate::gi_after_ultra::set(value.map(|v| v >= 0.5)),
        Target::Vignette | Target::FilmGrain | Target::LensFlares | Target::DepthOfField | Target::HeatHaze => {
            if let Some(effect) = screen_effect(target) {
                crate::screenfx::set(effect, screen_effect_left_out(value));
            }
        }
        Target::VSync => clancy_gpu::set_vsync(value == Some(1.0)),
        Target::Fov(view) => crate::fov::set(view, value.map(|v| v as f32)),
        Target::Crowd => crate::population::set_crowd(value.map_or(1.0, |v| v as f32)),
        Target::Traffic => crate::population::set_traffic(value.map_or(1.0, |v| v as f32)),
        Target::Language => {
            const LANG_TAGS: [&str; 11] =
                ["en", "de", "fr", "pl", "tr", "zh-CN", "zh-TW", "es", "pt-BR", "ru", "it"];
            let tag = match value {
                Some(v) if v >= 0.0 => LANG_TAGS.get(v as usize).copied(),
                _ => None,
            };
            clancy_core::i18n::set_language(tag);
        }
        Target::Field { .. } | Target::OutputSize { .. } => {}
    }
}

fn display_choice(target: Target, text: &str) -> String {
    if target == Target::Language {
        return clancy_core::i18n::language_name(text).unwrap_or(text).to_owned();
    }
    let key = match text {
        "off" => Some("menu.choice.off"),
        "on" => Some("menu.choice.on"),
        "low" => Some("menu.choice.low"),
        "medium" => Some("menu.choice.medium"),
        "high" => Some("menu.choice.high"),
        "ultra" => Some("menu.choice.ultra"),
        "native" => Some("menu.choice.native"),
        "ultra quality" => Some("menu.choice.ultra_quality"),
        "quality" => Some("menu.choice.quality"),
        "balanced" => Some("menu.choice.balanced"),
        "performance" => Some("menu.choice.performance"),
        "ultra performance" => Some("menu.choice.ultra_performance"),
        "boost" => Some("menu.choice.boost"),
        "full" => Some("menu.choice.full"),
        "1 level down" => Some("menu.choice.1_level_down"),
        "2 levels down" => Some("menu.choice.2_levels_down"),
        "auto" => Some("menu.choice.auto"),
        "centered" => Some("menu.choice.centered"),
        "screen edges" => Some("menu.choice.screen_edges"),
        "int8" => Some("menu.choice.fsr4_int8"),
        "int8-rdna2" => Some("menu.choice.fsr4_int8_rdna2"),
        "lite" => Some("menu.choice.fsr4_lite"),
        "xess" if target == Target::FrameGenerator => Some("menu.choice.xess"),
        "notch" => Some("menu.choice.stabilise_notch"),
        "temporal" => Some("menu.choice.stabilise_temporal"),
        _ => None,
    };
    key.map_or_else(|| text.to_owned(), |k| clancy_core::i18n::text(k).to_owned())
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    match target {
        Target::Reflex => clancy_gpu::reflex::status(),
        Target::ReflexWarp => clancy_gpu::latewarp::status(),
        Target::AntiLag2 => clancy_gpu::antilag::status(),
        Target::FrameGeneration => clancy_gpu::dlssfg::status(),
        Target::Upscaler | Target::UpscalerScale => clancy_gpu::dlss::status(),
        Target::DlssRr => clancy_gpu::dlssd::status(),
        Target::FsrRayRegen => clancy_gpu::rayregen::status(),
        Target::NeuralRendering => clancy_gpu::nrnet::status(),
        Target::Fsr4Model => clancy_gpu::fsr::fsr4_model_status(),
        Target::DlssStabilise => clancy_gpu::stabilise::status(),
        Target::Sharpening => clancy_gpu::sharpen::status(),
        Target::Exposure => clancy_gpu::planes::exposure_status(),
        Target::HudPlacement | Target::HudScale => clancy_gpu::hud_layout::hud_rows_status(),
        Target::UltrawideMenus => clancy_gpu::hud_layout::wide_menus_status(),
        Target::FrameGenerator => {
            let said = clancy_gpu::dlssfg::status();
            let hint = clancy_gpu::dlssfg::xess_hint();
            if said.is_empty() || hint.is_empty() { said + &hint } else { format!("{said} {hint}") }
        }
        Target::TextureDetail => clancy_gpu::cardmem::texture_drop_status(),
        Target::NvapiCvv => clancy_gpu::nvapi::status(),
        Target::WeatherFix => crate::weather::status(),
        Target::RainFix => crate::rain::status(),
        Target::GiAfterUltra => crate::gi_after_ultra::status(),
        Target::Language
        | Target::TitleDenoisers
        | Target::FirstPerson
        | Target::Vignette
        | Target::VSync
        | Target::FilmGrain
        | Target::LensFlares
        | Target::DepthOfField
        | Target::HeatHaze
        | Target::HdrOutput
        | Target::HdrPaperWhite
        | Target::HdrPeakNits
        | Target::Fov(_)
        | Target::Crowd
        | Target::Traffic
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

pub use display::{DisplayAtStart, DisplayFrom, at_start as display_mode_at_start};
pub use extra::{env_chooses, set_by_menu, shader_heap_is};

/// The menu's own file beside the settings file (`menu::menu_file`).
fn menu_path(settings: &Path) -> PathBuf {
    settings.with_file_name("menu_style.ini")
}

/// A settings file's text, decoded as `controls.ini` is
/// (`mouse::decode_controls`): UTF-16 by its byte order mark, else UTF-8
/// with any byte that is not (a code page's accented letter in a comment)
/// replaced, and without a leading byte order mark. Read as strict UTF-8,
/// such a file was refused whole: none of its values was used, and the
/// menu's next change wrote it anew from what it had, nothing.
fn read_text(path: &Path) -> std::io::Result<String> {
    let text = crate::modules::gameinput::mouse::decode_controls(&std::fs::read(path)?);
    Ok(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// The menu's own file as key and value.
fn menu_values(settings: &Path) -> std::collections::BTreeMap<String, String> {
    let text = read_text(&menu_path(settings)).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

/// A value of the menu's own file beside `settings`.
pub fn menu_value(settings: &Path, key: &str) -> Option<String> {
    menu_values(settings).remove(key)
}

/// Values of the menu's own file beside `settings`, for one pass over many keys (the start
/// options): the file is read and parsed at the first lookup and kept for the ones after,
/// rather than read anew for each key; a pass whose every key the environment or command
/// line already gives does not read it at all.
pub fn menu_reader(settings: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    let values = std::cell::LazyCell::new(move || menu_values(settings));
    move |key| values.get(key).cloned()
}

/// The settings file's keys that are the layer's own and no option of the
/// menu: `clancy run` reads them before the title starts ([`layer_value`]).
pub const LAYER_KEYS: &[&str] = &["pipeline_cache_dir", "keep_graphics_pipelines"];

/// The value of one of the layer's own keys ([`LAYER_KEYS`]) in the
/// settings file at `settings`, as written (its last line); none without
/// the file or the key.
pub fn layer_value(settings: &Path, key: &str) -> Option<String> {
    let text = read_text(settings).ok()?;
    // A value with a replaced byte (a folder named in a code page) names
    // no folder that is there: as if the key were not written.
    let value = layer_value_in(&text, key)?;
    if value.contains('\u{FFFD}') {
        tracing::warn!(
            "settings: {} `{key}` has a byte that is not text in UTF-8 or UTF-16, so it is not used",
            settings.display()
        );
        return None;
    }
    Some(value)
}

fn layer_value_in(text: &str, key: &str) -> Option<String> {
    let file = file::File::parse(text);
    let mut value = None;
    for e in file.entries() {
        if e.key == key {
            value = Some(e.value.to_owned());
        }
    }
    value
}

/// The frame generator and the frame generation count of the start, the variables' or else the settings file's at
/// `settings`, given to the layer before anything else reads them: whether Intel's XeSS swap chain is wanted is known
/// before a frame generation backend is picked (`clancy_gpu::slfg::prefer`). [`load`] gives them again.
pub fn frame_generation_at_start(settings: &Path) -> (Option<f64>, Option<f64>) {
    let text = read_text(settings).unwrap_or_default();
    let (generator, count) = frame_generation_in(&text, &|name| std::env::var(name).ok());
    clancy_gpu::dlssfg::ask_generator(generator.map(|v| v as u32));
    clancy_gpu::dlssfg::ask(count.unwrap_or(0.0) as u32);
    (generator, count)
}

fn frame_generation_in(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> (Option<f64>, Option<f64>) {
    let file = file::File::parse(text);
    let value = |key: &str| {
        let def = SETTINGS.iter().find(|s| s.key == key).expect("a setting of that key");
        if let Some((_, v)) = env_with(def, def.env.expect("a variable"), lookup) {
            return Some(v);
        }
        let last = file.entries().filter(|e| e.key == key).last()?;
        parse(def, last.value).flatten().map(|i| def.choices[i].value)
    };
    (value("frame_generator"), value("frame_generation"))
}

/// Every option of the settings file at `settings` with its value as kept: the choice its last
/// line names, as the option lists it, or `default` for an option the file leaves out or gives
/// a value the option does not take (as the menu reads it, an old key as its current one). For
/// a run's record (`clancy benchmark`).
pub fn kept_values(settings: &Path) -> Vec<(&'static str, String)> {
    let text = read_text(settings).unwrap_or_default();
    kept_values_in(&text)
}

fn kept_values_in(text: &str) -> Vec<(&'static str, String)> {
    let file = file::File::parse(text);
    let mut last: std::collections::HashMap<&str, &str> = Default::default();
    for e in file.entries() {
        last.insert(e.key, e.value);
    }
    SETTINGS
        .iter()
        .map(|s| {
            let kept = last.get(s.key).and_then(|v| parse(s, v)).flatten();
            (s.key, kept.map_or_else(|| "default".to_owned(), |i| s.choices[i].text.to_owned()))
        })
        .collect()
}

/// The options a variable fixes, of those `lookup` has: the option's key, the variable's name
/// and the value as the option lists it (`CLANCY_FRAME_GENERATION=0` is `off`), or as a number
/// or a size where it is none of the listed ones. A value the option does not take fixes
/// nothing, as when the title runs. For a run's record (`clancy benchmark`).
pub fn fixed_by_variables(lookup: &dyn Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str, String)> {
    SETTINGS
        .iter()
        .filter_map(|s| {
            let var = s.env?;
            let (_, value) = env_with(s, var, lookup)?;
            let text = match s.choices.iter().find(|c| (c.value - value).abs() < 1e-4) {
                Some(c) => c.text.to_owned(),
                None if matches!(s.target, Target::OutputSize { .. }) => {
                    let (w, h) = clancy_game::settings::size_of(value);
                    format!("{w}x{h}")
                }
                None if s.target == Target::Language => "default".to_owned(),
                None => value.to_string(),
            };
            Some((s.key, var, text))
        })
        .collect()
}

/// Whether [`write_values`] would take `values`: the keys and values it would refuse.
pub fn check_values(values: &[(String, String)]) -> Result<(), String> {
    with_values("", values).map(|_| ())
}

/// Writes `values` (an option's key and a value it takes, or `default`) into the settings file
/// at `settings`, each on its key's line as the menu writes it, every comment kept; a file that
/// is not there is made. Each is checked first: with a key or a value the options do not have,
/// nothing is written and the error names them.
pub fn write_values(settings: &Path, values: &[(String, String)]) -> Result<(), String> {
    let text = match read_text(settings) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", settings.display())),
    };
    let text = with_values(&text, values)?;
    std::fs::write(settings, text).map_err(|e| format!("{}: {e}", settings.display()))
}

fn with_values(text: &str, values: &[(String, String)]) -> Result<String, String> {
    let mut file = file::File::parse(text);
    let mut wrong = Vec::new();
    let mut picked = Vec::new();
    for (key, value) in values {
        let key = key.trim();
        let key = clancy_game::settings::renamed_key(key).unwrap_or(key);
        match SETTINGS.iter().find(|s| s.key == key) {
            None => wrong.push(format!("{key}: no such option")),
            Some(s) => match parse(s, value.trim()) {
                None => wrong.push(format!("{key}: no value {value}")),
                Some(pick) => picked.push((s, pick.map_or("default", |i| s.choices[i].text))),
            },
        }
    }
    if !wrong.is_empty() {
        return Err(wrong.join("; "));
    }
    for (s, value) in picked {
        file.set(s.key, value, s.page);
    }
    Ok(file.text())
}

#[cfg(test)]
mod kept_tests {
    use super::{SETTINGS, check_values, fixed_by_variables, kept_values_in, with_values};

    fn value(kept: &[(&str, String)], key: &str) -> String {
        kept.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap()
    }

    #[test]
    fn every_option_is_read_with_its_last_value_or_default() {
        let text = "[picture]\nupscaler = FSR\nupscaler = dlss ; mine\nupscaler_mode = quality\nframe_rate = 7\n";
        let kept = kept_values_in(text);
        assert_eq!(kept.len(), SETTINGS.len());
        assert_eq!(value(&kept, "upscaler"), "dlss");
        assert_eq!(value(&kept, "upscaler_mode"), "quality");
        // A value the option does not take, and a key left out.
        assert_eq!(value(&kept, "frame_rate"), "default");
        assert_eq!(value(&kept, "global_illumination_quality"), "default");
    }

    #[test]
    fn what_a_variable_fixes_is_said_as_the_option_lists_it() {
        let fixed = fixed_by_variables(&|name| {
            Some(match name {
                "CLANCY_FRAME_GENERATION" => "0".to_owned(),
                "CLANCY_UPSCALER" => "FSR".to_owned(),
                "CLANCY_UPSCALER_SCALE" => "0.5".to_owned(),
                "CLANCY_FRAME_RATE" => " 75 ".to_owned(),
                "CLANCY_RESOLUTION" => "2560x1600".to_owned(),
                "CLANCY_TEXTURE_DETAIL" => "nine".to_owned(),
                _ => return None,
            })
        });
        let value = |key: &str| fixed.iter().find(|f| f.0 == key).map(|f| f.2.as_str());
        assert_eq!(value("frame_generation"), Some("off"));
        assert_eq!(value("upscaler"), Some("fsr"));
        assert_eq!(value("upscaler_mode"), Some("performance"));
        assert_eq!(value("frame_rate"), Some("75"));
        assert_eq!(value("resolution"), Some("2560x1600"));
        // Not a value of the option: the title does not take it either.
        assert_eq!(value("texture_detail"), None);
        assert_eq!(fixed.len(), 5);
        let two = fixed_by_variables(&|name| (name == "CLANCY_FRAME_GENERATION").then(|| "2".to_owned()));
        assert_eq!(two, [("frame_generation", "CLANCY_FRAME_GENERATION", "2x".to_owned())]);
    }

    #[test]
    fn values_are_written_on_their_lines_or_refused_together() {
        let text = "; mine\n[picture]\nupscaler_mode = native ; kept\n";
        let out = with_values(
            text,
            &[("upscaler_mode".into(), "Balanced".into()), ("global_illumination_quality".into(), "default".into())],
        )
        .unwrap();
        assert!(out.starts_with("; mine\n[picture]\nupscaler_mode = balanced ; kept\n"), "{out}");
        let kept = kept_values_in(&out);
        assert_eq!(value(&kept, "upscaler_mode"), "balanced");
        assert_eq!(value(&kept, "global_illumination_quality"), "default");
        let err = with_values(text, &[("upscaler_mode".into(), "huge".into()), ("nothing".into(), "1".into())]).unwrap_err();
        assert!(check_values(&[("upscaler_mode".into(), "huge".into())]).is_err());
        assert!(check_values(&[("upscaler_mode".into(), "quality".into())]).is_ok());
        assert!(err.contains("upscaler_mode: no value huge") && err.contains("nothing: no such option"), "{err}");
    }
}

#[cfg(test)]
mod layer_tests {
    use super::{LAYER_KEYS, SETTINGS, file, layer_value, layer_value_in, menu_reader, menu_value};

    /// A reader takes the file as it is at its first lookup and keeps it; the next reader
    /// reads it again.
    #[test]
    fn a_menu_reader_reads_the_file_at_its_first_lookup_and_keeps_it() {
        let dir = std::env::temp_dir().join(format!("clancy-menu-reader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (settings, menu) = (dir.join("settings.ini"), dir.join("menu_style.ini"));
        std::fs::write(&menu, "controls = pad\n").unwrap();
        let value = menu_reader(&settings);
        std::fs::write(&menu, "controls = mnk\nstream_budget = 512\n").unwrap();
        let controls = value("controls");
        std::fs::write(&menu, "stream_budget = 1024\n").unwrap();
        let (budget, missing) = (value("stream_budget"), value("card_budget"));
        let next = menu_reader(&settings)("stream_budget");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(controls.as_deref(), Some("mnk"));
        assert_eq!(budget.as_deref(), Some("512"));
        assert_eq!(missing, None);
        assert_eq!(next.as_deref(), Some("1024"));
    }

    #[test]
    fn a_layer_key_is_read_as_written_whatever_its_section() {
        let text = "[picture]\nresolution = default\n\n[layer]\npipeline_cache_dir = D:\\clancy cache\\pipelines ; mine\n";
        assert_eq!(layer_value_in(text, "pipeline_cache_dir").as_deref(), Some(r"D:\clancy cache\pipelines"));
    }

    #[test]
    fn the_last_line_of_a_layer_key_counts_and_a_missing_key_is_none() {
        let text = "pipeline_cache_dir = D:\\a\npipeline_cache_dir = default\n";
        assert_eq!(layer_value_in(text, "pipeline_cache_dir").as_deref(), Some("default"));
        assert_eq!(layer_value_in("[picture]\n", "pipeline_cache_dir"), None);
    }

    /// A settings file saved as UTF-16 (PowerShell 5's `>` and `Out-File`,
    /// Notepad's "Unicode") or with one code-page byte (an accented comment
    /// saved as ANSI) is read, as `controls.ini` is; a value with a byte
    /// that is not UTF-8 is taken as not written.
    #[test]
    fn a_settings_file_that_is_not_utf8_is_read() {
        let dir = std::env::temp_dir().join(format!("clancy-settings-text-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let settings = dir.join("settings.ini");
        let utf16 = |text: &str| {
            let mut bytes = vec![0xFF, 0xFE];
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            bytes
        };

        let text = "keep_graphics_pipelines = 0\r\npipeline_cache_dir = D:\\cache\r\n";
        std::fs::write(&settings, utf16(text)).unwrap();
        let from_utf16 = (
            layer_value(&settings, "keep_graphics_pipelines"),
            layer_value(&settings, "pipeline_cache_dir"),
        );

        std::fs::write(&settings, b"; r\xE9glages\npipeline_cache_dir = D:\\cache\n").unwrap();
        let beside_a_code_page_comment = layer_value(&settings, "pipeline_cache_dir");

        std::fs::write(&settings, b"pipeline_cache_dir = D:\\cach\xE9\n").unwrap();
        let a_code_page_path = layer_value(&settings, "pipeline_cache_dir");

        std::fs::write(dir.join("menu_style.ini"), utf16("console = series-s\n")).unwrap();
        let menu = menu_value(&settings, "console");

        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(from_utf16, (Some("0".to_owned()), Some(r"D:\cache".to_owned())));
        assert_eq!(beside_a_code_page_comment.as_deref(), Some(r"D:\cache"));
        assert_eq!(a_code_page_path, None);
        assert_eq!(menu.as_deref(), Some("series-s"));
    }

    #[test]
    fn layer_keys_are_no_menu_options_and_the_default_file_has_each() {
        let text = file::default_text();
        for key in LAYER_KEYS {
            assert!(SETTINGS.iter().all(|s| s.key != *key), "{key} is also an option");
            assert_eq!(layer_value_in(&text, key).as_deref(), Some("default"), "{key}");
        }
    }
}

/// The console chosen in the settings menu for the next start: true for
/// Series S, false for Series X, none if not chosen.
pub fn chosen_console(settings: &Path) -> Option<bool> {
    match menu_value(settings, "console")?.as_str() {
        "series-s" => Some(true),
        "series-x" => Some(false),
        _ => None,
    }
}

static CONSOLE_FROM_COMMAND_LINE: AtomicBool = AtomicBool::new(false);

/// Whether the command line chose the console (the menu's choice is then
/// not used).
pub fn console_from_command_line(given: bool) {
    CONSOLE_FROM_COMMAND_LINE.store(given, Ordering::Relaxed);
}

/// Writes the file's text, through a new file put in its place.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("ini.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs.
/// Returns the explicitly requested output resolution `(width, height)` from
/// `CLANCY_RESOLUTION` or `settings.ini`, or `None` when left at default.
pub fn requested_resolution() -> Option<(u32, u32)> {
    let guard = state();
    let s = guard.as_ref()?;
    for o in &s.opts {
        if matches!(o.def.target, Target::OutputSize { .. }) {
            let val = o
                .env
                .as_ref()
                .map(|(_, v)| *v)
                .or_else(|| o.running.map(|i| o.def.choices[i].value));
            if let Some(v) = val {
                return Some(size_of(v));
            }
        }
    }
    None
}

pub fn load(path: PathBuf) {
    let text = match read_text(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = file::default_text();
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    // Read lossily: a menu change saves the file as UTF-8, and such a byte
    // stays U+FFFD from then on, so say where it is while it can be fixed.
    for (i, line) in text.lines().enumerate() {
        if line.contains('\u{FFFD}') {
            tracing::warn!(
                "settings: {} line {}: a byte that is not text in UTF-8 or UTF-16, read as U+FFFD (a change in the menu saves it that way)",
                path.display(),
                i + 1
            );
        }
    }
    let file = file::File::parse(&text);
    let mut opts: Vec<Opt> = SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: env(def),
        })
        .collect();
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    for e in file.entries() {
        // Read by `clancy run` before the title starts.
        if LAYER_KEYS.contains(&e.key) {
            continue;
        }
        // The old borderless option, moved by `clancy run` to the display-mode row
        // (`display::at_start`); left here only where the file could not be written.
        if e.key == display::OLD_OPTION {
            continue;
        }
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    for o in &mut opts {
        o.running = o.wanted;
        if o.def.target != Target::Language || o.written().is_some() {
            ours(o.def.target, o.written());
        }
    }
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, o.def.env.unwrap_or_default()))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            format!(
                "every option at default (the title's own values; the frame-rate cap is {})",
                clancy_game::settings::DEFAULT_FRAME_RATE
            )
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.len(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts.iter().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        if let Some(value) = o.written() {
            let (width, height) = size_of(value);
            clancy_gpu::set_present_size(width, height);
        }
        let given = match (&o.env, o.running) {
            (Some((_, v)), _) => format!("{} from {}", o.number(*v), o.def.env.unwrap_or_default()),
            (None, Some(i)) => format!("{} from {}", o.def.choices[i].text, path.display()),
            (None, None) => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    *state() = Some(State {
        path,
        file,
        opts,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
    });
    script::start();
    clancy_gpu::on_alt_enter(alt_enter_switched);
    #[cfg(windows)]
    {
        clancy_gpu::on_presenter_message(Some(
            crate::modules::gameinput::mouse::handle_window_message,
        ));
    }
}

/// Alt+Enter switched the window, on the window's thread (`clancy_gpu::on_alt_enter`).
fn alt_enter_switched(borderless: bool) {
    if let Some(s) = state().as_mut() {
        extra::alt_enter_switched(s, borderless);
    }
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    LIVE.store(live, Ordering::Relaxed);
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        clancy_gpu::on_report(count::report);
    }
}

/// Whether the title's update's condition is hooked: a change made while
/// the title runs takes effect at once, and [`asking`] (with the LOD
/// scale's hold in it) runs every frame.
pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Where the title keeps its world LOD scale, in the image
/// (`clancy_game::hooks::LodScale`).
pub fn lod_scale_at(at: usize) {
    LOD_SCALE_AT.store(at, Ordering::Relaxed);
}

/// The value the [`LOD_KEY`] option asks this run for, `None` for the
/// title's own: as much of it as the hold needs (`0` = nothing asked).
fn lod_want(want: Option<f64>) {
    LOD_WANT.store(want.map_or(0, |v| (v as f32).to_bits()), Ordering::Relaxed);
}

/// One look at the title's world LOD scale and its correction: the value
/// found before the write, when it wrote. Nothing is touched while nothing
/// is asked for, and an equal value is not written again.
fn lod_hold(want: u32, at: usize) -> Option<u32> {
    if want == 0 || at == 0 {
        return None;
    }
    // SAFETY: the global the table names, in the image at `at` (the caller
    // stored the table's RVA plus the base, before the title ran): a f32,
    // read and written here as the u32 the title's own store makes it.
    let was = unsafe { (at as *const u32).read_volatile() };
    if was == want {
        return None;
    }
    // SAFETY: as above; the same width and alignment the title stores it
    // with.
    unsafe { (at as *mut u32).write_volatile(want) };
    Some(was)
}

/// Whether a correction may be said: sixteen lines a run, then silence.
fn lod_say(said: &AtomicU8) -> bool {
    let n = said.load(Ordering::Relaxed);
    if n >= 16 {
        return false;
    }
    said.store(n + 1, Ordering::Relaxed);
    true
}

/// One hold of the title's world LOD scale: what the [`LOD_KEY`] option
/// asked for is put back whenever the title has replaced it (its LOD
/// start-up stores 1.0 at +0x1df504d, a subsystem init 0.0 at +0x5c7c855,
/// and the per-frame consumer divides by it, so 0.0 is worse than 1.0).
///
/// Called at the entry of the settings manager update's condition, which
/// the title asks every frame in the world, so the correction lands before
/// the next frame; from a thread's loop when that condition is not watched
/// (no hook of it in this build).
pub fn lod_scale_once() {
    let want = LOD_WANT.load(Ordering::Relaxed);
    let Some(was) = lod_hold(want, LOD_SCALE_AT.load(Ordering::Relaxed)) else {
        return;
    };
    if lod_say(&LOD_SAID) {
        tracing::info!(
            "settings: object detail distance put back to {} (the title's LOD start-up stored {})",
            f32::from_bits(want),
            f32::from_bits(was)
        );
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use clancy_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize { width_at, height_at } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
            Target::UpscalerScale
            | Target::Reflex
            | Target::ReflexWarp
            | Target::AntiLag2
            | Target::Upscaler
            | Target::DlssRr
            | Target::FsrRayRegen
            | Target::NeuralRendering
            | Target::Fsr4Model
            | Target::DlssStabilise
            | Target::TitleDenoisers
            | Target::Sharpening
            | Target::HudPlacement
            | Target::HudScale
            | Target::UltrawideMenus
            | Target::Exposure
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::WeatherFix
            | Target::RainFix
            | Target::GiAfterUltra
            | Target::NvapiCvv
            | Target::FirstPerson
            | Target::Vignette
            | Target::VSync
            | Target::FilmGrain
            | Target::LensFlares
            | Target::DepthOfField
            | Target::HeatHaze
            | Target::HdrOutput
            | Target::HdrPaperWhite
            | Target::HdrPeakNits
            | Target::Fov(_)
            | Target::Crowd
            | Target::Traffic
            | Target::Language => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize { width_at, height_at } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
                // When rendering 16:9 below 4K (e.g. 2560x1440 or 1920x1080 on Series X), enable
                // the title's legacy 4K UI layout flag (+0x638) and size (+0x63C/+0x640) so
                // HUD/menus scale properly and match the patched UI memory pool (Issues #7, #14).
                // For non-16:9 ultrawide outputs (e.g. 3440x1440), keep the single-plane UI so
                // the ultrawide UI-root scaling patches preserve native 21:9 HUD proportions.
                let is_non_16_9 = h > 0 && ((f64::from(w) / f64::from(h)) - (16.0 / 9.0)).abs() > 0.02;
                if (w, h) != (3840, 2160) && !is_non_16_9 {
                    write(block, 0x638, Kind::Bool, 1.0);
                    let active = if clancy_gpu::hud_layout::virtual_hud() {
                        clancy_gpu::hud_layout::active_virtual_size()
                    } else {
                        None
                    };
                    let legacy = legacy_ui_size(active);
                    write(block, 0x63C, Kind::U32, f64::from(legacy.0));
                    write(block, 0x640, Kind::U32, f64::from(legacy.1));
                }
            }
            Target::UpscalerScale
            | Target::Reflex
            | Target::ReflexWarp
            | Target::AntiLag2
            | Target::Upscaler
            | Target::DlssRr
            | Target::FsrRayRegen
            | Target::NeuralRendering
            | Target::Fsr4Model
            | Target::DlssStabilise
            | Target::TitleDenoisers
            | Target::Sharpening
            | Target::HudPlacement
            | Target::HudScale
            | Target::UltrawideMenus
            | Target::Exposure
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::WeatherFix
            | Target::RainFix
            | Target::GiAfterUltra
            | Target::NvapiCvv
            | Target::FirstPerson
            | Target::Vignette
            | Target::VSync
            | Target::FilmGrain
            | Target::LensFlares
            | Target::DepthOfField
            | Target::HeatHaze
            | Target::HdrOutput
            | Target::HdrPaperWhite
            | Target::HdrPeakNits
            | Target::Fov(_)
            | Target::Crowd
            | Target::Traffic
            | Target::Language => {}
        }
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    let mut ours = Vec::new();
    let mut own = Vec::new();
    for o in &mut s.opts {
        if o.def.key == LOD_KEY {
            lod_want(o.written());
        }
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        if first {
            own.push((o.def.key, o.number(was)));
        }
        let mut effective = o.written();
        let mut raised = None;
        if o.def.key == TEXTURE_DISTANCE_KEY && o.env.is_none() && effective.is_none_or(|v| v == 1.0) {
            raised = raised_texture_distance();
            effective = raised.or(effective);
        }
        if o.def.key == "frame_rate" {
            // The cap the block takes: the frame clock follows it (120 and
            // 240 need a faster clock than the 60 Hz the title asks for).
            clancy_gpu::frame::setting_rate(effective.unwrap_or(was) as u32);
        }
        if o.def.key == "texture_upgrades_a_frame" {
            // What the block takes, for the minute's streaming figures.
            clancy_gpu::cardmem::texture_upgrades_setting(effective.unwrap_or(was) as u32, effective.is_some());
        }
        match effective {
            None => o.title = Some(was),
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("CLANCY_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (CLANCY_FRAME_RATE)"
                    );
                }
            }
        }
        if let Some(v) = raised {
            TEXTURE_DISTANCE_APPLIED.store(true, Ordering::Release);
            texture_distance_said(v);
        }
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
        println!("{}", title_values_line(&own));
    }
}

/// The line of the title's own value of every option at its first apply,
/// `key=value` in the options' order, for a launcher to show as "the
/// game's value". The separator is `", "`; a choice word may hold spaces
/// ("ultra performance") but none holds the separator, so a reader splits
/// on it.
fn title_values_line(pairs: &[(&str, String)]) -> String {
    let list: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("settings       the title's own values: {}", list.join(", "))
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`clancy_game::settings::When::Reset`).
///
/// The frame's ask is also where the world LOD scale is held
/// ([`lod_scale_once`]): every frame, whichever way the hand-over ends, so
/// a frame that hands nothing over still corrects the scale the title's
/// LOD start-up or its subsystem init has replaced; and after it, so the
/// frame that hands over a change of [`LOD_KEY`] holds the new value, not
/// the one it replaces.
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    queue_texture_distance();
    // SAFETY: the caller's.
    unsafe { hand_over(manager) };
    lod_scale_once();
}

/// [`asking`]'s hand-over of a waiting change to the manager's set.
///
/// # Safety
/// As [`asking`].
unsafe fn hand_over(manager: usize) {
    #[cfg(feature = "diagnostics")]
    count::asked();
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    // The frame-rate cap handed over, for the frame clock ([`clancy_gpu::frame::setting_rate`]).
    let mut cap = None;
    let raise = TEXTURE_DISTANCE_WAITING.swap(false, Ordering::AcqRel);
    let mut raised = None;
    for o in &mut s.opts {
        // The AMD texture distance the applies before the device missed
        // ([`queue_texture_distance`]), unless the user changed it since.
        if raise
            && o.def.key == TEXTURE_DISTANCE_KEY
            && o.queued.is_none()
            && o.env.is_none()
            && o.written().is_none_or(|v| v == 1.0)
            && let Some(v) = raised_texture_distance()
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
            raised = Some(v);
            continue;
        }
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        // The hold follows the change now: the set may take it as no change
        // (the title's block already held that value), and then no apply
        // ([`applying`]) follows to update it, e.g. `1` to `default` with the
        // title's own `1`.
        if o.def.key == LOD_KEY {
            lod_want(o.written());
        }
        if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or_else(|| o.default_number()).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
            if o.def.key == "frame_rate" {
                cap = Some(v as u32);
            }
        }
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    if given.is_empty() {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    #[cfg(feature = "diagnostics")]
    count::given(changed & 1 != 0);
    if let Some(rate) = cap {
        // The clock follows the cap at once: the title's own requests for its interval after a
        // change in the world came out as 33.3 ms (the cap of 30 it had) and the game stayed at 30.
        clancy_gpu::frame::setting_rate(rate);
    }
    if let Some(v) = raised {
        texture_distance_said(v);
    }
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed & 1 != 0 {
            ""
        } else {
            "; it took no change"
        }
    );
    drop(copy);
}

/// Resolves the legacy UI surface size (`+0x63C/+0x640`) for sub-4K outputs.
/// Only uses a virtual HUD layout when `ultrawide_output` actually installed one;
/// standard sub-4K Series X/S outputs (`2560x1440`, `1920x1080`, `1664x936`, `1280x720`)
/// use `(3840, 2160)` to match the patched UI memory pool.
fn legacy_ui_size(active_virtual: Option<(u32, u32)>) -> (u32, u32) {
    active_virtual.unwrap_or((3840, 2160))
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use clancy_game::settings::{BLOCK_SIZE, SETTINGS, Setting, Target, size_of};

    use super::{
        LOD_KEY, LOD_SCALE_AT, LOD_WANT, Opt, Pick, QUEUED, State, applying, asking, env, env_with, file, get,
        legacy_ui_size, lod_hold, lod_say, menu, parse, put, state, test_globals,
    };

    #[test]
    fn any_even_size_in_range_is_an_output_size() {
        assert_eq!(super::any_output_size("2560x1600"), Some((2560, 1600)));
        assert_eq!(super::any_output_size(" 5120 X 2160 "), Some((5120, 2160)));
        assert_eq!(super::any_output_size("7680x4320"), Some((7680, 4320)));
        assert_eq!(super::any_output_size("1279x720"), None);
        assert_eq!(super::any_output_size("640x360"), None);
        assert_eq!(super::any_output_size("8000x4320"), None);
        assert_eq!(super::any_output_size("2561x1440"), None);
        assert_eq!(super::any_output_size("auto"), None);
    }

    #[test]
    fn output_size_parses_exact_and_shorthand_presets() {
        let res = SETTINGS
            .iter()
            .find(|s| matches!(s.target, Target::OutputSize { .. }))
            .expect("resolution setting exists");
        let parsed_dims = |raw: &str| {
            parse(res, raw)
                .flatten()
                .map(|idx| size_of(res.choices[idx].value))
        };
        assert_eq!(parsed_dims("2560x1440"), Some((2560, 1440)));
        assert_eq!(parsed_dims("1440p"), Some((2560, 1440)));
        assert_eq!(parsed_dims("1080P"), Some((1920, 1080)));
        assert_eq!(parsed_dims("936p"), Some((1664, 936)));
        assert_eq!(parsed_dims("720p"), Some((1280, 720)));
        assert_eq!(parsed_dims("4k"), Some((3840, 2160)));
        assert_eq!(parsed_dims("2160p"), Some((3840, 2160)));
        assert_eq!(parse(res, "default"), Some(None));
        assert_eq!(parse(res, "800x600"), None);
    }

    #[test]
    fn legacy_ui_size_only_uses_active_virtual_hud() {
        assert_eq!(legacy_ui_size(None), (3840, 2160));
        assert_eq!(legacy_ui_size(Some((5160, 2160))), (5160, 2160));
    }

    /// The line of the title's own values: `key=value`, in order, split on
    /// `", "`.
    #[test]
    fn title_values_line_lists_every_pair_in_order() {
        let pairs = [
            ("taa", "high".to_owned()),
            ("resolution", "2560x1440".to_owned()),
            ("upscaler", "ultra performance".to_owned()),
        ];
        assert_eq!(
            super::title_values_line(&pairs),
            "settings       the title's own values: taa=high, resolution=2560x1440, upscaler=ultra performance"
        );
        assert!(super::title_values_line(&[]).ends_with("values: "));
    }

    /// The hold writes only when the title's value differs from what was
    /// asked for: a correction says its line once, an equal value and a run
    /// with nothing asked for are silent, and the log stops at sixteen.
    #[test]
    fn the_lod_hold_corrects_only_a_differing_value_and_says_it_sixteen_times() {
        let mut cell = 1.0f32.to_bits();
        let at = std::ptr::addr_of_mut!(cell) as usize;
        let read = || unsafe { (at as *const u32).read_volatile() };
        // The title's LOD start-up stored 1.0: the asked 2.0 goes back, once.
        assert_eq!(lod_hold(2.0f32.to_bits(), at), Some(1.0f32.to_bits()));
        assert_eq!(f32::from_bits(read()), 2.0);
        // Already the asked value: nothing written, nothing said.
        assert_eq!(lod_hold(2.0f32.to_bits(), at), None);
        // Nothing asked for: the title's own value stays as it is.
        assert_eq!(lod_hold(0, at), None);
        assert_eq!(f32::from_bits(read()), 2.0);
        // No global installed yet: nothing.
        assert_eq!(lod_hold(2.0f32.to_bits(), 0), None);
        let said = std::sync::atomic::AtomicU8::new(0);
        for i in 0..16 {
            assert!(lod_say(&said), "line {i}");
        }
        assert_eq!(said.load(Ordering::Relaxed), 16);
        assert!(!lod_say(&said), "sixteen lines a run");
        assert_eq!(said.load(Ordering::Relaxed), 16);
    }

    /// The option the LOD hold follows, and the index of its choice `text`.
    fn lod_setting() -> &'static Setting {
        SETTINGS.iter().find(|s| s.key == LOD_KEY).expect("the LOD hold's option exists")
    }

    fn lod_choice(text: &str) -> usize {
        lod_setting().choices.iter().position(|c| c.text == text).expect("a choice of it")
    }

    fn lod_opt(pick: Pick) -> Opt {
        Opt {
            def: lod_setting(),
            wanted: pick,
            running: pick,
            queued: None,
            title: None,
            env: None,
        }
    }

    fn install(opts: Vec<Opt>, manager: Option<&'static clancy_game::hooks::SettingsManager>) {
        *state() = Some(State {
            path: PathBuf::new(),
            file: file::File::parse(""),
            opts,
            menu: menu::Menu::default(),
            manager,
            live: manager.is_some(),
            applied: false,
        });
    }

    /// The LOD hold's globals as a test found them, put back however it
    /// ends (a panic included), so no other test sees its values.
    struct LodGlobals(u32, usize, bool);

    impl LodGlobals {
        fn save() -> Self {
            Self(
                LOD_WANT.load(Ordering::Relaxed),
                LOD_SCALE_AT.load(Ordering::Relaxed),
                QUEUED.load(Ordering::Relaxed),
            )
        }
    }

    impl Drop for LodGlobals {
        fn drop(&mut self) {
            LOD_WANT.store(self.0, Ordering::Relaxed);
            LOD_SCALE_AT.store(self.1, Ordering::Relaxed);
            QUEUED.store(self.2, Ordering::Relaxed);
            state().take();
        }
    }

    /// #2309 renamed `lod_scale` to `object_detail_distance`: the hold
    /// follows the option by that key, so the key must name an option of
    /// the title's block that carries a scale.
    #[test]
    fn the_lod_hold_follows_an_option_that_exists() {
        let s = lod_setting();
        assert_eq!(s.key, "object_detail_distance");
        assert!(s.target.in_block());
        for text in ["0.5", "0.75", "1"] {
            let _ = lod_choice(text);
        }
        assert!(SETTINGS.iter().all(|s| s.key != "lod_scale"), "the old key is back as an option");
    }

    /// The title's apply sets what the hold wants: the option's value when
    /// one is configured, nothing (`0`) at default.
    #[test]
    fn applying_sets_the_lod_want_from_object_detail_distance() {
        let _globals = test_globals();
        let _saved = LodGlobals::save();
        let want_after_apply = |pick: Pick| {
            install(vec![lod_opt(pick)], None);
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            unsafe { applying(copy.as_mut_ptr().cast::<u8>()) };
            state().take();
            LOD_WANT.load(Ordering::Relaxed)
        };
        LOD_WANT.store(0, Ordering::Relaxed);
        assert_eq!(want_after_apply(Some(lod_choice("0.75"))), 0.75f32.to_bits());
        assert_eq!(want_after_apply(None), 0, "default asks for nothing");
        assert_eq!(want_after_apply(Some(lod_choice("1"))), 1.0f32.to_bits());
    }

    /// Sets made by the fake manager's set ([`fake_set`]).
    static SETS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// The title's set as it answers when the block equals its current one:
    /// no change, so no apply follows.
    extern "system" fn fake_set(_manager: usize, _block: usize) -> u8 {
        SETS.fetch_add(1, Ordering::Relaxed);
        0
    }

    /// A live change of the option in the F10 menu, handed over at the
    /// manager's condition ([`asking`]), moves the hold at once and in the
    /// same frame, even when the title's set takes it as no change (no
    /// apply follows): 0.75 to 0.5, then 1 to default with the title's own
    /// value 1, which left the hold stuck at 1 before. A frame whose
    /// hand-over waits (the manager busy) still holds the value it had.
    #[test]
    fn a_live_change_moves_the_lod_hold_in_its_own_frame() {
        use clancy_game::hooks::{Function, SettingsManager};
        let _globals = test_globals();
        let _saved = LodGlobals::save();
        const NONE: Function = Function { rva: 0, entry: &[], rip_relative: &[] };
        let m: &'static SettingsManager = Box::leak(Box::new(SettingsManager {
            apply: NONE,
            update: NONE,
            needs_update: NONE,
            current_at: 16,
            pending_flag_at: 8,
            restart_flag_at: 9,
            set_slot: 0,
        }));
        // The manager: its vtable at +0, its flags at +8 and +9, its current
        // block from +16. Leaked, as the title's is never freed.
        type Set = extern "system" fn(usize, usize) -> u8;
        let vtable: &'static [usize; 1] = Box::leak(Box::new([fake_set as Set as usize]));
        let at = Box::leak(vec![0u128; 1 + BLOCK_SIZE.div_ceil(16)].into_boxed_slice()).as_mut_ptr()
            as usize;
        // SAFETY: the first word of our manager, aligned (u128s).
        unsafe { (at as *mut usize).write(vtable.as_ptr() as usize) };
        // SAFETY: the pending flag's byte of our manager.
        let busy = |on: bool| unsafe { ((at + 8) as *mut u8).write(u8::from(on)) };
        // The title's global, leaked: the hold may write it from any frame.
        let scale: &'static std::sync::atomic::AtomicU32 =
            Box::leak(Box::new(std::sync::atomic::AtomicU32::new(1.0f32.to_bits())));
        LOD_SCALE_AT.store(scale.as_ptr() as usize, Ordering::Relaxed);
        let held = || f32::from_bits(scale.load(Ordering::Relaxed));
        let want = || LOD_WANT.load(Ordering::Relaxed);
        let queue = |pick: Pick| {
            state().as_mut().unwrap().opts[0].queued = Some(pick);
            QUEUED.store(true, Ordering::Release);
        };
        let running = || state().as_ref().unwrap().opts[0].running;
        // SAFETY: our manager, laid out as `m` says.
        let frame = || unsafe { asking(at) };

        let mut opt = lod_opt(Some(lod_choice("0.75")));
        opt.title = Some(1.0);
        install(vec![opt], Some(m));
        QUEUED.store(false, Ordering::Release);
        super::lod_want(Some(0.75));
        // A frame with nothing to hand over still holds the scale.
        frame();
        assert_eq!(held(), 0.75);

        // 0.75 to 0.5 while the manager is busy: nothing handed over, the
        // old value held.
        queue(Some(lod_choice("0.5")));
        busy(true);
        scale.store(1.0f32.to_bits(), Ordering::Relaxed);
        frame();
        assert_eq!(held(), 0.75, "the hold runs on the frame that waits");
        assert_eq!(want(), 0.75f32.to_bits());
        assert!(QUEUED.load(Ordering::Acquire));
        // Then handed over: the new value held in that frame.
        busy(false);
        let sets = SETS.load(Ordering::Relaxed);
        frame();
        assert_eq!(SETS.load(Ordering::Relaxed), sets + 1, "handed to the set");
        assert!(!QUEUED.load(Ordering::Acquire));
        assert_eq!(running(), Some(lod_choice("0.5")));
        assert_eq!(want(), 0.5f32.to_bits());
        assert_eq!(held(), 0.5, "the transition frame holds the new value");

        // 0.5 to 1, then 1 to default, the title's own value 1: the set sees
        // no change, no apply follows, and the hold lets go.
        queue(Some(lod_choice("1")));
        frame();
        assert_eq!(want(), 1.0f32.to_bits());
        assert_eq!(held(), 1.0);
        queue(None);
        frame();
        assert_eq!(running(), None);
        assert_eq!(want(), 0, "default asks for nothing");
        // The title's own LOD start-up or init now has its way.
        scale.store(0.25f32.to_bits(), Ordering::Relaxed);
        frame();
        assert_eq!(held(), 0.25);
    }

    /// The block the fake manager's set ([`fake_set_cap`]) was given, as its frame-rate cap
    /// (`u32::MAX`: none yet).
    static CAP_GIVEN: AtomicU32 = AtomicU32::new(u32::MAX);

    /// The title's set as it takes a change: the cap of the block it is given is kept.
    extern "system" fn fake_set_cap(_manager: usize, block: usize) -> u8 {
        let cap = SETTINGS.iter().find(|s| s.key == "frame_rate").expect("setting exists");
        // SAFETY: the block `hand_over` made, BLOCK_SIZE bytes.
        let given = unsafe { get(block as *const u8, cap.target) };
        CAP_GIVEN.store(given.map_or(u32::MAX, |v| v as u32), Ordering::Relaxed);
        1
    }

    /// The frame-rate cap chosen in F10 while the game runs (the owner's smoke test of 22/12:
    /// the default 30, 120 chosen, the game stayed at 30): at once it is handed to the title's set
    /// with its number, the title's apply of that block keeps it (ours goes in, not the default's
    /// 30), the file F10 wrote holds it, and the next start reads it back and puts it in over a
    /// title that holds 30. Each value of the option, and the way back to default.
    #[test]
    fn the_cap_chosen_in_f10_is_handed_over_applied_and_kept_for_the_next_start() {
        use clancy_game::hooks::{Function, SettingsManager};
        let _globals = test_globals();
        let _saved = LodGlobals::save();
        const NONE: Function = Function { rva: 0, entry: &[], rip_relative: &[] };
        let m: &'static SettingsManager = Box::leak(Box::new(SettingsManager {
            apply: NONE,
            update: NONE,
            needs_update: NONE,
            current_at: 16,
            pending_flag_at: 8,
            restart_flag_at: 9,
            set_slot: 0,
        }));
        type Set = extern "system" fn(usize, usize) -> u8;
        let vtable: &'static [usize; 1] = Box::leak(Box::new([fake_set_cap as Set as usize]));
        let at = Box::leak(vec![0u128; 1 + BLOCK_SIZE.div_ceil(16)].into_boxed_slice()).as_mut_ptr() as usize;
        // SAFETY: the first word of our manager, aligned (u128s).
        unsafe { (at as *mut usize).write(vtable.as_ptr() as usize) };
        let cap = SETTINGS.iter().find(|s| s.key == "frame_rate").expect("setting exists");
        let choice = |text: &str| cap.choices.iter().position(|c| c.text == text).expect("a choice of it");
        // The title applies a block as it did: the block of the title holding `title`, ours in.
        let apply = |opt: Opt, title: f64| {
            install(vec![opt], None);
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            let block = copy.as_mut_ptr().cast::<u8>();
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            let after = unsafe {
                put(block, cap.target, title);
                applying(block);
                get(block, cap.target)
            };
            state().take();
            after
        };

        for (text, value) in [("60", 60.0), ("120", 120.0), ("240", 240.0), ("40", 40.0), ("30", 30.0)] {
            // The game runs at the default: the cap 30 is in the manager's current block.
            // SAFETY: our manager's current block, BLOCK_SIZE bytes from +16.
            unsafe { put((at + 16) as *mut u8, cap.target, 30.0) };
            let mut opt = Opt { def: cap, wanted: None, running: None, queued: None, title: Some(30.0), env: None };
            opt.title = Some(30.0);
            install(vec![opt], Some(m));
            CAP_GIVEN.store(u32::MAX, Ordering::Relaxed);
            QUEUED.store(false, Ordering::Release);
            // F10: the row to `text`.
            {
                let mut guard = state();
                menu::change(guard.as_mut().unwrap(), 0, Some(choice(text)));
            }
            assert!(QUEUED.load(Ordering::Acquire), "{text}: waits for the manager's condition");
            // SAFETY: our manager, laid out as `m` says.
            unsafe { asking(at) };
            assert_eq!(CAP_GIVEN.load(Ordering::Relaxed), value as u32, "{text}: what the title's set was given");
            assert!(!QUEUED.load(Ordering::Acquire), "{text}: handed over");
            // What the title then applies: the cap chosen, over the 30 of the block.
            let (running, written, file) = {
                let guard = state();
                let s = guard.as_ref().unwrap();
                (s.opts[0].running, s.opts[0].written(), s.file.text())
            };
            assert_eq!((running, written), (Some(choice(text)), Some(value)), "{text}");
            let kept = Opt { def: cap, wanted: running, running, queued: None, title: None, env: None };
            assert_eq!(apply(kept, 30.0), Some(value), "{text}: the title's apply keeps the cap");
            // Reopened: the file F10 wrote says it, and the start puts it in over the title's 30.
            let reread = file::File::parse(&file);
            let line = reread.entries().find(|e| e.key == "frame_rate").expect("F10 wrote the line");
            assert_eq!(line.value, text, "{text}: the file");
            let pick = parse(cap, line.value).expect("a value of the option");
            assert_eq!(pick, Some(choice(text)));
            let start = Opt { def: cap, wanted: pick, running: pick, queued: None, title: None, env: None };
            assert_eq!(start.written(), Some(value), "{text}: the next start");
            assert_eq!(apply(start, 30.0), Some(value), "{text}: the next start's apply");
        }

        // The way back: F10 to default is the layer's 30, not the title's saved value.
        // SAFETY: our manager's current block, BLOCK_SIZE bytes from +16.
        unsafe { put((at + 16) as *mut u8, cap.target, 120.0) };
        let opt = Opt { def: cap, wanted: Some(choice("120")), running: Some(choice("120")), queued: None, title: Some(60.0), env: None };
        install(vec![opt], Some(m));
        CAP_GIVEN.store(u32::MAX, Ordering::Relaxed);
        {
            let mut guard = state();
            menu::change(guard.as_mut().unwrap(), 0, None);
        }
        // SAFETY: our manager, laid out as `m` says.
        unsafe { asking(at) };
        assert_eq!(CAP_GIVEN.load(Ordering::Relaxed), 30, "default is 30, not the title's 60");
    }

    /// The title's first [`applying`] of a block holding its own `taa`:
    /// with `taa` at default the block keeps the title's value (nothing of
    /// ours goes in); an explicit 0, 1 or 2 is written over it. Either way
    /// the title's value is read first.
    #[test]
    fn taa_at_default_leaves_the_titles_value_untouched() {
        let _held = test_globals();
        let taa = SETTINGS
            .iter()
            .find(|s| s.key == "taa")
            .expect("setting exists");
        let values: Vec<f64> = taa.choices.iter().map(|c| c.value).collect();
        assert_eq!(values, [0.0, 1.0, 2.0]);
        // Non-zero title value (`1` or `2` depending on profile).
        const TITLE: f64 = 2.0;
        // With `taa` at `pick`: the block's `taa` after the apply, and the
        // title's value as read.
        let apply = |pick: Pick| {
            *state() = Some(State {
                path: PathBuf::new(),
                file: file::File::parse(""),
                opts: vec![Opt {
                    def: taa,
                    wanted: pick,
                    running: pick,
                    queued: None,
                    title: None,
                    env: None,
                }],
                menu: menu::Menu::default(),
                manager: None,
                live: false,
                applied: false,
            });
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            let block = copy.as_mut_ptr().cast::<u8>();
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            let after = unsafe {
                put(block, taa.target, TITLE);
                applying(block);
                get(block, taa.target)
            };
            let title = state().take().and_then(|s| s.opts[0].title);
            (after, title)
        };
        assert_eq!(apply(None), (Some(TITLE), Some(TITLE)));
        for (i, c) in taa.choices.iter().enumerate() {
            assert_eq!(apply(Some(i)), (Some(c.value), Some(TITLE)), "taa {}", c.text);
        }
    }

    /// The title's first [`applying`] of a block holding a frame-rate cap of its own (its saved
    /// settings: 60, say): with `frame_rate` at default the layer's 30 goes in over it (the
    /// title's value is read first, for the log and the launcher); a value chosen is written
    /// as chosen, and a variable's wins over both.
    #[test]
    fn the_frame_rate_cap_at_default_is_the_layers_30_over_the_titles_own() {
        let _held = test_globals();
        let cap = SETTINGS.iter().find(|s| s.key == "frame_rate").expect("setting exists");
        assert_eq!(cap.target.layer_default(), Some("30"));
        // With the cap at `pick` and the variable `env`: the block's cap after the apply, and
        // the title's value as read.
        let apply = |pick: Pick, env: Option<(String, f64)>, title: f64| {
            *state() = Some(State {
                path: PathBuf::new(),
                file: file::File::parse(""),
                opts: vec![Opt { def: cap, wanted: pick, running: pick, queued: None, title: None, env }],
                menu: menu::Menu::default(),
                manager: None,
                live: false,
                applied: false,
            });
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            let block = copy.as_mut_ptr().cast::<u8>();
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            let after = unsafe {
                put(block, cap.target, title);
                applying(block);
                get(block, cap.target)
            };
            let read = state().take().and_then(|s| s.opts[0].title);
            (after, read)
        };
        // Whatever the title's saved settings hold, at default it is 30.
        for title in [30.0, 40.0, 60.0, 120.0] {
            assert_eq!(apply(None, None, title), (Some(30.0), Some(title)), "the title's {title}");
        }
        // Chosen: each value of the option as it is.
        for (i, c) in cap.choices.iter().enumerate() {
            assert_eq!(apply(Some(i), None, 60.0), (Some(c.value), Some(60.0)), "frame_rate {}", c.text);
        }
        // A variable wins over the file's value and over the default.
        assert_eq!(apply(None, Some(("75".to_owned(), 75.0)), 60.0), (Some(75.0), Some(60.0)));
        assert_eq!(apply(Some(0), Some(("75".to_owned(), 75.0)), 60.0), (Some(75.0), Some(60.0)));
    }

    /// The default of the cap is told as the layer's own, in the log, the menu and the file's
    /// comments: `default (30)`, not the title's value.
    #[test]
    fn the_frame_rate_cap_default_is_named_as_30() {
        let cap = SETTINGS.iter().find(|s| s.key == "frame_rate").expect("setting exists");
        let opt = Opt { def: cap, wanted: None, running: None, queued: None, title: Some(60.0), env: None };
        assert_eq!(opt.text(None), "default (30)");
        assert_eq!(opt.written(), Some(30.0));
        assert_eq!(opt.default_number(), Some(30.0));
        // No other field of the title's, nor an option of the layer's, takes a number at default.
        for def in SETTINGS.iter().filter(|s| s.key != "frame_rate") {
            let other = Opt { def, wanted: None, running: None, queued: None, title: None, env: None };
            assert_eq!(other.default_number(), None, "{}", def.key);
            assert_eq!(other.written(), None, "{}", def.key);
        }
    }

    #[test]
    fn antilag2_takes_its_two_values_by_text_or_number() {
        let s = SETTINGS.iter().find(|s| s.key == "antilag2").expect("the anti-lag option");
        assert_eq!(parse(s, "off"), Some(Some(0)));
        assert_eq!(parse(s, "on"), Some(Some(1)));
        assert_eq!(parse(s, "0"), Some(Some(0)));
        assert_eq!(parse(s, "1"), Some(Some(1)));
        assert_eq!(parse(s, "boost"), None);
    }

    #[test]
    fn reflex_warp_takes_its_two_values_by_text_or_number() {
        let s = SETTINGS.iter().find(|s| s.key == "reflex_warp").expect("the reflex warp option");
        assert_eq!(parse(s, "off"), Some(Some(0)));
        assert_eq!(parse(s, "on"), Some(Some(1)));
        assert_eq!(parse(s, "0"), Some(Some(0)));
        assert_eq!(parse(s, "1"), Some(Some(1)));
        assert_eq!(parse(s, "boost"), None);
    }

    #[test]
    fn dlss_rr_takes_its_two_values_by_text_or_number() {
        let s = SETTINGS.iter().find(|s| s.key == "dlss_rr").expect("the dlss_rr option");
        assert_eq!(parse(s, "off"), Some(Some(0)));
        assert_eq!(parse(s, "on"), Some(Some(1)));
        assert_eq!(parse(s, "0"), Some(Some(0)));
        assert_eq!(parse(s, "1"), Some(Some(1)));
        assert_eq!(parse(s, "boost"), None);
        const VAR: &str = "CLANCY_TEST_DLSS_RR_SWITCH";
        for off in ["0", "off", " OFF ", "false", "no"] {
            assert_eq!(from_env("dlss_rr", VAR, off), Some(0.0), "{off:?}");
        }
        for on in ["1", "on", "True", " yes\t"] {
            assert_eq!(from_env("dlss_rr", VAR, on), Some(1.0), "{on:?}");
        }
        for junk in ["", "2", "boost"] {
            assert_eq!(from_env("dlss_rr", VAR, junk), None, "{junk:?}");
        }
    }

    #[test]
    fn fsr4_model_takes_the_variables_words_and_its_numbers_are_the_gpus() {
        let s = SETTINGS.iter().find(|s| s.key == "fsr4_model").expect("the FSR 4 model option");
        assert_eq!(s.env, Some("CLANCY_FSR4_MODEL"));
        assert!(matches!(s.when, clancy_game::settings::When::Start(_)), "taken once, when FSR is made ready");
        assert_eq!(parse(s, "default"), Some(None));
        assert_eq!(parse(s, "int8"), Some(Some(0)));
        assert_eq!(parse(s, "INT8-RDNA2"), Some(Some(1)));
        assert_eq!(parse(s, "lite"), Some(Some(2)));
        assert_eq!(parse(s, "fp8"), None);
        const VAR: &str = "CLANCY_TEST_FSR4_MODEL";
        for (text, v) in [("auto", 0.0), (" Default ", 0.0), ("int8", 1.0), ("rdna2", 2.0), ("int8-rdna2", 2.0), (" LITE ", 3.0), ("int8-lite", 3.0)] {
            assert_eq!(from_env("fsr4_model", VAR, text), Some(v), "{text:?}");
        }
        for junk in ["", "fp8", "4", "on"] {
            assert_eq!(from_env("fsr4_model", VAR, junk), None, "{junk:?}");
        }
        // Each choice's number is the one the variable's same word gives.
        for c in s.choices {
            assert_eq!(super::fsr4_model_value(c.text), Some(c.value), "{}", c.text);
        }
    }

    #[test]
    fn title_denoisers_takes_its_four_values_and_env() {
        let s = SETTINGS.iter().find(|s| s.key == "title_denoisers").expect("the title_denoisers option");
        assert_eq!(parse(s, "on"), Some(Some(0)));
        assert_eq!(parse(s, "reflections"), Some(Some(1)));
        assert_eq!(parse(s, "reflections raw"), Some(Some(2)));
        assert_eq!(parse(s, "reflections_raw"), Some(Some(2)));
        assert_eq!(parse(s, "reflections-raw"), Some(Some(2)));
        assert_eq!(parse(s, "off"), Some(Some(3)));
        assert_eq!(parse(s, "default"), Some(None));
        assert_eq!(parse(s, "boost"), None);
        const VAR: &str = "CLANCY_TEST_TITLE_DENOISERS";
        for on in ["on", " ON ", "1", "true", "yes"] {
            assert_eq!(from_env("title_denoisers", VAR, on), Some(0.0), "{on:?}");
        }
        assert_eq!(from_env("title_denoisers", VAR, " reflections "), Some(1.0));
        for raw in ["reflections_raw", "reflections raw", " REFLECTIONS-RAW "] {
            assert_eq!(from_env("title_denoisers", VAR, raw), Some(2.0), "{raw:?}");
        }
        for off in ["off", " OFF ", "0", "false", "no"] {
            assert_eq!(from_env("title_denoisers", VAR, off), Some(3.0), "{off:?}");
        }
        for junk in ["", "2", "3", "boost"] {
            assert_eq!(from_env("title_denoisers", VAR, junk), None, "{junk:?}");
        }
    }

    /// Every option's variable keeps the warm manifest but those named here: one left in its
    /// identity makes a run that has it describe every pipeline again. An option added later is
    /// placed here or in the manifest's runtime list, by what reads it.
    #[test]
    fn every_option_s_variable_is_placed_for_the_warm_manifest() {
        const IN_THE_IDENTITY: [&str; 1] = ["CLANCY_HDR"];
        for var in SETTINGS.iter().filter_map(|s| s.env).filter(|v| v.starts_with("CLANCY_")) {
            assert_eq!(
                clancy_gpu::pipeline::keeps_warm_manifest(var),
                !IN_THE_IDENTITY.contains(&var),
                "{var}: placed otherwise for the warm manifest than listed here"
            );
        }
    }

    /// `upscaler_mode` read from a variable of its own, so no other test
    /// or the user's environment can race it.
    fn scale_from_env(value: &str) -> Option<(String, f64)> {
        const VAR: &str = "CLANCY_TEST_663_UPSCALER_SCALE";
        let def = SETTINGS
            .iter()
            .find(|s| s.target == Target::UpscalerScale)
            .unwrap();
        let s = Setting {
            env: Some(VAR),
            ..*def
        };
        // SAFETY: only this test reads or writes this variable.
        unsafe { std::env::set_var(VAR, value) };
        let got = env(&s);
        // SAFETY: as above.
        unsafe { std::env::remove_var(VAR) };
        got
    }

    /// The option `key` read from a variable of this test's own.
    fn from_env(key: &str, var: &'static str, value: &str) -> Option<f64> {
        let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
        assert!(def.env.is_some(), "{key} has no variable");
        let s = Setting { env: Some(var), ..*def };
        // SAFETY: only the one test that names this variable reads or writes it.
        unsafe { std::env::set_var(var, value) };
        let got = env(&s).map(|(_, v)| v);
        // SAFETY: as above.
        unsafe { std::env::remove_var(var) };
        got
    }

    #[test]
    fn the_sharpening_left_at_default_is_the_one_strength_the_menu_the_layer_and_the_file_name() {
        let def = SETTINGS.iter().find(|s| s.key == "upscaler_sharpening").expect("the option is there");
        let default = clancy_gpu::sharpen::DEFAULT;
        // The text the menu and the catalogue show for the default, and a value the file takes.
        assert_eq!(def.target.layer_default(), Some(default.to_string().as_str()));
        assert!(def.choices.iter().any(|c| c.value == default && c.text == default.to_string()));
        // What the layer asks when nothing was chosen, and when something was. No state of the
        // layer is touched: the menu's tests drive the same rows.
        assert_eq!(super::sharpening_asked(None), default);
        assert_eq!(super::sharpening_asked(Some(0.0)), 0.0);
        assert_eq!(super::sharpening_asked(Some(0.3)), 0.3);
    }

    #[test]
    fn every_screen_effect_is_left_in_at_default_and_out_only_when_asked_off() {
        use crate::screenfx::Effect;
        // Each option is the switch of its own effect, and every effect has one.
        let effects: Vec<_> = [Target::Vignette, Target::FilmGrain, Target::LensFlares, Target::DepthOfField, Target::HeatHaze]
            .into_iter()
            .map(|target| super::screen_effect(target).unwrap_or_else(|| panic!("{target:?} is no effect's switch")))
            .collect();
        assert_eq!(effects, Effect::ALL);
        assert_eq!(super::screen_effect(Target::VSync), None);
        // Left at default and on draw it as the title does; only off leaves it out. Pure: the
        // effects' own state is not touched, as the menu's tests drive the same rows.
        assert!(!super::screen_effect_left_out(None), "the default draws it as the title does");
        assert!(!super::screen_effect_left_out(Some(1.0)), "on draws it");
        assert!(super::screen_effect_left_out(Some(0.0)), "off leaves it out");
    }

    #[test]
    fn the_effect_rows_and_motion_blur_have_no_variable() {
        for key in ["vignette", "film_grain", "lens_flares", "depth_of_field", "heat_haze", "motion_blur"] {
            let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
            assert_eq!(def.env, None, "{key}");
            assert!(env(def).is_none(), "{key}");
        }
    }

    #[test]
    fn the_hdr_switch_takes_off_and_on_from_its_variable() {
        {
            let key = "hdr";
            const VAR: &str = "CLANCY_TEST_CAMERA_SWITCH";
            for off in ["0", "off", " OFF ", "false", "no"] {
                assert_eq!(from_env(key, VAR, off), Some(0.0), "{key}={off:?}");
            }
            for on in ["1", "on", "True", " yes\t"] {
                assert_eq!(from_env(key, VAR, on), Some(1.0), "{key}={on:?}");
            }
            for junk in ["", "2", "maybe", "0.5"] {
                assert_eq!(from_env(key, VAR, junk), None, "{key}={junk:?}");
            }
        }
    }

    #[test]
    fn fsr_is_not_offered_on_nvidia_nor_dlss_on_amd() {
        use super::{hidden_for, step};
        for target in [Target::Upscaler, Target::FrameGenerator] {
            assert!(hidden_for(target, "fsr", true, false));
            assert!(!hidden_for(target, "dlss", true, false));
            assert!(hidden_for(target, "dlss", false, true));
            assert!(!hidden_for(target, "fsr", false, true));
            for text in ["dlss", "fsr", "xess", "mvfg"] {
                assert!(!hidden_for(target, text, false, false), "{text} on another card");
            }
            assert!(!hidden_for(target, "xess", true, false) && !hidden_for(target, "xess", false, true));
            assert!(!hidden_for(target, "mvfg", true, false) && !hidden_for(target, "mvfg", false, true));
        }
        assert!(!hidden_for(Target::Fsr4Model, "fsr", true, false));
        // The frame generator's values on an NVIDIA card: default, dlss, (fsr), mvfg, ditto, xess.
        let def = SETTINGS.iter().find(|s| s.key == "frame_generator").unwrap();
        let count = def.choices.len() + 1;
        let fsr = 1 + def.choices.iter().position(|c| c.text == "fsr").unwrap();
        let hidden = |at: usize| at > 0 && hidden_for(def.target, def.choices[at - 1].text, true, false);
        assert_eq!(step(count, fsr - 1, false, hidden), fsr + 1);
        assert_eq!(step(count, fsr + 1, true, hidden), fsr - 1);
        let mut at = 0;
        for _ in 0..2 * count {
            at = step(count, at, false, hidden);
            assert_ne!(at, fsr);
        }
    }

    #[test]
    fn xess_in_the_file_is_known_before_the_title_starts() {
        let none = |_: &str| None;
        let text = "frame_generator = xess\nframe_generation = 3x\n";
        assert_eq!(super::frame_generation_in(text, &none), (Some(5.0), Some(2.0)));
        assert_eq!(super::frame_generation_in("", &none), (None, None));
        // The variable wins.
        let var = |name: &str| (name == "CLANCY_FRAME_GENERATOR").then(|| "fsr".to_owned());
        assert_eq!(super::frame_generation_in(text, &var).0, Some(2.0));
    }

    /// A choice from the menu's list (the hidden ones left out) is the choice of that text, on an NVIDIA card and on an
    /// AMD card, for every option with choices hidden.
    #[test]
    fn a_choice_from_the_list_is_the_one_shown() {
        use super::{hidden_for, raw_index_with};
        let mut seen = 0;
        for (nvidia, amd) in [(true, false), (false, true)] {
            for def in SETTINGS.iter() {
                let hidden = |at: usize| at > 0 && hidden_for(def.target, def.choices[at - 1].text, nvidia, amd);
                if !(1..=def.choices.len()).any(hidden) {
                    continue;
                }
                seen += 1;
                let shown: Vec<Option<&str>> = std::iter::once(None)
                    .chain(def.choices.iter().enumerate().filter(|(i, _)| !hidden(i + 1)).map(|(_, c)| Some(c.text)))
                    .collect();
                for (j, text) in shown.iter().enumerate() {
                    let raw = raw_index_with(def, j, hidden);
                    assert!(!hidden(raw), "{}: {j}", def.key);
                    assert_eq!(raw.checked_sub(1).map(|i| def.choices[i].text), *text, "{} on nvidia={nvidia}: {j}", def.key);
                }
                let at = |text: &str| shown.iter().position(|t| *t == Some(text)).unwrap();
                let pick = |text: &str| def.choices[raw_index_with(def, at(text), hidden) - 1].text;
                if nvidia && def.key == "frame_generator" {
                    assert_eq!(pick("mvfg"), "mvfg");
                    assert_eq!(pick("xess"), "xess");
                }
                if amd && def.key == "upscaler" {
                    assert_eq!(pick("fsr"), "fsr");
                    assert_eq!(pick("dittosr"), "dittosr");
                }
            }
        }
        // The upscaler and the frame generator, each on both cards.
        assert_eq!(seen, 4);
    }

    #[test]
    fn the_frame_generator_takes_xess() {
        const VAR: &str = "CLANCY_TEST_FRAME_GENERATOR_XESS";
        for text in ["xess", "XeSS", " xess ", "5"] {
            assert_eq!(from_env("frame_generator", VAR, text), Some(5.0), "{text:?}");
        }
        assert_eq!(from_env("frame_generator", VAR, "fsr"), Some(2.0));
        assert_eq!(from_env("frame_generator", VAR, "6"), None);
        let def = SETTINGS.iter().find(|s| s.key == "frame_generator").unwrap();
        assert!(def.choices.iter().any(|c| c.text == "xess" && c.value == f64::from(clancy_gpu::dlssfg::XESS)));
    }

    #[test]
    fn a_number_field_keeps_its_variables_range() {
        // `CLANCY_FRAME_RATE` is a field too, and no switch.
        const VAR: &str = "CLANCY_TEST_CAMERA_FRAME_RATE";
        assert_eq!(from_env("frame_rate", VAR, "144"), Some(144.0));
        assert_eq!(from_env("frame_rate", VAR, "off"), None);
        assert_eq!(from_env("frame_rate", VAR, "0"), None);
    }

    #[test]
    fn the_hdr_nits_variables_take_any_number_within_their_range() {
        const VAR: &str = "CLANCY_TEST_CAMERA_NITS";
        assert_eq!(from_env("hdr_paper_white", VAR, " 203 "), Some(203.0));
        assert_eq!(from_env("hdr_paper_white", VAR, "175.5"), Some(175.5));
        assert_eq!(from_env("hdr_paper_white", VAR, "20"), Some(80.0));
        assert_eq!(from_env("hdr_paper_white", VAR, "5000"), Some(500.0));
        assert_eq!(from_env("hdr_paper_white", VAR, "bright"), None);
        assert_eq!(from_env("hdr_paper_white", VAR, "NaN"), None);
        assert_eq!(from_env("hdr_peak_nits", VAR, "1450"), Some(1450.0));
        assert_eq!(from_env("hdr_peak_nits", VAR, "50"), Some(200.0));
        assert_eq!(from_env("hdr_peak_nits", VAR, "99999"), Some(10_000.0));
    }

    #[test]
    fn the_effect_and_hdr_rows_are_at_default_in_a_new_settings_file() {
        // Nothing is asked of the title or the layer until a player says so.
        let file = file::File::parse(&file::default_text());
        for key in ["vignette", "film_grain", "lens_flares", "depth_of_field", "heat_haze", "motion_blur", "hdr", "hdr_paper_white", "hdr_peak_nits"] {
            let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
            let entry = file.entries().find(|e| e.key == key).unwrap_or_else(|| panic!("{key} is not in the file"));
            assert_eq!(parse(def, entry.value), Some(None), "{key} = {}", entry.value);
        }
    }

    #[test]
    fn upscaler_scale_env_takes_the_choice_names() {
        assert_eq!(
            scale_from_env("quality"),
            Some(("quality".to_owned(), 2.0 / 3.0))
        );
        assert_eq!(
            scale_from_env(" Ultra Performance "),
            Some(("Ultra Performance".to_owned(), 1.0 / 3.0))
        );
        assert_eq!(scale_from_env("NATIVE"), Some(("NATIVE".to_owned(), 1.0)));
        // A number still works, in range only.
        assert_eq!(scale_from_env("0.75"), Some(("0.75".to_owned(), 0.75)));
        assert_eq!(scale_from_env("0.2"), None);
        assert_eq!(scale_from_env("junk"), None);
    }

    /// The output size read from the three variables in their precedence
    /// order, with the environment injected (no process-global variable is
    /// set, so no other test can race it).
    fn resolution_from_env(lookup: &[(&str, Option<&str>)]) -> Option<(String, f64)> {
        let def = SETTINGS
            .iter()
            .find(|s| matches!(s.target, Target::OutputSize { .. }))
            .expect("resolution setting exists");
        let s = Setting {
            env: Some("CLANCY_RESOLUTION"),
            ..*def
        };
        env_with(&s, "CLANCY_RESOLUTION", &|name| {
            lookup
                .iter()
                .find(|(n, _)| *n == name)
                .and_then(|(_, v)| v.map(str::to_owned))
        })
    }

    /// A variable that is set and valid still wins in the documented order:
    /// `CLANCY_NATIVE_OUTPUT`, then `CLANCY_NATIVE_SIZE`, then `CLANCY_RESOLUTION`.
    #[test]
    fn output_size_env_keeps_its_precedence_for_valid_values() {
        let at = |text: &str| {
            resolution_from_env(&[("CLANCY_NATIVE_OUTPUT", Some(text))])
                .expect("CLANCY_NATIVE_OUTPUT is used")
                .1
        };
        assert_eq!(
            resolution_from_env(&[
                ("CLANCY_NATIVE_OUTPUT", Some("1280x720")),
                ("CLANCY_NATIVE_SIZE", Some("2560x1440")),
                ("CLANCY_RESOLUTION", Some("1080p")),
            ]),
            Some(("1280x720".to_owned(), at("1280x720")))
        );
        assert_eq!(
            resolution_from_env(&[
                ("CLANCY_NATIVE_SIZE", Some("2560x1440")),
                ("CLANCY_RESOLUTION", Some("1080p")),
            ]),
            Some(("2560x1440".to_owned(), at("2560x1440")))
        );
        assert_eq!(
            resolution_from_env(&[("CLANCY_RESOLUTION", Some("1080p"))]),
            Some(("1080p".to_owned(), at("1080p")))
        );
    }

    /// Empty, whitespace-only, or invalid values in a higher-priority variable
    /// no longer hide a valid lower-priority variable, and surrounding
    /// whitespace around a valid value is trimmed before lookup.
    #[test]
    fn output_size_env_falls_past_an_invalid_value() {
        // Empty or blank higher-priority variable is treated as unset.
        for blank in ["", "   "] {
            let got = resolution_from_env(&[
                ("CLANCY_NATIVE_OUTPUT", Some(blank)),
                ("CLANCY_RESOLUTION", Some("1080p")),
            ]);
            assert_eq!(got.as_ref().map(|(t, _)| t.as_str()), Some("1080p"));
            assert_eq!(got.map(|(_, v)| size_of(v)), Some((1920, 1080)));
        }

        // Non-empty invalid higher-priority variable falls through to a valid one.
        let got = resolution_from_env(&[
            ("CLANCY_NATIVE_OUTPUT", Some("216p")),
            ("CLANCY_RESOLUTION", Some("1080p")),
        ]);
        assert_eq!(got.as_ref().map(|(t, _)| t.as_str()), Some("1080p"));
        assert_eq!(got.map(|(_, v)| size_of(v)), Some((1920, 1080)));

        // Valid value with leading/trailing whitespace is trimmed and wins.
        let got = resolution_from_env(&[
            ("CLANCY_NATIVE_OUTPUT", Some(" 2560x1440 ")),
            ("CLANCY_RESOLUTION", Some("1080p")),
        ]);
        assert_eq!(got.as_ref().map(|(t, _)| t.as_str()), Some("2560x1440"));
        assert_eq!(got.map(|(_, v)| size_of(v)), Some((2560, 1440)));

        // An invalid value in every set variable still gives nothing.
        assert_eq!(
            resolution_from_env(&[("CLANCY_NATIVE_OUTPUT", Some("junk"))]),
            None
        );
    }
}
