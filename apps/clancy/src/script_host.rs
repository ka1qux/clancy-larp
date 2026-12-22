//! The script host mod of `mods\vise\` (its plugins, its Luau scripts and the mods made for
//! them), started by clancy itself. The host's own way in is an `xinput1_4.dll` stand-in beside
//! the program, which the launcher never installs; this does what that stand-in does, from the
//! mods folder.
//!
//! - Where: `<mods>\vise\vise_core.dll`, in the first folder of `mods::mod_dirs` that has one
//!   (`<clancy-root>\mods`, `<exe-dir>\mods`, `%LOCALAPPDATA%\clancy\mods`). The `vise` folder and
//!   `vise_core.dll` must be the real ones inside that mods folder: a link (symbolic link,
//!   junction) is refused, and so is a file whose real path is not under the mods folder. The host
//!   finds its plugins, scripts, profiles and `vise.ini` beside `vise_core.dll`; `mods::load_mods`
//!   reads only the top of `mods\`, so none of that folder is loaded twice. A `vise_core.dll`
//!   renamed `vise_core.dll.off` (the launcher's way of turning a mod off) is not there.
//! - When: after `mods::load_mods` (a library of `mods\` named as the host's own bridge library is
//!   in the process by then, and the host leaves that name to it), once the title is mapped, its
//!   imports bound and clancy's own hooks placed, just before the title's first code: the host is
//!   told where the title is (`vise_core_set_game_image`), started with its folder
//!   (`vise_core_bootstrap`), and waited for up to [`WAIT`] while it finds the title, hooks it and
//!   loads its plugins. The title opens some archives only while it starts, and the host watches
//!   them from its first hook; its stand-in, loaded when the process starts, is in place long
//!   before that too.
//! - Already there: a `vise_core.dll` in the process (the stand-in beside `clancy.exe`, or a mod
//!   that brings the host, started it), or the stand-in itself: not started a second time.
//! - Off: `CLANCY_VISE=0` (or `false`, `off`, `no`), `CLANCY_NO_MODS=1`, and a preload run
//!   (`CLANCY_PRELOAD`), which only prepares pipelines.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest the title waits for the host to find it, hook it and load its plugins.
pub const WAIT: Duration = Duration::from_secs(5);

/// The start of BLAKE3 of the one build the host has a profile for (1.0.2.1): on another it
/// would never find the title, and is not started.
const HOST_BUILD: &str = "b99f876b74d4a77f";

/// The host's folder inside a mods folder.
const FOLDER: &str = "vise";
/// The host's library in that folder.
const CORE: &str = "vise_core.dll";

/// `vise_core_get_status`'s states.
const STATE_STOPPED: i32 = 0;
const STATE_WAITING: i32 = 1;
const STATE_ACTIVE: i32 = 2;
const STATE_FAILED: i32 = 3;

/// Why the host is not started this run, from `CLANCY_VISE`, `CLANCY_NO_MODS`,
/// `CLANCY_PRELOAD` and whether the title is the build it knows (`known`; `None`: it is started
/// when it is there).
fn kept_out(vise: Option<&str>, no_mods: bool, preload: Option<&str>, known: bool) -> Option<&'static str> {
    if vise.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no")) {
        return Some("CLANCY_VISE=0");
    }
    if no_mods {
        return Some("CLANCY_NO_MODS=1");
    }
    if preload.is_some_and(crate::mods::switch_on) {
        return Some("a preload run (CLANCY_PRELOAD)");
    }
    if !known {
        return Some("the game is not build 1.0.2.1, the only one VISE has a profile for");
    }
    None
}

/// What the log says of the crash recovery of the title's script interpreter (`script_vm`) once
/// the host is up: `entry` is what `clancy_loader::detour_recognised` found at the interpreter's
/// entry, `active` whether the host is active. `(warn, line)`, or nothing to say.
fn recovery_note(entry: Option<bool>, active: bool) -> Option<(bool, &'static str)> {
    match entry {
        Some(true) => Some((
            false,
            "script fault recovery: VISE's detour of the script interpreter is recognised, the recovery stays on",
        )),
        Some(false) => Some((
            true,
            "script fault recovery is off for faults in scripts: another module's jump is at the script interpreter's \
             entry, so a call the game made cannot be told apart",
        )),
        None if active => Some((
            false,
            "VISE did not hook the script interpreter (see vise.log); script fault recovery as without it",
        )),
        None => None,
    }
}

