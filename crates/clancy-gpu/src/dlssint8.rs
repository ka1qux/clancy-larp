//! DLSS INT8: a runtime package that, on GeForce RTX 20 and 30 cards, runs DLSS Super Resolution
//! and Ray Reconstruction with INT8 networks and gives those cards DLSS frame generation. It is
//! a proxy DLL (`dlssg_sm86.dll`) with its own folder (`dlssg_sm86\`) that hooks NGX inside the
//! process, so it has to be loaded before Streamline or NGX start: [`load`] is called by the host
//! before the device is made. Nothing of it is part of clancy; the launcher fetches it.
//!
//! - `CLANCY_DLSS_INT8`: `off` (the default when unset), `auto-precision` (`auto-int8`),
//!   `auto-performance` (`auto-perf`), `m-int8`, `m-perf`, `l-int8`, `l-perf` (and the long
//!   `preset-m-precision` style names). Each names the package's Super Resolution mode and its
//!   Ray Reconstruction mode ([`modes`]).
//! - `CLANCY_DLSS_INT8_DIR`: the package's folder; unset, `dlss-int8` beside `clancy.exe`.
//! - `CLANCY_DLSS_INT8_FG`: `1` or `0`, whether the package makes the generated frames. Unset, it
//!   does when MFG Unlocker is asked for ([`frame_generation_with`]): the two both hook NGX and
//!   do not live in one process (NGX's start fails inside Streamline, which unloads its plugins,
//!   and a callback left behind in `nvngx_dlss.dll` faults at the first DLSS call), so when the
//!   package makes the frames the unlocker is not loaded.
//!
//! Only on an NVIDIA card, by the card's own vendor id (`crate::realcard`). A file missing, a
//! folder that cannot be written, a DLL that does not load: one line of the log, and the run goes
//! on without it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The package's proxy, under a private name so Windows loads it only when clancy asks.
const DLL: &str = "dlssg_sm86.dll";
/// The settings file the proxy reads beside itself.
const INI: &str = "dlssg_sm86.ini";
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
/// `1`/`0` (or `true`/`on`, `false`/`off`/`no`), else whether MFG Unlocker is asked for.
pub(crate) fn frame_generation_with(fg: Option<&str>, unlocker_asked: bool) -> bool {
    if crate::mfg::parse_enabled(fg) {
        true
    } else if crate::mfg::parse_off(fg) {
        false
    } else {
        unlocker_asked
    }
}

/// The files the package cannot start without, in `dir`.
fn required(dir: &Path) -> [PathBuf; 2] {
    [dir.join(DLL), dir.join("dlssg_sm86").join("backend").join("sm86_backend.dll")]
}

/// The settings file written before the proxy is loaded: frame generation on or off, the two
/// modes, and the package's own log in its folder.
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

/// What [`load`] does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Not asked for (`CLANCY_DLSS_INT8` unset, empty or `off`).
    Off,
    /// `CLANCY_DLSS_INT8` holds a word it does not know.
    Unknown(String),
    /// The card is not NVIDIA's (`None`: no hardware adapter was found).
    NotNvidia(Option<u32>),
    /// A file of the package is not in its folder.
    Missing(PathBuf),
    /// Write the settings and load the proxy.
    Load { modes: Modes, fg: bool },
}

