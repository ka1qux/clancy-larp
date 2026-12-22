//! DLSS INT8, experimental and off unless the player turns it on: a runtime package that, on
//! GeForce RTX 20 and 30 cards, runs DLSS Super Resolution and Ray Reconstruction with INT8
//! networks and gives those cards DLSS frame generation. It is a proxy DLL (`dlssg_sm86.dll`)
//! with its own folder (`dlssg_sm86\`) that hooks NGX inside the process, so it has to be loaded
//! before Streamline or NGX start. Nothing of it is part of clancy; the launcher fetches it.
//!
//! - `CLANCY_DLSS_INT8`: `off` (the default when unset), `auto-precision` (`auto-int8`),
//!   `auto-performance` (`auto-perf`), `m-int8`, `m-perf`, `l-int8`, `l-perf` (and the long
//!   `preset-m-precision` style names). Each names the package's Super Resolution mode and its
//!   Ray Reconstruction mode ([`modes`]).
//! - `CLANCY_DLSS_INT8_DIR`: the package's folder; unset, `dlss-int8` beside `clancy.exe`.
//! - `CLANCY_DLSS_INT8_FG`: `1` or `0`, whether the package makes the generated frames. Unset, it
//!   does when MFG Unlocker is asked for on an RTX 20 or 30 card ([`frame_generation_with`]); on
//!   RTX 40 and 50 the card's own DLSS frame generation stays. The package and MFG Unlocker both
//!   hook NGX and do not live in one process (NGX's start fails inside Streamline, which unloads
//!   its plugins, and a callback left behind in `nvngx_dlss.dll` faults at the first DLSS call),
//!   so when the package makes the frames no unlocker is loaded. Its frames go through the
//!   Streamline backend, picked for it when Streamline's files are there ([`settle_with`]).
//!
//! `clancy run` settles all this once before the host is made ([`settle`]); without that (any
//! other command) [`load`] does nothing. Only on an NVIDIA card, the one the host device is made
//! on, by the card's own vendor id (`crate::realcard`). A file missing, a folder that cannot be
//! written, a DLL that does not load, another copy already in the process: one line of the log,
//! and the run goes on without it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The package's proxy, under a private name so Windows loads it only when clancy asks.
const DLL: &str = "dlssg_sm86.dll";
/// The settings file the proxy reads beside itself.
const INI: &str = "dlssg_sm86.ini";
/// The package's backend, which every copy of it loads.
const BACKEND: &str = "sm86_backend.dll";
const NVIDIA: u32 = 0x10de;

/// The package's Super Resolution and Ray Reconstruction modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Modes {
    pub(crate) sr: &'static str,
    pub(crate) rr: &'static str,
}

/// `CLANCY_DLSS_INT8`'s value as modes: `Ok(None)` for `off`, `Err` for a word it does not know.
pub(crate) fn modes(value: &str) -> Result<Option<Modes>, ()> {
    let (sr, rr) = match value.trim().to_ascii_lowercase().as_str() {
        "off" => return Ok(None),
        "auto-precision" | "auto-int8" => ("Auto-INT8", "Mixed"),
        "auto-performance" | "auto-perf" => ("Auto-PERF", "Performance"),
        "m-int8" | "preset-m-precision" => ("M-INT8", "Mixed"),
        "m-perf" | "preset-m-performance" => ("M-PERF", "Performance"),
        "l-int8" | "preset-l-precision" => ("L-INT8", "Mixed"),
        "l-perf" | "preset-l-performance" => ("L-PERF", "Performance"),
        _ => return Err(()),
    };
    Ok(Some(Modes { sr, rr }))
}

/// Whether the package makes the generated frames: `CLANCY_DLSS_INT8_FG` (`fg`) when it says
/// `1`/`0` (or `true`/`on`, `false`/`off`/`no`), else whether MFG Unlocker is asked for on an
/// RTX 20 or 30 card (`rtx_20_30`): on RTX 40 and 50 the card's own frame generation stays.
pub(crate) fn frame_generation_with(fg: Option<&str>, unlocker_asked: bool, rtx_20_30: bool) -> bool {
    if crate::mfg::parse_enabled(fg) {
        true
    } else if crate::mfg::parse_off(fg) {
        false
    } else {
        unlocker_asked && rtx_20_30
    }
}