/// The first `<dir>\vise\vise_core.dll` that is a file (`is_file`), with its mods folder.
fn find(dirs: &[PathBuf], is_file: impl Fn(&Path) -> bool) -> Option<(PathBuf, PathBuf)> {
    dirs.iter().find_map(|dir| {
        let core = dir.join(FOLDER).join(CORE);
        is_file(&core).then(|| (dir.clone(), core))
    })
}

/// Whether the host found in a mods folder may be loaded: neither its folder nor its library is a
/// link (`linked`), and the library's real path (`core_real`) is under the mods folder's real path
/// (`mods_real`), compared by whole components and without case (Windows paths).
fn inside(mods_real: &Path, core_real: &Path, linked: bool) -> Result<(), &'static str> {
    if linked {
        return Err("its folder or vise_core.dll is a link");
    }
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let (mods, core) = (lower(mods_real), lower(core_real));
    if core.starts_with(&mods) && core != mods {
        Ok(())
    } else {
        Err("vise_core.dll is not inside the mods folder")
    }
}

/// Who already brought the host in: the path of a `vise_core.dll` in the process
/// (`core_loaded`), else its `xinput1_4.dll` stand-in (`stand_in`, the path of that module).
fn already_there(core_loaded: Option<String>, stand_in: Option<String>) -> Option<String> {
    core_loaded
        .map(|path| format!("vise_core.dll is already in the game ({path})"))
        .or_else(|| stand_in.map(|path| format!("its xinput1_4.dll is already in the game ({path})")))
}

/// What a state of `vise_core_get_status` means for the wait: `None` while it still looks for the
/// title, else how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    Active,
    Failed,
    Stopped,
    Unknown(i32),
}

fn settled(state: i32) -> Option<Settled> {
    match state {
        STATE_WAITING => None,
        STATE_ACTIVE => Some(Settled::Active),
        STATE_FAILED => Some(Settled::Failed),
        STATE_STOPPED => Some(Settled::Stopped),
        other => Some(Settled::Unknown(other)),
    }
}

/// `vise_core_status_info_t` (40 bytes; the host accepts 24 or more).
#[repr(C)]
#[derive(Default)]
struct Status {
    size: u32,
    state: i32,
    loaded_plugins: u32,
    failed_plugins: u32,
    matched_image_base: u64,
    tick_count: u64,
    luau_watch_active: u32,
    reserved: u32,
}

/// Starts the host for the title mapped at `base` (`size` bytes), if it is in a mods folder and
/// nothing keeps it out, and waits for it up to [`WAIT`]. Says what it did in the log and to the
/// player; nothing it finds stops the game.
pub fn start(base: usize, size: u32, build: &str) {
    let no_mods = crate::mods::no_mods();
    let vise = std::env::var("CLANCY_VISE").ok();
    let preload = std::env::var("CLANCY_PRELOAD").ok();
    let dirs = crate::mods::mod_dirs();
    let Some((mods, core)) = find(&dirs, Path::is_file) else {
        return;
    };
    let known = build.starts_with(HOST_BUILD);
    if let Some(why) = kept_out(vise.as_deref(), no_mods, preload.as_deref(), known) {
        tracing::info!(path = %core.display(), "VISE not started: {why}");
        if !known {
            println!("mods           VISE: not started, {why}");
        }
        return;
    }
    if let Some(who) = already_there(loaded_module(CORE), stand_in()) {
        tracing::info!(path = %core.display(), "VISE not started again: {who}");
        println!("mods           VISE: {who}, not started again");
        // Its detour of the interpreter, if it makes one, is from that vise_core.dll.
        if !allow_detour_of(CORE) {
            tracing::warn!(
                "script fault recovery is off for faults in scripts while VISE hooks the script interpreter: its \
                 vise_core.dll is not in the game yet, so its detour cannot be told apart"
            );
        }
        return;
    }
    let root = core.parent().map(Path::to_path_buf).unwrap_or_default();
    let linked = is_link(&root) || is_link(&core);
    let checked = match (std::fs::canonicalize(&mods), std::fs::canonicalize(&core)) {
        (Ok(mods_real), Ok(core_real)) => inside(&mods_real, &core_real, linked),
        _ => Err("its path cannot be resolved"),
    };
    if let Err(why) = checked {
        tracing::warn!(path = %core.display(), "VISE not started: {why}");
        eprintln!("VISE was not started: {why} ({}).", core.display());
        return;
    }
    run(&root, &core, base, size);
}