/// [`load`]'s choice, from `CLANCY_DLSS_INT8` (`value`), the card's vendor id, the package's
/// folder (`dir`, with `exists` to look for a file) and whether it makes the frames (`fg`).
pub(crate) fn plan(
    value: Option<&str>,
    vendor: Option<u32>,
    dir: &Path,
    exists: impl Fn(&Path) -> bool,
    fg: bool,
) -> Plan {
    let modes = match value.map(str::trim).filter(|v| !v.is_empty()).map(modes) {
        None | Some(Ok(None)) => return Plan::Off,
        Some(Err(())) => return Plan::Unknown(value.unwrap_or_default().trim().to_owned()),
        Some(Ok(Some(modes))) => modes,
    };
    if vendor != Some(NVIDIA) {
        return Plan::NotNvidia(vendor);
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

/// MFG Unlocker asked for in a way only `clancy run` sees (its DLL found in clancy's folder):
/// told by [`note_unlocker_asked`].
static UNLOCKER_ASKED: AtomicBool = AtomicBool::new(false);

/// `clancy run` asks for MFG Unlocker ([`frame_generation`] then defaults to the package's).
/// Called before the unlocker would be loaded and before the host is made.
pub fn note_unlocker_asked() {
    UNLOCKER_ASKED.store(true, Ordering::Release);
}

fn unlocker_asked() -> bool {
    UNLOCKER_ASKED.load(Ordering::Acquire)
        || crate::mfg::enabled()
        || std::env::var_os("CLANCY_MFG_UNLOCKER_DLL").is_some_and(|v| !v.is_empty())
}

/// Whether the package, when it is loaded, makes the generated frames.
fn frame_generation() -> bool {
    frame_generation_with(std::env::var("CLANCY_DLSS_INT8_FG").ok().as_deref(), unlocker_asked())
}

/// Whether the package is asked for with frame generation and its files are there: MFG Unlocker
/// is then not loaded (`clancy run`'s `mods`), nor the built-in unlocker's patch made
/// (`crate::mfg`). The card is not looked at here: the unlocker is NVIDIA's alone too.
pub fn takes_frame_generation() -> bool {
    let value = std::env::var("CLANCY_DLSS_INT8").ok();
    let wanted = value.as_deref().is_some_and(|v| matches!(modes(v), Ok(Some(_))));
    wanted && frame_generation() && dir().is_ok_and(|dir| required(&dir).iter().all(|p| p.is_file()))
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

/// The vendor id and name of the card the host device will be made on: the first hardware
/// adapter by the high-performance order, by its own ids (`crate::realcard`).
fn host_card() -> Option<(u32, String)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory6,
    };
    // SAFETY: a factory and plain adapter queries; nothing is made on a card.
    let factory = unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()?;
    let mut index = 0;
    // SAFETY: as above.
    while let Ok(adapter) =
        unsafe { factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }
    {
        index += 1;
        let Ok(desc) = crate::realcard::desc1(&adapter) else { continue };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        return Some((desc.VendorId, String::from_utf16_lossy(&desc.Description[..end])));
    }
    None
}

/// Loads the package when `CLANCY_DLSS_INT8` asks for it: before Streamline and NGX start, so
/// the host calls this before its device is made. Once per process; every way it can fail is
/// one line of the log and the run goes on without it.
pub(crate) fn load() {
    LOADED.get_or_init(|| {
        let value = std::env::var_os("CLANCY_DLSS_INT8");
        let Some(value) = value.filter(|v| !v.is_empty()) else { return Loaded::default() };
        let Some(text) = value.to_str() else {
            tracing::warn!(?value, "DLSS INT8: CLANCY_DLSS_INT8 is not Unicode text; not loaded");
            return Loaded::default();
        };
        if matches!(modes(text), Ok(None)) {
            return Loaded::default();
        }
        let dir = match dir() {
            Ok(dir) => dir,
            Err(error) => {
                tracing::warn!(%error, "DLSS INT8: the package's folder could not be found; not loaded");
                return Loaded::default();
            }
        };
        let card = host_card();
        let fg = frame_generation();
        match plan(Some(text), card.as_ref().map(|c| c.0), &dir, Path::is_file, fg) {
            Plan::Off => Loaded::default(),
            Plan::Unknown(word) => {
                tracing::warn!(
                    "DLSS INT8: CLANCY_DLSS_INT8={word:?} is none of off, auto-precision, auto-performance, m-int8, \
                     m-perf, l-int8, l-perf; not loaded"
                );
                Loaded::default()
            }
            Plan::NotNvidia(vendor) => {
                tracing::info!(
                    vendor = format_args!("{:#06x}", vendor.unwrap_or(0)),
                    "DLSS INT8: only for NVIDIA cards; not loaded on this one"
                );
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
            Plan::Load { modes, fg } => {
                if let Some((_, name)) = &card
                    && !matches!(crate::mfg::classify_adapter_description(name), crate::mfg::Arch::AmpereTuring)
                {
                    tracing::info!(
                        card = %name,
                        "DLSS INT8: its Super Resolution and Ray Reconstruction modes act on RTX 20 and 30 cards; \
                         on others NVIDIA's own run"
                    );
                }
                let ini_path = dir.join(INI);
                if let Err(error) = std::fs::write(&ini_path, ini(modes, fg)) {
                    tracing::warn!(
                        path = %ini_path.display(), %error,
                        "DLSS INT8: its settings could not be written; not loaded"
                    );
                    return Loaded::default();
                }
                let dll = dir.join(DLL);
                match load_library(&dll) {
                    Ok(()) => {
                        tracing::info!(
                            path = %dll.display(),
                            sr = modes.sr,
                            rr = modes.rr,
                            frame_generation = fg,
                            "DLSS INT8: loaded"
                        );
                        Loaded { on: true, fg }
                    }
                    Err(error) => {
                        tracing::warn!(path = %dll.display(), %error, "DLSS INT8: the DLL did not load; running without it");
                        Loaded::default()
                    }
                }
            }
        }
    });
}

fn load_library(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated absolute path to the DLL the user asked for.
    let module = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide.as_ptr()) };
    if module.is_null() { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn frame_generation_follows_the_switch_else_the_unlocker() {
        assert!(!frame_generation_with(None, false));
        assert!(frame_generation_with(None, true));
        assert!(frame_generation_with(Some("1"), false));
        assert!(frame_generation_with(Some(" on "), false));
        assert!(!frame_generation_with(Some("0"), true));
        assert!(!frame_generation_with(Some("off"), true));
        // A word it does not know leaves the choice to the unlocker.
        assert!(frame_generation_with(Some("maybe"), true));
        assert!(!frame_generation_with(Some(""), false));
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
    }

    fn all(_: &Path) -> bool {
        true
    }

    #[test]
    fn off_unless_a_mode_is_asked_for() {
        let dir = Path::new(r"C:\c\dlss-int8");
        assert_eq!(plan(None, Some(NVIDIA), dir, all, false), Plan::Off);
        assert_eq!(plan(Some(""), Some(NVIDIA), dir, all, false), Plan::Off);
        assert_eq!(plan(Some(" OFF "), Some(NVIDIA), dir, all, true), Plan::Off);
        assert_eq!(plan(Some("turbo"), Some(NVIDIA), dir, all, false), Plan::Unknown("turbo".into()));
    }

    #[test]
    fn nvidia_cards_only() {
        let dir = Path::new(r"C:\c\dlss-int8");
        assert_eq!(plan(Some("auto-perf"), Some(0x1002), dir, all, false), Plan::NotNvidia(Some(0x1002)));
        assert_eq!(plan(Some("auto-perf"), Some(0x8086), dir, all, false), Plan::NotNvidia(Some(0x8086)));
        assert_eq!(plan(Some("auto-perf"), None, dir, all, false), Plan::NotNvidia(None));
        assert_eq!(
            plan(Some("auto-perf"), Some(NVIDIA), dir, all, true),
            Plan::Load { modes: Modes { sr: "Auto-PERF", rr: "Performance" }, fg: true }
        );
    }

    #[test]
    fn a_missing_file_is_named() {
        let dir = Path::new(r"C:\c\dlss-int8");
        let backend = dir.join("dlssg_sm86").join("backend").join("sm86_backend.dll");
        assert_eq!(plan(Some("m-int8"), Some(NVIDIA), dir, |_| false, false), Plan::Missing(dir.join(DLL)));
        let only_proxy = |p: &Path| p == dir.join(DLL);
        assert_eq!(plan(Some("m-int8"), Some(NVIDIA), dir, only_proxy, false), Plan::Missing(backend));
    }

    #[test]
    fn nothing_is_loaded_in_tests() {
        assert!(!loaded());
        assert!(!frame_generation_loaded());
    }
}