/// The files the package cannot start without, in `dir`.
fn required(dir: &Path) -> [PathBuf; 2] {
    [dir.join(DLL), dir.join("dlssg_sm86").join("backend").join(BACKEND)]
}

/// The settings file written when there is none: frame generation on or off, the two modes, and
/// the package's own log in its folder.
pub(crate) fn ini(modes: Modes, fg: bool) -> String {
    let enabled = u8::from(fg);
    let Modes { sr, rr } = modes;
    format!(
        "; Written by clancy from CLANCY_DLSS_INT8\n\
         [General]\nEnabled={enabled}\n\n\
         [SuperResolution]\nMode={sr}\n\n\
         [RayReconstruction]\nMode={rr}\n\n\
         [Logging]\nLevel=2\nDirectory=dlssg_sm86\\logs\n"
    )
}

/// `existing` (the settings file as it is, `None` when there is none) with the three keys clancy
/// decides set: `[General] Enabled`, `[SuperResolution] Mode` and `[RayReconstruction] Mode`.
/// Every other line, comments and the player's own keys, is kept as it was, in its place; a key
/// or section that is missing is added (a `[Logging]` section only when there is none). Its line
/// ends are kept.
pub(crate) fn merged_ini(existing: Option<&str>, modes: Modes, fg: bool) -> String {
    let Some(existing) = existing else { return ini(modes, fg) };
    let newline = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    let enabled = u8::from(fg).to_string();
    let wanted: [(&str, &str, &str); 3] =
        [("General", "Enabled", &enabled), ("SuperResolution", "Mode", modes.sr), ("RayReconstruction", "Mode", modes.rr)];
    let mut set = [false; 3];
    let mut out: Vec<String> = Vec::new();
    let mut section: Option<String> = None;
    let mut logging = false;
    // The keys of `section` not met in it, added after its last line that is not blank.
    let close = |section: &Option<String>, out: &mut Vec<String>, set: &mut [bool; 3]| {
        let Some(section) = section else { return };
        let mut at = out.len();
        while at > 0 && out[at - 1].trim().is_empty() {
            at -= 1;
        }
        for (i, (s, key, value)) in wanted.iter().enumerate() {
            if !set[i] && s.eq_ignore_ascii_case(section) {
                out.insert(at, format!("{key}={value}"));
                at += 1;
                set[i] = true;
            }
        }
    };
    let mut lines: Vec<&str> = existing.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let ended = lines.last().is_some_and(|l| l.is_empty());
    if ended {
        lines.pop();
    }
    for line in lines {
        let text = line.trim();
        if text.starts_with('[') && text.ends_with(']') {
            close(&section, &mut out, &mut set);
            let name = text[1..text.len() - 1].trim().to_owned();
            logging |= name.eq_ignore_ascii_case("Logging");
            section = Some(name);
            out.push(line.to_owned());
            continue;
        }
        if let Some(name) = &section
            && !text.starts_with(';')
            && !text.starts_with('#')
            && let Some((key, _)) = text.split_once('=')
            && let Some(i) =
                wanted.iter().position(|(s, k, _)| s.eq_ignore_ascii_case(name) && k.eq_ignore_ascii_case(key.trim()))
        {
            out.push(format!("{}={}", wanted[i].1, wanted[i].2));
            set[i] = true;
            continue;
        }
        out.push(line.to_owned());
    }
    close(&section, &mut out, &mut set);
    let mut added = Vec::new();
    for (i, (s, key, value)) in wanted.iter().enumerate() {
        if !set[i] {
            added.extend([String::new(), format!("[{s}]"), format!("{key}={value}")]);
        }
    }
    if !logging {
        added.extend([String::new(), "[Logging]".into(), "Level=2".into(), "Directory=dlssg_sm86\\logs".into()]);
    }
    if !added.is_empty() {
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        if out.is_empty() {
            added.remove(0);
        }
        out.extend(added);
    }
    let mut text = out.join(newline);
    if ended || !text.is_empty() {
        text.push_str(newline);
    }
    text
}