#[cfg(windows)]
fn run(root: &Path, core: &Path, base: usize, size: u32) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    type Bootstrap = unsafe extern "C" fn(*const u16) -> i32;
    type SetImage = unsafe extern "C" fn(*const core::ffi::c_void, u64);
    type GetStatus = unsafe extern "C" fn(*mut Status) -> i32;

    let wide = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    // The time the player waits counts from here: loading it and its bootstrap (its log, its
    // profiles) are part of it.
    let begun = std::time::Instant::now();
    // Its own folder and System32 only, as its stand-in loads it: never a library of the
    // program's folder or of the current directory.
    // SAFETY: a NUL-terminated full path; the library is kept for the whole run (its worker and
    // its hooks in the title live as long as the process).
    let module = unsafe {
        LoadLibraryExW(
            wide(core).as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        // SAFETY: no other call in between.
        let code = unsafe { GetLastError() };
        tracing::warn!(path = %core.display(), error = code, "VISE did not load");
        eprintln!("VISE did not load (Windows error {code}): running without it.");
        return;
    }
    // SAFETY: lookups in the module just loaded; each is cast to the type the host declares.
    let (bootstrap, set_image, get_status) = unsafe {
        (
            GetProcAddress(module, c"vise_core_bootstrap".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, Bootstrap>(f)),
            GetProcAddress(module, c"vise_core_set_game_image".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, SetImage>(f)),
            GetProcAddress(module, c"vise_core_get_status".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, GetStatus>(f)),
        )
    };
    let Some(bootstrap) = bootstrap else {
        tracing::warn!(path = %core.display(), "VISE not started: vise_core.dll has no vise_core_bootstrap");
        eprintln!("VISE was not started: its vise_core.dll is not one clancy knows ({}).", core.display());
        return;
    };
    if let Some(set_image) = set_image {
        // SAFETY: the mapped title, which stays mapped for the whole run; the host checks it
        // against its profiles before it uses it.
        unsafe { set_image(base as *const core::ffi::c_void, u64::from(size)) };
    }
    // SAFETY: a NUL-terminated folder path, read during the call.
    let started = unsafe { bootstrap(wide(root).as_ptr()) };
    if started != 1 {
        tracing::warn!(path = %root.display(), result = started, "VISE did not start (see vise.log in its folder)");
        eprintln!("VISE did not start (see {}): running without it.", root.join("vise.log").display());
        return;
    }
    tracing::info!(path = %root.display(), base = %format_args!("{base:#x}"), hint = set_image.is_some(), "VISE started");
    // Its detour of the script interpreter, made once it finds the title, is told apart by
    // this module (`clancy_loader::allow_detour_module`).
    allow_detour_of(CORE);
    let Some(get_status) = get_status else {
        println!("mods           VISE: started from {} (its state cannot be read)", root.display());
        return;
    };
    let status = || {
        let mut s = Status { size: std::mem::size_of::<Status>() as u32, ..Status::default() };
        // SAFETY: our own struct, its size given as the host asks.
        let ok = unsafe { get_status(&mut s) } != 0;
        ok.then_some(s)
    };
    let mut last;
    let outcome = loop {
        last = status();
        if let Some(end) = last.as_ref().and_then(|s| settled(s.state)) {
            break Some(end);
        }
        if begun.elapsed() >= WAIT {
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let ms = begun.elapsed().as_millis();
    let log = root.join("vise.log");
    let (loaded, failed, matched) = last.map_or((0, 0, 0), |s| (s.loaded_plugins, s.failed_plugins, s.matched_image_base));
    match outcome {
        Some(Settled::Active) => {
            tracing::info!(
                loaded,
                failed,
                matched = %format_args!("{matched:#x}"),
                same = matched == base as u64,
                ms,
                "VISE active: the title found and hooked, plugins loaded"
            );
            println!(
                "mods           VISE: active after {ms} ms, {loaded} plugins loaded, {failed} failed (log: {})",
                log.display()
            );
        }
        Some(end) => {
            tracing::warn!(?end, ms, "VISE stopped before it was active (see {})", log.display());
            eprintln!("VISE stopped before it was active (see {}): running without it.", log.display());
        }
        None => {
            tracing::warn!(
                ms,
                "VISE still looking for the title after {} s: the title starts now and VISE goes on by itself \
                 (a build it has no profile for is never found; see {})",
                WAIT.as_secs(),
                log.display()
            );
            println!("mods           VISE: not active after {ms} ms, the title starts (log: {})", log.display());
        }
    }
    let active = outcome == Some(Settled::Active);
    if let Some((warn, line)) = recovery_note(clancy_loader::detour_recognised(base), active) {
        if warn {
            tracing::warn!("{line}");
        } else {
            tracing::info!("{line}");
        }
    }
}

/// Names the module `name` in the process, its whole image, to the script interpreter's crash
/// recovery as the one whose detour it may go through. Whether it is in the process.
#[cfg(windows)]
fn allow_detour_of(name: &str) -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a lookup by a NUL-terminated name; nothing is loaded.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
    if module == 0 {
        return false;
    }
    // The image's size from its own headers, which stay mapped while it is loaded.
    // SAFETY: a loaded module's DOS header (e_lfanew at +0x3c) and optional header
    // (SizeOfImage at +0x50 from the PE signature), both in its first page.
    let size = unsafe {
        let pe = module + (std::ptr::read_unaligned((module + 0x3c) as *const u32) as usize);
        std::ptr::read_unaligned((pe + 0x50) as *const u32) as usize
    };
    clancy_loader::allow_detour_module(module, module + size);
    true
}

#[cfg(not(windows))]
fn allow_detour_of(_name: &str) -> bool {
    false
}

#[cfg(not(windows))]
fn run(_root: &Path, _core: &Path, _base: usize, _size: u32) {}

/// Whether `path` is a link (a reparse point: symbolic link, junction).
#[cfg(windows)]
fn is_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The path of a module of that file name in the process, if there is one.
#[cfg(windows)]
fn loaded_module(name: &str) -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a lookup by a NUL-terminated name; nothing is loaded.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    // SAFETY: our own buffer and its length.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

#[cfg(not(windows))]
fn loaded_module(_name: &str) -> Option<String> {
    None
}

/// The host's `xinput1_4.dll` stand-in, if it is in the process: an `xinput1_4.dll` that exports
/// `vise_xinput_proxy_marker` (Windows' own does not).
#[cfg(windows)]
fn stand_in() -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let path = loaded_module("xinput1_4.dll")?;
    let wide: Vec<u16> = "xinput1_4.dll".encode_utf16().chain(Some(0)).collect();
    // SAFETY: lookups in a module of the process; nothing is loaded or called.
    let marked = unsafe {
        let module = GetModuleHandleW(wide.as_ptr());
        !module.is_null() && GetProcAddress(module, c"vise_xinput_proxy_marker".as_ptr().cast()).is_some()
    };
    marked.then_some(path)
}