/// Whether the card `name` is one of the workstation RTX A cards (RTX A2000 to A6000 and their
/// kin), which the package is not loaded on (as the launcher does not offer it there), though
/// `crate::mfg` counts them with RTX 30. By the word after `RTX`: `Quadro RTX 4000` is none.
fn workstation_rtx_a(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let words: Vec<&str> = upper.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.windows(2).any(|pair| {
        pair[0] == "RTX"
            && pair[1].strip_prefix('A').is_some_and(|n| n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The log's line for a card of [`workstation_rtx_a`].
fn say_workstation(name: &str) {
    tracing::info!(card = %name, "DLSS INT8: not used on the RTX A workstation cards (GeForce RTX 20 and 30, Quadro RTX and TITAN RTX only); not loaded");
}

/// What [`load`] does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Not asked for (`CLANCY_DLSS_INT8` unset, empty or `off`).
    Off,
    /// `CLANCY_DLSS_INT8` holds a word it does not know.
    Unknown(String),
    /// The card is not NVIDIA's (`None`: no hardware adapter was found).
    NotNvidia(Option<u32>),
    /// The card is one the package is not used on ([`workstation_rtx_a`]): its name.
    Workstation(String),
    /// A file of the package is not in its folder.
    Missing(PathBuf),
    /// Write the settings and load the proxy.
    Load { modes: Modes, fg: bool },
}

/// [`load`]'s choice, from `CLANCY_DLSS_INT8` (`value`), the card's vendor id and name, the package's
/// folder (`dir`, with `exists` to look for a file) and whether it makes the frames (`fg`).
pub(crate) fn plan(
    value: Option<&str>,
    card: Option<(u32, &str)>,
    dir: &Path,
    exists: impl Fn(&Path) -> bool,
    fg: bool,
) -> Plan {
    let modes = match value.map(str::trim).filter(|v| !v.is_empty()).map(modes) {
        None | Some(Ok(None)) => return Plan::Off,
        Some(Err(())) => return Plan::Unknown(value.unwrap_or_default().trim().to_owned()),
        Some(Ok(Some(modes))) => modes,
    };
    match card {
        Some((NVIDIA, name)) if workstation_rtx_a(name) => return Plan::Workstation(name.to_owned()),
        Some((NVIDIA, _)) => {}
        other => return Plan::NotNvidia(other.map(|(vendor, _)| vendor)),
    }
    if let Some(missing) = required(dir).into_iter().find(|path| !exists(path)) {
        return Plan::Missing(missing);
    }
    Plan::Load { modes, fg }
}

/// The package's folder: `CLANCY_DLSS_INT8_DIR` made absolute, else `dlss-int8` beside
/// `clancy.exe`.
fn dir() -> std::io::Result<PathBuf> {
    match std::env::var_os("CLANCY_DLSS_INT8_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => std::path::absolute(dir),
        None => std::env::current_exe().map(|exe| exe.with_file_name("dlss-int8")),
    }
}

/// How `clancy run` settles the package before the host is made ([`settle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// Not asked for.
    Off,
    /// Asked for, without its frame generation (not asked for it, or its files are missing,
    /// which [`load`] then says).
    WithoutFrameGeneration,
    /// It makes the generated frames: no MFG Unlocker is loaded. `streamline`: the Streamline
    /// backend is to be picked for it (`CLANCY_FG_BACKEND` is not set).
    FrameGeneration { streamline: bool },
    /// Its frame generation was asked for, but Streamline's files, which it goes through, are not
    /// there and no backend is named: it runs without it.
    NeedsStreamline,
}

/// [`settle`]'s rule: whether a mode is asked for (`wanted`), whether its frame generation is
/// (`fg`), whether its files are there (`files`), whether `CLANCY_FG_BACKEND` names a backend
/// (`backend_named`, which then stands) and whether Streamline's files are found (`streamline`,
/// asked only when it matters).
pub(crate) fn settle_with(
    wanted: bool,
    fg: bool,
    files: bool,
    backend_named: bool,
    streamline: impl FnOnce() -> bool,
) -> Settled {
    if !wanted {
        Settled::Off
    } else if !fg || !files {
        Settled::WithoutFrameGeneration
    } else if backend_named {
        Settled::FrameGeneration { streamline: false }
    } else if streamline() {
        Settled::FrameGeneration { streamline: true }
    } else {
        Settled::NeedsStreamline
    }
}

static SETTLED: OnceLock<Settled> = OnceLock::new();

/// Settles the package for this run, once: `clancy run` calls this before MFG Unlocker would be
/// loaded and before the host is made, with whether the unlocker is asked for, whether
/// `CLANCY_FG_BACKEND` names a backend and how to find Streamline's files. [`load`] does nothing
/// in a process where this was not called.
pub fn settle(unlocker_asked: bool, backend_named: bool, streamline: impl FnOnce() -> bool) -> Settled {
    *SETTLED.get_or_init(|| {
        let Some(value) = std::env::var_os("CLANCY_DLSS_INT8").filter(|v| !v.is_empty()) else {
            return Settled::Off;
        };
        let wanted = match value.to_str().map(modes) {
            Some(Ok(Some(_))) => true,
            Some(Ok(None)) => false,
            Some(Err(())) => {
                tracing::warn!(
                    "DLSS INT8: CLANCY_DLSS_INT8={value:?} is none of off, auto-precision, auto-performance, m-int8, \
                     m-perf, l-int8, l-perf; not loaded"
                );
                false
            }
            None => {
                tracing::warn!(?value, "DLSS INT8: CLANCY_DLSS_INT8 is not Unicode text; not loaded");
                false
            }
        };
        if !wanted {
            return Settled::Off;
        }
        // Here already, so that MFG Unlocker is chosen as in a run without the package. By DXGI
        // alone: no device is made yet. [`load`] looks again, at the card the host is made on.
        if let Some(name) = crate::amdgen::first_card_name().filter(|name| workstation_rtx_a(name)) {
            say_workstation(&name);
            return Settled::Off;
        }
        let fg = frame_generation_with(
            std::env::var("CLANCY_DLSS_INT8_FG").ok().as_deref(),
            unlocker_asked,
            crate::mfg::arch() == crate::mfg::Arch::AmpereTuring,
        );
        let files = dir().is_ok_and(|dir| required(&dir).iter().all(|p| p.is_file()));
        settle_with(true, fg, files, backend_named, streamline)
    })
}

/// What [`load`] did.
#[derive(Clone, Copy, Debug, Default)]
struct Loaded {
    on: bool,
    fg: bool,
}

static LOADED: OnceLock<Loaded> = OnceLock::new();

/// Whether the package is loaded.
pub fn loaded() -> bool {
    LOADED.get().is_some_and(|l| l.on)
}

/// Whether the package is loaded and makes the generated frames.
pub fn frame_generation_loaded() -> bool {
    LOADED.get().is_some_and(|l| l.on && l.fg)
}

/// Loads the package as [`settle`] said: before Streamline and NGX start, so the host calls this
/// before its device is made. Once per process; every way it can fail is one line of the log and
/// the run goes on without it.
pub(crate) fn load() {
    LOADED.get_or_init(|| {
        let Some(&settled) = SETTLED.get() else { return Loaded::default() };
        if settled == Settled::Off {
            return Loaded::default();
        }
        let value = std::env::var("CLANCY_DLSS_INT8").unwrap_or_default();
        let dir = match dir() {
            Ok(dir) => dir,
            Err(error) => {
                tracing::warn!(%error, "DLSS INT8: the package's folder could not be found; not loaded");
                return Loaded::default();
            }
        };
        let card = crate::host::chosen_card();
        let fg = matches!(settled, Settled::FrameGeneration { .. });
        match plan(Some(&value), card.as_ref().map(|c| (c.0, c.1.as_str())), &dir, Path::is_file, fg) {
            Plan::Off | Plan::Unknown(_) => Loaded::default(),
            Plan::NotNvidia(vendor) => {
                tracing::info!(
                    vendor = format_args!("{:#06x}", vendor.unwrap_or(0)),
                    "DLSS INT8: only for NVIDIA cards; not loaded on this one"
                );
                Loaded::default()
            }
            Plan::Workstation(name) => {
                say_workstation(&name);
                Loaded::default()
            }
            Plan::Missing(missing) => {
                tracing::warn!(
                    missing = %missing.display(),
                    folder = %dir.display(),
                    "DLSS INT8: the package is not complete in its folder (the launcher installs it; \
                     CLANCY_DLSS_INT8_DIR names another folder); not loaded"
                );
                Loaded::default()
            }
            Plan::Load { modes, fg } => load_package(&dir, modes, fg, card.as_ref().map(|c| c.1.as_str())),
        }
    });
}

/// [`Plan::Load`]: the settings written where they differ, then the proxy loaded.
fn load_package(dir: &Path, modes: Modes, fg: bool, card: Option<&str>) -> Loaded {
    if module_loaded(BACKEND) {
        tracing::warn!(
            "DLSS INT8: another copy of the package is already in the process (a proxy DLL of it beside \
             clancy.exe?); this one is not loaded"
        );
        return Loaded::default();
    }
    if let Some(name) = card
        && crate::mfg::classify_adapter_description(name) != crate::mfg::Arch::AmpereTuring
    {
        tracing::info!(
            card = %name,
            frame_generation = fg,
            "DLSS INT8: its Super Resolution and Ray Reconstruction modes act on RTX 20 and 30 cards; on this \
             card NVIDIA's own networks run, and the generated frames are the package's only with \
             CLANCY_DLSS_INT8_FG=1"
        );
    }
    let ini_path = dir.join(INI);
    let existing = match std::fs::read_to_string(&ini_path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(path = %ini_path.display(), %error, "DLSS INT8: its settings could not be read; not loaded");
            return Loaded::default();
        }
    };
    let wanted = merged_ini(existing.as_deref(), modes, fg);
    if existing.as_deref() != Some(wanted.as_str()) {
        if let Err(error) = std::fs::write(&ini_path, &wanted) {
            tracing::warn!(path = %ini_path.display(), %error, "DLSS INT8: its settings could not be written; not loaded");
            return Loaded::default();
        }
        if existing.is_some() {
            tracing::info!(
                path = %ini_path.display(),
                "DLSS INT8: [General] Enabled, [SuperResolution] Mode and [RayReconstruction] Mode set from \
                 CLANCY_DLSS_INT8 in its settings; the file's other lines kept"
            );
        }
    }
    let dll = dir.join(DLL);
    let sha256 = sha256_file(&dll).unwrap_or_else(|| "unread".to_owned());
    match load_library(&dll) {
        Ok(()) => {
            tracing::info!(
                path = %dll.display(),
                sha256 = %sha256,
                sr = modes.sr,
                rr = modes.rr,
                frame_generation = fg,
                "DLSS INT8: loaded"
            );
            Loaded { on: true, fg }
        }
        Err(error) => {
            tracing::warn!(
                path = %dll.display(), sha256 = %sha256, %error,
                "DLSS INT8: the DLL did not load (an antivirus or Smart App Control can refuse it); running without it"
            );
            Loaded::default()
        }
    }
}

/// Whether a module named `name` is loaded in the process.
fn module_loaded(name: &str) -> bool {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a lookup by a NUL-terminated name; nothing is loaded.
    !unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(wide.as_ptr()) }.is_null()
}