#[cfg(not(windows))]
fn stand_in() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_unless_a_switch_keeps_it_out() {
        assert_eq!(kept_out(None, false, None, true), None);
        for on in ["1", "on", "true", "", "anything"] {
            assert_eq!(kept_out(Some(on), false, None, true), None, "{on:?}");
        }
        for off in ["0", "false", "OFF", " no ", "No"] {
            assert_eq!(kept_out(Some(off), false, None, true), Some("CLANCY_VISE=0"), "{off:?}");
        }
        assert_eq!(kept_out(None, true, None, true), Some("CLANCY_NO_MODS=1"));
        assert_eq!(kept_out(Some("1"), true, None, true), Some("CLANCY_NO_MODS=1"), "no mods means none");
        for preload in ["1", "on", "TRUE", "yes "] {
            assert_eq!(kept_out(None, false, Some(preload), true), Some("a preload run (CLANCY_PRELOAD)"), "{preload:?}");
        }
        assert_eq!(kept_out(None, false, Some("0"), true), None);
        assert_eq!(kept_out(None, false, Some(""), true), None);
    }

    /// Another build: never found by the host, so not started (no 5 s wait for nothing).
    #[test]
    fn another_build_does_not_start_it() {
        let why = kept_out(None, false, None, false);
        assert_eq!(why, Some("the game is not build 1.0.2.1, the only one VISE has a profile for"));
        assert_eq!(kept_out(Some("0"), false, None, false), Some("CLANCY_VISE=0"), "the switch is said first");
        assert!("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93".starts_with(HOST_BUILD));
        assert_eq!(
            clancy_game::identify("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").map(|b| b.blake3),
            Some("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
        );
    }

    #[test]
    fn the_log_says_whether_script_fault_recovery_stays_on() {
        let (warn, line) = recovery_note(Some(true), true).unwrap();
        assert!(!warn && line.contains("recognised"), "{line}");
        let (warn, line) = recovery_note(Some(false), true).unwrap();
        assert!(warn && line.contains("recovery is off"), "{line}");
        assert!(recovery_note(Some(false), false).is_some_and(|(w, _)| w), "said even before it is active");
        let (warn, line) = recovery_note(None, true).unwrap();
        assert!(!warn && line.contains("did not hook"), "{line}");
        assert_eq!(recovery_note(None, false), None, "its hook may still come");
    }

    #[test]
    fn the_first_mods_folder_with_the_host_is_the_one() {
        let dirs = [PathBuf::from(r"C:\c\mods"), PathBuf::from(r"C:\c\bin\mods"), PathBuf::from(r"C:\l\clancy\mods")];
        let there = |at: &'static [&'static str]| move |p: &Path| at.iter().any(|a| Path::new(a) == p);
        assert_eq!(find(&dirs, there(&[])), None);
        assert_eq!(
            find(&dirs, there(&[r"C:\c\bin\mods\vise\vise_core.dll", r"C:\l\clancy\mods\vise\vise_core.dll"])),
            Some((PathBuf::from(r"C:\c\bin\mods"), PathBuf::from(r"C:\c\bin\mods\vise\vise_core.dll")))
        );
        assert_eq!(
            find(&dirs, there(&[r"C:\l\clancy\mods\vise\vise_core.dll", r"C:\c\mods\vise\vise_core.dll"])),
            Some((PathBuf::from(r"C:\c\mods"), PathBuf::from(r"C:\c\mods\vise\vise_core.dll")))
        );
        // At the top of mods\, or turned off, it is not the host's folder.
        assert_eq!(find(&dirs, there(&[r"C:\c\mods\vise_core.dll", r"C:\c\mods\vise\vise_core.dll.off"])), None);
    }

    #[test]
    fn only_a_real_file_inside_the_mods_folder_is_loaded() {
        let mods = Path::new(r"\\?\C:\Games\Clancy\mods");
        assert_eq!(inside(mods, Path::new(r"\\?\C:\Games\Clancy\mods\vise\vise_core.dll"), false), Ok(()));
        assert_eq!(inside(mods, Path::new(r"\\?\c:\games\CLANCY\Mods\vise\vise_core.dll"), false), Ok(()), "case");
        for outside in [
            r"\\?\C:\Games\Clancy\mods2\vise\vise_core.dll",
            r"\\?\C:\Games\Clancy\vise\vise_core.dll",
            r"\\?\D:\elsewhere\vise_core.dll",
            r"\\?\C:\Games\Clancy\mods",
        ] {
            assert!(inside(mods, Path::new(outside), false).is_err(), "{outside}");
        }
        assert_eq!(
            inside(mods, Path::new(r"\\?\C:\Games\Clancy\mods\vise\vise_core.dll"), true),
            Err("its folder or vise_core.dll is a link")
        );
    }

    #[test]
    fn a_host_already_in_the_game_is_not_started_again() {
        assert_eq!(already_there(None, None), None);
        let core = already_there(Some(r"C:\g\bin\vise_core.dll".into()), Some(r"C:\g\bin\xinput1_4.dll".into()));
        assert_eq!(core.as_deref(), Some(r"vise_core.dll is already in the game (C:\g\bin\vise_core.dll)"));
        let stand_in = already_there(None, Some(r"C:\g\bin\xinput1_4.dll".into()));
        assert_eq!(stand_in.as_deref(), Some(r"its xinput1_4.dll is already in the game (C:\g\bin\xinput1_4.dll)"));
    }

    #[test]
    fn the_wait_ends_on_any_state_but_looking_for_the_title() {
        assert_eq!(settled(STATE_WAITING), None);
        assert_eq!(settled(STATE_ACTIVE), Some(Settled::Active));
        assert_eq!(settled(STATE_FAILED), Some(Settled::Failed));
        assert_eq!(settled(STATE_STOPPED), Some(Settled::Stopped));
        assert_eq!(settled(7), Some(Settled::Unknown(7)));
    }

    #[test]
    fn the_status_is_the_hosts_40_bytes() {
        assert_eq!(std::mem::size_of::<Status>(), 40);
        assert_eq!(std::mem::offset_of!(Status, matched_image_base), 16);
        assert_eq!(std::mem::offset_of!(Status, tick_count), 24);
    }

    /// The host's real folder in a temporary mods folder: found, and inside it after the paths are
    /// resolved as `start` resolves them.
    #[test]
    fn a_host_folder_on_disk_is_found_and_inside() {
        let mods = std::env::temp_dir().join(format!("clancy-script-host-{}", std::process::id())).join("mods");
        let core = mods.join(FOLDER).join(CORE);
        std::fs::create_dir_all(core.parent().unwrap()).unwrap();
        std::fs::write(&core, b"not a library").unwrap();
        let found = find(std::slice::from_ref(&mods), Path::is_file);
        assert_eq!(found, Some((mods.clone(), core.clone())));
        let linked = is_link(core.parent().unwrap()) || is_link(&core);
        assert!(!linked);
        let checked = inside(&std::fs::canonicalize(&mods).unwrap(), &std::fs::canonicalize(&core).unwrap(), linked);
        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
        assert_eq!(checked, Ok(()));
    }
}