/// The SHA-256 of `data`, by the system's provider.
pub(crate) fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut digest = [0u8; 32];
    // SAFETY: the system's SHA-256 pseudo-handle, no secret, `data` and a 32-byte output.
    let status = unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, data.as_ptr(), u32::try_from(data.len()).ok()?, digest.as_mut_ptr(), 32)
    };
    (status == 0).then_some(digest)
}

/// The SHA-256 of the file at `path`, as 64 lower-case hex digits, for the log.
pub(crate) fn sha256_file(path: &Path) -> Option<String> {
    let digest = sha256(&std::fs::read(path).ok()?)?;
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Loads the DLL at `path` (absolute); what it imports comes from its own folder and System32,
/// never the current folder.
fn load_library(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated absolute path to the DLL the user asked for.
    let module = unsafe {
        LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    };
    if module.is_null() { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RTX_3070: &str = "NVIDIA GeForce RTX 3070";

    #[test]
    fn modes_and_their_long_names_in_any_case() {
        for (names, sr, rr) in [
            (["auto-precision", "auto-int8"], "Auto-INT8", "Mixed"),
            (["auto-performance", "auto-perf"], "Auto-PERF", "Performance"),
            (["m-int8", "preset-m-precision"], "M-INT8", "Mixed"),
            (["m-perf", "preset-m-performance"], "M-PERF", "Performance"),
            (["l-int8", "preset-l-precision"], "L-INT8", "Mixed"),
            (["l-perf", "preset-l-performance"], "L-PERF", "Performance"),
        ] {
            for name in names {
                assert_eq!(modes(&name.to_ascii_uppercase()), Ok(Some(Modes { sr, rr })), "{name}");
                assert_eq!(modes(&format!(" {name} ")), Ok(Some(Modes { sr, rr })), "{name}");
            }
        }
        assert_eq!(modes(" Off "), Ok(None));
        assert_eq!(modes("on"), Err(()));
        assert_eq!(modes("1"), Err(()));
        assert_eq!(modes(""), Err(()));
    }

    #[test]
    fn frame_generation_follows_the_switch_else_the_unlocker_on_rtx_20_30() {
        assert!(!frame_generation_with(None, false, true));
        assert!(frame_generation_with(None, true, true));
        // RTX 40 and 50 keep their own frame generation unless asked.
        assert!(!frame_generation_with(None, true, false));
        assert!(frame_generation_with(Some("1"), false, false));
        assert!(frame_generation_with(Some(" on "), false, true));
        assert!(!frame_generation_with(Some("0"), true, true));
        assert!(!frame_generation_with(Some("off"), true, true));
        // A word it does not know leaves the choice to the unlocker.
        assert!(frame_generation_with(Some("maybe"), true, true));
        assert!(!frame_generation_with(Some(""), false, true));
    }

    #[test]
    fn frame_generation_goes_through_streamline() {
        let never = || -> bool { panic!("Streamline looked for") };
        assert_eq!(settle_with(false, true, true, false, never), Settled::Off);
        assert_eq!(settle_with(true, false, true, false, never), Settled::WithoutFrameGeneration);
        assert_eq!(settle_with(true, true, false, false, never), Settled::WithoutFrameGeneration);
        assert_eq!(settle_with(true, true, true, true, never), Settled::FrameGeneration { streamline: false });
        assert_eq!(settle_with(true, true, true, false, || true), Settled::FrameGeneration { streamline: true });
        assert_eq!(settle_with(true, true, true, false, || false), Settled::NeedsStreamline);
    }

    #[test]
    fn settings_name_both_modes_and_frame_generation() {
        let modes = modes("preset-l-performance").unwrap().unwrap();
        assert_eq!(
            ini(modes, false),
            concat!(
                "; Written by clancy from CLANCY_DLSS_INT8\n",
                "[General]\nEnabled=0\n\n",
                "[SuperResolution]\nMode=L-PERF\n\n",
                "[RayReconstruction]\nMode=Performance\n\n",
                "[Logging]\nLevel=2\nDirectory=dlssg_sm86\\logs\n",
            )
        );
        assert!(ini(Modes { sr: "Auto-INT8", rr: "Mixed" }, true).contains("[General]\nEnabled=1\n"));
        assert_eq!(merged_ini(None, modes, false), ini(modes, false));
    }

    const PERF: Modes = Modes { sr: "Auto-PERF", rr: "Performance" };

    #[test]
    fn the_players_own_settings_are_kept() {
        let theirs = "; mine\r\n[General]\r\n; FG\r\nEnabled=1\r\n\r\n[FrameGeneration]\r\nMaxGeneratedFrames=5\r\n\r\n\
                      [SuperResolution]\r\nmode = M-INT8\r\nTierQuality=Native\r\n\r\n[Logging]\r\nLevel=3\r\n";
        let merged = merged_ini(Some(theirs), PERF, false);
        assert_eq!(
            merged,
            "; mine\r\n[General]\r\n; FG\r\nEnabled=0\r\n\r\n[FrameGeneration]\r\nMaxGeneratedFrames=5\r\n\r\n\
             [SuperResolution]\r\nMode=Auto-PERF\r\nTierQuality=Native\r\n\r\n[Logging]\r\nLevel=3\r\n\r\n\
             [RayReconstruction]\r\nMode=Performance\r\n"
        );
        // Written once: the next start finds it as wanted and leaves the file alone.
        assert_eq!(merged_ini(Some(&merged), PERF, false), merged);
    }

    #[test]
    fn missing_keys_go_into_their_sections() {
        let theirs = "[General]\nFoo=1\n\n[RayReconstruction]\n";
        assert_eq!(
            merged_ini(Some(theirs), PERF, true),
            "[General]\nFoo=1\nEnabled=1\n\n[RayReconstruction]\nMode=Performance\n\n\
             [SuperResolution]\nMode=Auto-PERF\n\n[Logging]\nLevel=2\nDirectory=dlssg_sm86\\logs\n"
        );
        let empty = merged_ini(Some(""), PERF, true);
        assert!(empty.starts_with("[General]\nEnabled=1\n"), "{empty}");
        assert_eq!(merged_ini(Some(&empty), PERF, true), empty);
    }

    fn all(_: &Path) -> bool {
        true
    }

    #[test]
    fn off_unless_a_mode_is_asked_for() {
        let dir = Path::new(r"C:\c\dlss-int8");
        assert_eq!(plan(None, Some((NVIDIA, RTX_3070)), dir, all, false), Plan::Off);
        assert_eq!(plan(Some(""), Some((NVIDIA, RTX_3070)), dir, all, false), Plan::Off);
        assert_eq!(plan(Some(" OFF "), Some((NVIDIA, RTX_3070)), dir, all, true), Plan::Off);
        assert_eq!(plan(Some("turbo"), Some((NVIDIA, RTX_3070)), dir, all, false), Plan::Unknown("turbo".into()));
    }

    #[test]
    fn nvidia_cards_only() {
        let dir = Path::new(r"C:\c\dlss-int8");
        assert_eq!(plan(Some("auto-perf"), Some((0x1002, "AMD Radeon RX 7800 XT")), dir, all, false), Plan::NotNvidia(Some(0x1002)));
        assert_eq!(plan(Some("auto-perf"), Some((0x8086, "Intel(R) Arc(TM) A770 Graphics")), dir, all, false), Plan::NotNvidia(Some(0x8086)));
        assert_eq!(plan(Some("auto-perf"), None, dir, all, false), Plan::NotNvidia(None));
        assert_eq!(plan(Some("auto-perf"), Some((NVIDIA, RTX_3070)), dir, all, true), Plan::Load { modes: PERF, fg: true });
    }

    #[test]
    fn the_rtx_a_workstation_cards_are_left_out() {
        let dir = Path::new(r"C:\c\dlss-int8");
        let on = |name: &str| plan(Some("auto-precision"), Some((NVIDIA, name)), dir, |_| true, false);
        for name in [
            "NVIDIA RTX A2000",
            "NVIDIA RTX A2000 12GB",
            "NVIDIA RTX A4000",
            "NVIDIA RTX A5000 Laptop GPU",
            "nvidia rtx a6000",
            "RTX-A4500",
        ] {
            assert_eq!(on(name), Plan::Workstation(name.to_owned()), "{name}");
            // The class MFG Unlocker goes by is as it was.
            if name.contains("RTX A") {
                assert_eq!(crate::mfg::classify_adapter_description(name), crate::mfg::Arch::AmpereTuring, "{name}");
            }
        }
        for name in [
            RTX_3070,
            "NVIDIA GeForce RTX 2080 Ti",
            "Quadro RTX 4000",
            "Quadro RTX 6000",
            "Quadro RTX 5000 with Max-Q Design",
            "NVIDIA TITAN RTX",
            "NVIDIA RTX 4000 Ada Generation",
            "NVIDIA GeForce RTX 4070",
        ] {
            assert!(matches!(on(name), Plan::Load { .. }), "{name}");
        }
        // Not asked for: nothing is said of the card.
        assert_eq!(plan(None, Some((NVIDIA, "NVIDIA RTX A4000")), dir, |_| true, false), Plan::Off);
    }

    #[test]
    fn a_missing_file_is_named() {
        let dir = Path::new(r"C:\c\dlss-int8");
        let backend = dir.join("dlssg_sm86").join("backend").join(BACKEND);
        assert_eq!(plan(Some("m-int8"), Some((NVIDIA, RTX_3070)), dir, |_| false, false), Plan::Missing(dir.join(DLL)));
        let only_proxy = |p: &Path| p == dir.join(DLL);
        assert_eq!(plan(Some("m-int8"), Some((NVIDIA, RTX_3070)), dir, only_proxy, false), Plan::Missing(backend));
    }

    #[test]
    fn sha256_of_a_known_text() {
        let hex: String = sha256(b"abc").unwrap().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn nothing_is_settled_or_loaded_outside_a_run() {
        load();
        assert!(!loaded());
        assert!(!frame_generation_loaded());
        assert!(!module_loaded(BACKEND));
    }
}
