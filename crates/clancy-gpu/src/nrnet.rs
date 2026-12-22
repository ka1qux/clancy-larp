//! A neural rendering network on AMD RX 7000 and RX 9000 cards, on the picture FSR upscales
//! (`CLANCY_NEURAL_RENDERING=1`, or the `F10` row `neural_rendering`; off by default,
//! experimental).
//!
//! The network is NVIDIA's DLSS neural rendering network, run on the card's own D3D12 device by a
//! third-party library the launcher fetches into `nr\` beside `clancy.exe` ([`LIBRARY`]), with a
//! model the launcher makes from the player's own copy of NVIDIA's `nvngx_dlssnr.dll`
//! (in the model folder beside the library). Nothing of it ships with the layer. The library is loaded from that folder
//! only, and only when its SHA-256 is the one pinned here ([`LIBRARY_SHA256`]); the file is held
//! open against writes from the check until it is loaded. Any other file, or none, and nothing is
//! loaded.
//!
//! The library works on one picture in place, with the depth, the motion vectors and the exposure
//! of the frame: the inputs FSR's dispatch already has (`crate::fsr`). Before FSR (the default) it
//! gets a copy of the colour at the render size, of the layer's, and FSR upscales that copy in
//! place of the title's colour; the title's texture is not written. After FSR
//! (`CLANCY_NEURAL_RENDERING_AFTER=1`) it works on FSR's output, at the output size, which costs
//! more. A frame it does not run on (not ready yet, refused) goes on as FSR would make it.
//!
//! The network changes the look of the picture by design, so it is off unless asked for, on
//! these cards only (never offered on NVIDIA's or Intel's), and it never reuses frames nor runs
//! below the picture's size: each frame shown is one it made.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;

/// The library's file name, as the launcher saves it in [`FOLDER`].
pub const LIBRARY: &str = "neural_amd.dll";
/// The SHA-256 of the only build of the library that is loaded (its 1.4.2 release, ABI 2,
/// 7,335,246 bytes), lower case.
pub const LIBRARY_SHA256: &str = "1e33ee940b99813d2d5749af0d3095300b45666b810e378f3f5f5ab2c4378c94";
/// Its size: another is refused before a byte is read.
pub const LIBRARY_BYTES: u64 = 7_335_246;
/// What the library loads by name itself, later (AMD's driver extension, the Vulkan loader, the
/// shader compiler): loaded first from System32, so that its own loads by name get these and
/// never search the program's folder, the current folder or the PATH.
const PRELOADED: [&str; 3] = ["amdxc64.dll", "vulkan-1.dll", "d3dcompiler_47.dll"];
/// The folder beside `clancy.exe` the launcher puts it in.
pub const FOLDER: &str = "nr";
/// The model's folder beside the library, by the name the library looks for, and the models it
/// takes (one is enough).
const MODEL_FOLDER: &str = "dlssnr-amd";
const MODELS: [&str; 2] = ["CC_SMALL_FP8.bin", "CC_SILVER_AARDWOLD.bin"];
/// The version of the library's C interface these declarations follow.
const ABI: u32 = 2;

/// The library's frame description.
#[repr(C)]
struct Frame {
    size: u32,
    flags: u32,
    list: *mut c_void,
    /// Worked on in place; it and the exposure in the common state before and after.
    output: *mut c_void,
    /// These two readable by compute.
    depth: *mut c_void,
    motion: *mut c_void,
    exposure: *mut c_void,
    width: u32,
    height: u32,
    motion_w: u32,
    motion_h: u32,
    depth_w: u32,
    depth_h: u32,
    /// A vector times this is a fraction of the screen.
    motion_scale_x: f32,
    motion_scale_y: f32,
    pre_exposure: f32,
    /// Frames rebuilt after each one the network runs on: always 0 here.
    reuse_frames: u32,
    /// The network's size as a part of the output's: always 1 here.
    scale: f32,
    reserved: u32,
}

/// The library's status.
#[repr(C)]
struct Status {
    size: u32,
    building: u32,
    gpu_ms: f32,
    reserved: u32,
    vram_bytes: u64,
    network: [u8; 64],
    why: [u8; 256],
}

const _: () = {
    assert!(std::mem::size_of::<Frame>() == 96);
    assert!(std::mem::offset_of!(Frame, list) == 8);
    assert!(std::mem::offset_of!(Frame, width) == 48);
    assert!(std::mem::offset_of!(Frame, reuse_frames) == 84);
    assert!(std::mem::offset_of!(Frame, scale) == 88);
    assert!(std::mem::size_of::<Status>() == 344);
    assert!(std::mem::offset_of!(Status, vram_bytes) == 16);
    assert!(std::mem::offset_of!(Status, why) == 88);
};

impl Status {
    fn empty() -> Status {
        Status {
            size: size_of::<Status>() as u32,
            building: 0,
            gpu_ms: 0.0,
            reserved: 0,
            vram_bytes: 0,
            network: [0; 64],
            why: [0; 256],
        }
    }
}

/// The record's results: it ran; it is not ready yet; it cannot run. The last two leave the
/// picture as it was.
const RAN: u32 = 0;
#[cfg(test)]
const WAITING: u32 = 1;
const FAILED: u32 = 2;

/// The frame's flags.
const HDR: u32 = 1;
const DEPTH_INVERTED: u32 = 2;
const RESET: u32 = 4;
const AUTO_EXPOSURE: u32 = 8;

/// Refused frames in a row before it is given up for the run (the network's preparation answers
/// "not ready", which does not count).
const GIVE_UP_AFTER: u32 = 30;

type Create = unsafe extern "C" fn(*mut c_void) -> u32;
type Record = unsafe extern "C" fn(*const Frame, *mut u64) -> u32;
type FrameDone = unsafe extern "C" fn(u64);
type GetStatus = unsafe extern "C" fn(*mut Status);
type Release = unsafe extern "C" fn() -> u32;

/// The library's calls; it locks for itself.
struct Api {
    record: Record,
    frame_done: FrameDone,
    status: GetStatus,
    release: Release,
}

// --- Asked for, and why it does nothing -------------------------------------

const WANT_UNSET: u8 = 0;
const WANT_OFF: u8 = 1;
const WANT_ON: u8 = 2;

/// The settings' row (`WANT_UNSET`: `CLANCY_NEURAL_RENDERING` decides).
static WANTED: AtomicU8 = AtomicU8::new(WANT_UNSET);

fn env_requested() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let on = clancy_core::switch::on("CLANCY_NEURAL_RENDERING");
        if on {
            tracing::info!(
                "CLANCY_NEURAL_RENDERING=1: the neural rendering network asked for (experimental; AMD RX 7000 and RX 9000 \
                 under FSR)"
            );
        }
        on
    })
}

/// The row's state with the variable under it: the row wins once touched.
fn wants(wanted: u8, env: impl FnOnce() -> bool) -> bool {
    match wanted {
        WANT_ON => true,
        WANT_OFF => false,
        _ => env(),
    }
}

/// Whether the player asked for it (the row, else the variable).
pub fn requested() -> bool {
    wants(WANTED.load(Relaxed), env_requested)
}

/// The settings' row, live: off lets go of what the network holds once the lists that use it are
/// done.
pub fn set(on: bool) {
    WANTED.store(if on { WANT_ON } else { WANT_OFF }, Relaxed);
    if !on {
        release();
    }
}

/// Whether it runs on FSR's output (`CLANCY_NEURAL_RENDERING_AFTER=1`) rather than on the colour
/// FSR is given.
pub(crate) fn after_upscaling() -> bool {
    static AFTER: OnceLock<bool> = OnceLock::new();
    *AFTER.get_or_init(|| {
        let after = clancy_core::switch::on("CLANCY_NEURAL_RENDERING_AFTER");
        if after && requested() {
            tracing::info!("CLANCY_NEURAL_RENDERING_AFTER=1: the network runs on FSR's output, at the output size");
        }
        after
    })
}

/// Whether the row is shown at all: on an AMD card only (never on NVIDIA's or Intel's, nor before
/// the device is made).
pub fn offered() -> bool {
    crate::rayregen::offered()
}

/// Whether a card of this generation runs it: RX 7000 (RDNA 3) and RX 9000 (RDNA 4).
pub(crate) fn card_runs(generation: Option<crate::amdgen::AmdGen>) -> bool {
    matches!(generation, Some(crate::amdgen::AmdGen::Rdna3 | crate::amdgen::AmdGen::Rdna4))
}

/// Why it does nothing as things stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unused {
    /// Not an AMD RX 7000 or RX 9000 card.
    Card,
    /// FSR does not upscale.
    Upscaler,
    /// The library is not in `nr\`.
    Library,
    /// The library in `nr\` is not the pinned build.
    Pinned,
    /// No model beside the library.
    Model,
    /// The library did not load, refused the device, or refused frames many times in a row.
    Refused,
}

impl Unused {
    /// The message key the menu says it with.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Unused::Card => "status.neural_rendering_card",
            Unused::Upscaler => "status.neural_rendering_upscaler",
            Unused::Library => "status.neural_rendering_library",
            Unused::Pinned => "status.neural_rendering_pinned",
            Unused::Model => "status.neural_rendering_model",
            Unused::Refused => "status.neural_rendering_refused",
        }
    }
}

/// [`unused`] from its parts. The card goes first: on another card nothing else matters; then the
/// upscaler, then the files (`files`: why they do not do, if they do not), then the run's refusal.
pub(crate) fn unused_why(card: bool, fsr: bool, files: Option<Unused>, refused: bool) -> Option<Unused> {
    if !card {
        Some(Unused::Card)
    } else if !fsr {
        Some(Unused::Upscaler)
    } else if let Some(why) = files {
        Some(why)
    } else if refused {
        Some(Unused::Refused)
    } else {
        None
    }
}

/// `nr\` beside `clancy.exe`: the one folder the library is loaded from.
fn folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(FOLDER))
}

/// Whether `folder` holds a model the library takes (a file of some size).
fn model_present(folder: &Path) -> bool {
    let models = folder.join(MODEL_FOLDER);
    MODELS.iter().any(|m| models.join(m).metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
}

/// What is missing from `folder`, by a look at the files (the hash is checked at the load).
fn files_missing(folder: &Path) -> Option<Unused> {
    if !folder.join(LIBRARY).is_file() {
        Some(Unused::Library)
    } else if !model_present(folder) {
        Some(Unused::Model)
    } else {
        None
    }
}

/// The files' state: the load's answer once it has run, else a look at the folder (once).
fn files() -> Option<Unused> {
    match LOADED.get() {
        Some(Err(Failure::Files(why))) => Some(*why),
        Some(_) => None,
        None => {
            static LOOKED: OnceLock<Option<Unused>> = OnceLock::new();
            *LOOKED.get_or_init(|| folder().map_or(Some(Unused::Library), |f| files_missing(&f)))
        }
    }
}

/// Whether the run gave it up: the library refused, or did not load, or stopped.
fn refused() -> bool {
    matches!(LOADED.get(), Some(Err(Failure::Refused(_)))) || STOPPED.load(Relaxed)
}

/// Why the row does nothing on this PC as things stand, `None` when it does what it says.
pub(crate) fn unused() -> Option<Unused> {
    let card = card_runs(crate::amdgen::host()) && crate::host::host_if_initialized().is_some_and(|h| h.is_amd());
    let fsr = crate::dlss::upscaler() == crate::dlss::FSR;
    unused_why(card, fsr, if card { files() } else { None }, refused())
}

/// Whether the row is dimmed: it does nothing as things stand.
pub fn dimmed() -> bool {
    unused().is_some()
}

/// For the settings menu: why the row does nothing, or what the network does now; empty with
/// nothing to say.
pub fn status() -> String {
    if let Some(why) = unused() {
        return clancy_core::i18n::text(why.key()).to_owned();
    }
    if !requested() {
        return String::new();
    }
    let Some(Ok(api)) = LOADED.get() else {
        return clancy_core::i18n::text("status.neural_rendering_building").to_owned();
    };
    let info = read_status(api);
    if info.building != 0 {
        return clancy_core::i18n::text("status.neural_rendering_building").to_owned();
    }
    if !RAN_LAST.load(Relaxed) {
        return clancy_core::i18n::text("status.neural_rendering_waiting").to_owned();
    }
    let mb = info.vram_bytes.saturating_add(SCRATCH_BYTES.load(Relaxed)) >> 20;
    let ms = format!("{:.1}", info.gpu_ms);
    clancy_core::i18n::format("status.neural_rendering_running", &[&ms, &mb])
}

// --- Loading -------------------------------------------------------------------

/// Why the library is not there to use.
enum Failure {
    /// Its files are not as they must be.
    Files(Unused),
    /// It did not load, or refused the device.
    Refused(String),
}

static LOADED: OnceLock<Result<Api, Failure>> = OnceLock::new();

/// The SHA-256 of `data` as 64 lower-case hex digits.
fn hex(digest: &[u8; 32]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `digest` is the pinned build's.
pub(crate) fn pinned(digest: &str) -> bool {
    digest.eq_ignore_ascii_case(LIBRARY_SHA256)
}

/// Opens the library at `path` against writes and deletion and checks its SHA-256: the open file,
/// to keep until the library is loaded, or why not.
fn open_pinned(path: &Path) -> Result<std::fs::File, Failure> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    // Others may read it (the loader does), not write, rename or delete it while it is open.
    const FILE_SHARE_READ: u32 = 1;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| Failure::Refused(format!("{} could not be opened: {e}", path.display())))?;
    let size = file.metadata().map_or(0, |m| m.len());
    if size != LIBRARY_BYTES {
        tracing::warn!(path = %path.display(), size, pinned = LIBRARY_BYTES, "neural rendering: the library is not the pinned build's size; not loaded");
        return Err(Failure::Files(Unused::Pinned));
    }
    let mut data = Vec::with_capacity(LIBRARY_BYTES as usize);
    (&mut file).take(LIBRARY_BYTES).read_to_end(&mut data)
        .map_err(|e| Failure::Refused(format!("{} could not be read: {e}", path.display())))?;
    let digest = crate::dlssint8::sha256(&data).ok_or_else(|| Failure::Refused("SHA-256 not available".to_owned()))?;
    let found = hex(&digest);
    if !pinned(&found) {
        tracing::warn!(
            path = %path.display(),
            found,
            pinned = LIBRARY_SHA256,
            "neural rendering: the library is not the pinned build; not loaded"
        );
        return Err(Failure::Files(Unused::Pinned));
    }
    Ok(file)
}

/// `FILE_ATTRIBUTE_REPARSE_POINT`: a junction or a link.
const REPARSE_POINT: u32 = 0x400;

/// Whether `attributes` are a reparse point's (a junction or a link, whose target can change
/// between the check and the load).
pub(crate) fn is_reparse(attributes: u32) -> bool {
    attributes & REPARSE_POINT != 0
}

/// Refuses `nr\` or the library when either is a junction or a link.
fn refuse_links(folder: &Path, path: &Path) -> Result<(), Failure> {
    use std::os::windows::fs::MetadataExt;
    for p in [folder, path] {
        let attributes = std::fs::symlink_metadata(p).map_err(|e| Failure::Refused(format!("{}: {e}", p.display())))?.file_attributes();
        if is_reparse(attributes) {
            return Err(Failure::Refused(format!("{} is a junction or a link; the library is loaded only from a real folder", p.display())));
        }
    }
    Ok(())
}

/// Loads [`PRELOADED`] from System32 (kept for the run; one already in the process is taken as
/// it is).
fn preload() -> Result<(), Failure> {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    for name in PRELOADED {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: a NUL-ended name, looked for in System32 only.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(Failure::Refused(format!("{name} is not in System32 ({})", std::io::Error::last_os_error())));
        }
    }
    Ok(())
}

fn export(module: usize, name: &std::ffi::CStr) -> Result<usize, Failure> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: a loaded module and a NUL-ended name.
    match unsafe { GetProcAddress(module as _, name.as_ptr().cast()) } {
        Some(f) => Ok(f as usize),
        None => Err(Failure::Refused(format!("{LIBRARY} has no {}", name.to_string_lossy()))),
    }
}

/// Checks and loads the library in `folder` and gives it the host's device.
fn load(device: &ID3D12Device, folder: &Path) -> Result<Api, Failure> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    if let Some(why) = files_missing(folder) {
        return Err(Failure::Files(why));
    }
    let path = folder.join(LIBRARY);
    if !path.is_absolute() {
        return Err(Failure::Refused(format!("{} is not an absolute path", path.display())));
    }
    // Held open, read-shared only, from the hash to the load: the file loaded is the file checked.
    let held = open_pinned(&path)?;
    // With the file held: neither `nr\` nor the file a junction or a link, which the loader's own
    // open by path would follow.
    refuse_links(folder, &path)?;
    preload()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-ended absolute path to the checked file; what it imports (all the system's)
    // comes from System32 only, never its folder, the current folder or the PATH.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    drop(held);
    if module.is_null() {
        return Err(Failure::Refused(format!("{} did not load: {}", path.display(), std::io::Error::last_os_error())));
    }
    let module = module as usize;
    // SAFETY: the library's exports, of these signatures (its ABI 2), checked by `vnr_abi` below.
    let (abi, create, api) = unsafe {
        (
            std::mem::transmute::<usize, unsafe extern "C" fn() -> u32>(export(module, c"vnr_abi")?),
            std::mem::transmute::<usize, Create>(export(module, c"vnr_create")?),
            Api {
                record: std::mem::transmute::<usize, Record>(export(module, c"vnr_record")?),
                frame_done: std::mem::transmute::<usize, FrameDone>(export(module, c"vnr_frame_done")?),
                status: std::mem::transmute::<usize, GetStatus>(export(module, c"vnr_status")?),
                release: std::mem::transmute::<usize, Release>(export(module, c"vnr_release")?),
            },
        )
    };
    // SAFETY: takes nothing.
    let made_for = unsafe { abi() };
    if made_for != ABI {
        return Err(Failure::Refused(format!("{LIBRARY} is of another interface ({made_for}, not {ABI})")));
    }
    // SAFETY: the live host device, which the library keeps a reference to.
    let code = unsafe { create(device.as_raw()) };
    if code != 0 {
        return Err(Failure::Refused(format!("{LIBRARY} refused the device ({code}): {}", text(&read_status(&api).why))));
    }
    Ok(api)
}

/// Loads on a thread of its own, once: the hash and the library's own start must not hold the
/// render thread.
fn start() {
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        let task = || {
            let result = match (crate::host::host(), folder()) {
                (Some(host), Some(folder)) => load(&host.device, &folder),
                _ => Err(Failure::Refused("no device or no program folder".to_owned())),
            };
            match &result {
                Ok(_) => tracing::info!(library = LIBRARY, "neural rendering: the library loaded (pinned SHA-256)"),
                Err(Failure::Files(why)) => {
                    tracing::warn!(why = ?why, "neural rendering: not loaded; FSR upscales as without it")
                }
                Err(Failure::Refused(why)) => {
                    tracing::warn!(why, "neural rendering: off for the run; FSR upscales as without it")
                }
            }
            let _ = LOADED.set(result);
        };
        if let Err(err) = std::thread::Builder::new().name("clancy neural rendering".into()).spawn(task) {
            tracing::warn!(%err, "neural rendering: its loading thread did not start");
            let _ = LOADED.set(Err(Failure::Refused(err.to_string())));
        }
    });
}

fn read_status(api: &Api) -> Status {
    let mut status = Status::empty();
    // SAFETY: a status of the size it says.
    unsafe { (api.status)(&mut status) };
    status
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

// --- Frames ----------------------------------------------------------------------

/// One dispatch's inputs, in the library's terms.
#[derive(Clone, Copy)]
pub(crate) struct FrameInputs {
    pub output: *mut c_void,
    pub depth: *mut c_void,
    pub vectors: *mut c_void,
    /// Null where there is none to give.
    pub exposure: *mut c_void,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    /// What brings a vector to pixels of its own extent.
    pub vectors_scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
    pub hdr: bool,
    pub auto_exposure: bool,
    pub depth_inverted: bool,
    pub vectors_at_output: bool,
    /// Before FSR (on the render-size copy) or after it (on the output).
    pub before: bool,
}

/// The library's frame for `i`; `stale`: the network did not run on the frame before, so what it
/// kept of the past is not this frame's.
fn frame_of(list: *mut c_void, i: &FrameInputs, stale: bool) -> Frame {
    let vectors = if i.vectors_at_output { i.upscale } else { i.render };
    let part = |axis: usize| {
        let scale = if i.vectors_scale[axis] == 0.0 { 1.0 } else { i.vectors_scale[axis] };
        scale / vectors[axis].max(1) as f32
    };
    let flag = |on: bool, bit: u32| if on { bit } else { 0 };
    let [width, height] = if i.before { i.render } else { i.upscale };
    Frame {
        size: size_of::<Frame>() as u32,
        flags: flag(i.hdr, HDR)
            | flag(i.depth_inverted, DEPTH_INVERTED)
            | flag(i.reset || stale, RESET)
            | flag(i.auto_exposure || i.exposure.is_null(), AUTO_EXPOSURE),
        list,
        output: i.output,
        depth: i.depth,
        motion: i.vectors,
        exposure: i.exposure,
        width,
        height,
        motion_w: vectors[0],
        motion_h: vectors[1],
        depth_w: i.render[0],
        depth_h: i.render[1],
        motion_scale_x: part(0),
        motion_scale_y: part(1),
        pre_exposure: if i.pre_exposure.is_finite() && i.pre_exposure > 0.0 { i.pre_exposure } else { 1.0 },
        // Never a frame shown that the network did not make, never a smaller network.
        reuse_frames: 0,
        scale: 1.0,
        reserved: 0,
    }
}

/// How the frames before went.
#[derive(Default)]
struct Run {
    ran_last: bool,
    refused: u32,
}

impl Run {
    fn stale(&self) -> bool {
        !self.ran_last
    }

    /// A frame ended with `result`; true when it is time to give up.
    fn ended(&mut self, result: u32) -> bool {
        self.ran_last = result == RAN;
        self.refused = if result == FAILED { self.refused + 1 } else { 0 };
        self.refused >= GIVE_UP_AFTER
    }
}

/// The library's ticket for one recorded frame: given back once the list has run or was dropped.
struct Done {
    token: u64,
    api: &'static Api,
}

impl Drop for Done {
    fn drop(&mut self) {
        // SAFETY: a token of the library's, given back once.
        unsafe { (self.api.frame_done)(self.token) };
        // A list's retirement may hold a list lock: never take the recording lock here (the
        // recording thread takes them the other way round).
        release_pending(self.api, false);
    }
}

/// A release asked for and not finished (the library lets go of what running lists use only
/// once they are done): asked again at each ticket given back and before each record, so that a
/// finished release never tears down a network started after it.
fn release_pending(api: &Api, request: bool) -> bool {
    static PENDING: Mutex<bool> = Mutex::new(false);
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if request || *pending {
        // SAFETY: the library retires what lists still use at their tickets.
        *pending = unsafe { (api.release)() } != 0;
    }
    *pending
}

/// Card memory of the layer's copies of the colour.
static SCRATCH_BYTES: AtomicU64 = AtomicU64::new(0);
/// Whether the last frame given to it ran, for the menu.
static RAN_LAST: AtomicBool = AtomicBool::new(false);
/// Given up for the run after refused frames in a row.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// Frames it ran on this run.
static RAN_FRAMES: AtomicU64 = AtomicU64::new(0);

/// A render-size copy of the colour, of the layer's, in the common state between uses.
struct Scratch {
    texture: ID3D12Resource,
    desc: D3D12_RESOURCE_DESC,
    bytes: u64,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        SCRATCH_BYTES.fetch_sub(self.bytes, Relaxed);
    }
}

impl Scratch {
    fn make(desc: D3D12_RESOURCE_DESC) -> Option<Arc<Self>> {
        let device = &crate::host::host()?.device;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: the colour's format, a private default heap, the common state.
        let bytes = unsafe {
            device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut texture)
                .ok()?;
            device.GetResourceAllocationInfo(0, &[desc]).SizeInBytes
        };
        let texture = texture?;
        // The layer's copy of a picture around the upscaler, as the sharpening pass's.
        crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &texture);
        SCRATCH_BYTES.fetch_add(bytes, Relaxed);
        Some(Arc::new(Self { texture, desc, bytes }))
    }

    fn change(&self, list: &HostList, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) {
        // SAFETY: the list holds this copy until it has run.
        unsafe { list.list.ResourceBarrier(&[crate::host::transition(&self.texture, before, after)]) };
    }

    /// Copies the valid render rectangle of `from`, which stands where a copy reads it.
    fn copy(&self, list: &HostList, from: &ID3D12Resource) {
        let at = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed for the recording call.
            pResource: unsafe { std::mem::transmute_copy(resource) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let region = D3D12_BOX { right: self.desc.Width as u32, bottom: self.desc.Height, back: 1, ..Default::default() };
        self.change(list, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: two 2D textures of one format; only the render rectangle is copied.
        unsafe { list.list.CopyTextureRegion(&at(&self.texture), 0, 0, 0, &at(from), Some(&region)) };
        self.change(list, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);
    }
}

/// The copy's description for a colour of `desc` and a render size of `[w, h]`, `None` where the
/// colour cannot be copied so (not 2D, multisampled, smaller than the render size).
pub(crate) fn scratch_desc(mut desc: D3D12_RESOURCE_DESC, [w, h]: [u32; 2]) -> Option<D3D12_RESOURCE_DESC> {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.SampleDesc.Count != 1
        || desc.Width < u64::from(w)
        || desc.Height < h
        || w == 0
        || h == 0
    {
        return None;
    }
    desc.Width = w.into();
    desc.Height = h;
    desc.DepthOrArraySize = 1;
    desc.MipLevels = 1;
    desc.Alignment = 0;
    desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    Some(desc)
}

/// Copies kept at most: a frame's copy is free again once its list has run.
const SCRATCH_MOST: usize = 4;

struct State {
    run: Run,
    pool: Vec<Arc<Scratch>>,
    size: Option<([u32; 2], [u32; 2], bool)>,
}

static STATE: Mutex<State> = Mutex::new(State { run: Run { ran_last: false, refused: 0 }, pool: Vec::new(), size: None });

impl State {
    fn release(&mut self, api: &Api) {
        self.run.ran_last = false;
        self.size = None;
        self.pool.clear();
        RAN_LAST.store(false, Relaxed);
        release_pending(api, true);
    }

    fn scratch(&mut self, color: &ID3D12Resource, render: [u32; 2]) -> Option<Arc<Scratch>> {
        // SAFETY: a live texture the upscaler's list holds.
        let desc = scratch_desc(unsafe { color.GetDesc() }, render)?;
        self.pool.retain(|s| s.desc == desc);
        if let Some(s) = self.pool.iter().find(|s| Arc::strong_count(s) == 1) {
            return Some(s.clone());
        }
        // Never a copy still in use overwritten, never a wait.
        if self.pool.len() >= SCRATCH_MOST {
            return None;
        }
        let s = Scratch::make(desc)?;
        self.pool.push(s.clone());
        Some(s)
    }
}

/// Lets go of what the network and the layer's copies hold (each list that used them keeps its
/// share until it has run): when the row is turned off, and when FSR stops upscaling.
pub(crate) fn release() {
    if let Some(Ok(api)) = LOADED.get() {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.size.is_some() || !state.pool.is_empty() {
            tracing::info!("neural rendering: the network's memory let go");
        }
        state.release(api);
    }
}

/// A texture the title named for FSR's dispatch, where it stands on the list now.
#[derive(Clone, Copy)]
pub(crate) struct Picture<'a> {
    /// The host texture.
    pub texture: &'a ID3D12Resource,
    /// The title's handle, for its barriers; null for a texture the title does not track (an
    /// alias's copy, or one of the layer's), which stands in the common layout.
    pub named: This,
    /// Its legacy state now.
    pub state: u32,
}

impl Picture<'_> {
    /// Moves it to legacy state `to` (or back from it, `back`), where the title tracks it; a
    /// texture it does not track stands in the common layout, which a copy's read and the
    /// library's common state take as they are.
    fn change(&self, list: &HostList, to: u32, back: bool) {
        if self.named.is_null() || self.state == to {
            return;
        }
        let (from, into) = if back { (to, self.state) } else { (self.state, to) };
        crate::barriers::title_transition(list, self.named as usize, u32::MAX, from, into);
    }

    /// Whether the library may be given it in the common state: tracked by the title (so that it
    /// can be moved there and back), or standing there already.
    fn movable(&self) -> bool {
        !self.named.is_null() || self.state == 0
    }
}

/// One FSR dispatch's inputs, as `crate::fsr` has them: depth and motion vectors readable by
/// compute where they stand.
pub(crate) struct Inputs<'a> {
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    pub exposure: Option<Picture<'a>>,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
    pub hdr: bool,
    pub auto_exposure: bool,
    pub depth_inverted: bool,
    pub vectors_at_output: bool,
}

/// Whether to record for FSR's dispatch now, at its place (`before`): asked for, at that place,
/// and nothing keeping it from running.
pub(crate) fn wanted_at(before: bool) -> bool {
    requested() && after_upscaling() != before && unused().is_none()
}

/// The library's legacy common state.
const COMMON: u32 = 0;
/// `D3D12_RESOURCE_STATE_COPY_SOURCE`.
const COPY_SOURCE: u32 = 0x800;

/// Before FSR: the network on a copy of `color` at the render size. The copy, in the common state,
/// for FSR to upscale in place of the colour; `None` where it did not run this frame (FSR gets the
/// colour as it is).
pub(crate) fn before(list: &HostList, state: &mut crate::draw::State, i: &Inputs<'_>, color: Picture<'_>) -> Option<ID3D12Resource> {
    record(list, state, i, Some(color), None)
}

/// After FSR: the network on FSR's output, in place, at the output size.
pub(crate) fn after(list: &HostList, state: &mut crate::draw::State, i: &Inputs<'_>, output: Picture<'_>) {
    record(list, state, i, None, Some(output));
}

fn record(
    list: &HostList,
    draw: &mut crate::draw::State,
    i: &Inputs<'_>,
    color: Option<Picture<'_>>,
    output: Option<Picture<'_>>,
) -> Option<ID3D12Resource> {
    if LOADED.get().is_none() {
        start();
    }
    let Some(Ok(api)) = LOADED.get() else { return None };
    if STOPPED.load(Relaxed) {
        return None;
    }
    let _zone = clancy_tracy::zone!("upscaler: neural rendering");
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if release_pending(api, false) {
        return None;
    }
    let before = color.is_some();
    let size = (i.render, i.upscale, before);
    if i.render.contains(&0)
        || i.upscale.contains(&0)
        || output.is_some_and(|o| !o.movable())
        || color.is_some_and(|c| !c.movable())
    {
        state.run.ran_last = false;
        RAN_LAST.store(false, Relaxed);
        return None;
    }
    crate::cardzones::own(list, "layer: neural rendering");
    let scratch = match color {
        Some(color) => {
            let Some(copy) = state.scratch(color.texture, i.render) else {
                state.run.ran_last = false;
                RAN_LAST.store(false, Relaxed);
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Relaxed) {
                    tracing::warn!("neural rendering: no copy of the colour could be made for a frame (said once)");
                }
                return None;
            };
            list.hold(Box::new(copy.clone()));
            color.change(list, COPY_SOURCE, false);
            copy.copy(list, color.texture);
            color.change(list, COPY_SOURCE, true);
            Some(copy)
        }
        None => None,
    };
    // The copy before FSR, else FSR's output (one of the two is given).
    let Some(picture) = scratch.as_ref().map(|s| &s.texture).or(output.map(|o| o.texture)) else {
        return None;
    };
    if let Some(o) = output {
        o.change(list, COMMON, false);
    }
    let exposure = i.exposure.filter(|e| e.movable());
    if let Some(e) = exposure {
        e.change(list, COMMON, false);
    }
    let inputs = FrameInputs {
        output: picture.as_raw(),
        depth: i.depth.as_raw(),
        vectors: i.vectors.as_raw(),
        exposure: exposure.map_or(std::ptr::null_mut(), |e| e.texture.as_raw()),
        render: i.render,
        upscale: i.upscale,
        vectors_scale: i.vectors_scale,
        pre_exposure: i.pre_exposure,
        reset: i.reset || state.size != Some(size),
        hdr: i.hdr,
        auto_exposure: i.auto_exposure,
        depth_inverted: i.depth_inverted,
        vectors_at_output: i.vectors_at_output,
        before,
    };
    let frame = frame_of(list.list.as_raw(), &inputs, state.run.stale());
    let mut token = 0;
    // SAFETY: the live device, list and textures, in the states the library's interface asks for.
    let result = unsafe { (api.record)(&frame, &mut token) };
    if token != 0 {
        list.hold(Box::new(Done { token, api }));
    }
    // The library set compute state of its own on the list.
    draw.after_foreign(list);
    if let Some(e) = exposure {
        e.change(list, COMMON, true);
    }
    if let Some(o) = output {
        o.change(list, COMMON, true);
    }
    let was_running = state.run.ran_last;
    state.size = Some(size);
    RAN_LAST.store(result == RAN, Relaxed);
    if state.run.ended(result) {
        let why = text(&read_status(api).why);
        tracing::warn!(why, "neural rendering: off for the run after {GIVE_UP_AFTER} refused frames in a row");
        STOPPED.store(true, Relaxed);
        state.release(api);
    } else if result == FAILED && state.run.refused == 1 {
        tracing::info!(why = text(&read_status(api).why), "neural rendering: a frame left as it was");
    }
    if result != RAN {
        return None;
    }
    if !was_running {
        tracing::info!(
            before,
            width = frame.width,
            height = frame.height,
            "neural rendering: the network ran on a frame ({} the upscaler)",
            if before { "before" } else { "after" }
        );
    }
    RAN_FRAMES.fetch_add(1, Relaxed);
    scratch.map(|s| s.texture.clone())
}

/// Frames the network ran on this run.
pub fn frames_ran() -> u64 {
    RAN_FRAMES.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amdgen::AmdGen;

    fn inputs() -> FrameInputs {
        let at = |n: usize| n as *mut c_void;
        FrameInputs {
            output: at(16),
            depth: at(32),
            vectors: at(48),
            exposure: at(64),
            render: [1280, 720],
            upscale: [1920, 1080],
            vectors_scale: [1280.0, 720.0],
            pre_exposure: 1.0,
            reset: false,
            hdr: false,
            auto_exposure: false,
            depth_inverted: false,
            vectors_at_output: false,
            before: false,
        }
    }

    fn frame(i: &FrameInputs) -> Frame {
        frame_of(std::ptr::null_mut(), i, false)
    }

    #[test]
    fn only_rx_7000_and_rx_9000_cards_run_it() {
        assert!(card_runs(Some(AmdGen::Rdna3)));
        assert!(card_runs(Some(AmdGen::Rdna4)));
        assert!(!card_runs(Some(AmdGen::Rdna2)));
        assert!(!card_runs(Some(AmdGen::Rdna1)));
        assert!(!card_runs(None), "NVIDIA, Intel or an AMD card not known");
        assert!(card_runs(crate::amdgen::generation(0x747e)), "RX 7800 XT");
        assert!(card_runs(crate::amdgen::generation(0x7550)), "RX 9070 XT");
        assert!(!card_runs(crate::amdgen::generation(0x73bf)), "RX 6800 XT");
    }

    #[test]
    fn the_card_goes_first_then_the_upscaler_then_the_files() {
        assert_eq!(unused_why(false, true, None, false), Some(Unused::Card));
        assert_eq!(unused_why(false, false, Some(Unused::Library), true), Some(Unused::Card));
        assert_eq!(unused_why(true, false, Some(Unused::Library), false), Some(Unused::Upscaler));
        assert_eq!(unused_why(true, true, Some(Unused::Pinned), true), Some(Unused::Pinned));
        assert_eq!(unused_why(true, true, Some(Unused::Model), false), Some(Unused::Model));
        assert_eq!(unused_why(true, true, None, true), Some(Unused::Refused));
        assert_eq!(unused_why(true, true, None, false), None);
    }

    #[test]
    fn every_reason_has_its_text() {
        for why in [Unused::Card, Unused::Upscaler, Unused::Library, Unused::Pinned, Unused::Model, Unused::Refused] {
            assert!(clancy_core::i18n::lookup(why.key()).is_some(), "{} has no English text", why.key());
        }
        for key in ["status.neural_rendering_building", "status.neural_rendering_waiting", "status.neural_rendering_running"] {
            assert!(clancy_core::i18n::lookup(key).is_some(), "{key} has no English text");
        }
    }

    #[test]
    fn the_row_wins_over_the_variable_once_touched() {
        assert!(!wants(WANT_UNSET, || false), "off unless asked for");
        assert!(wants(WANT_UNSET, || true));
        assert!(!wants(WANT_OFF, || true));
        assert!(wants(WANT_ON, || false));
    }

    #[test]
    fn only_the_pinned_build_is_taken() {
        assert!(pinned(LIBRARY_SHA256));
        assert!(pinned(&LIBRARY_SHA256.to_ascii_uppercase()));
        assert!(!pinned(""));
        assert!(!pinned(&LIBRARY_SHA256[..63]));
        let mut other = LIBRARY_SHA256.to_owned();
        other.replace_range(0..1, "0");
        assert!(!pinned(&other));
        assert_eq!(LIBRARY_SHA256.len(), 64);
        assert!(LIBRARY_SHA256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }

    #[test]
    fn a_file_that_is_not_the_pinned_build_is_not_loaded() {
        let dir = std::env::temp_dir().join(format!("clancy-nrnet-{}", std::process::id()));
        let models = dir.join(MODEL_FOLDER);
        std::fs::create_dir_all(&models).unwrap();
        assert_eq!(files_missing(&dir), Some(Unused::Library));
        std::fs::write(dir.join(LIBRARY), b"MZ not the library").unwrap();
        assert_eq!(files_missing(&dir), Some(Unused::Model));
        std::fs::write(models.join(MODELS[0]), b"").unwrap();
        assert_eq!(files_missing(&dir), Some(Unused::Model), "an empty model is none");
        std::fs::write(models.join(MODELS[1]), b"weights").unwrap();
        assert_eq!(files_missing(&dir), None);
        assert!(matches!(open_pinned(&dir.join(LIBRARY)), Err(Failure::Files(Unused::Pinned))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn junctions_and_links_are_refused() {
        assert!(is_reparse(0x400));
        assert!(is_reparse(0x410), "a junction is a folder too");
        assert!(!is_reparse(0x10) && !is_reparse(0x20) && !is_reparse(0));
        let dir = std::env::temp_dir().join(format!("clancy-nrnet-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LIBRARY), b"x").unwrap();
        assert!(refuse_links(&dir, &dir.join(LIBRARY)).is_ok(), "a real folder and file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_checked_file_cannot_be_written_while_held() {
        let dir = std::env::temp_dir().join(format!("clancy-nrnet-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("held.bin");
        std::fs::write(&path, b"data").unwrap();
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err(), "written while held");
        assert!(std::fs::remove_file(&path).is_err(), "deleted while held");
        assert!(std::fs::read(&path).is_ok(), "read while held");
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_frame_matches_the_libraries_layout() {
        assert_eq!(size_of::<Frame>(), 96);
        assert_eq!(size_of::<Status>(), 344);
    }

    #[test]
    fn it_never_reuses_frames_nor_shrinks_the_network() {
        let mut i = inputs();
        for before in [false, true] {
            i.before = before;
            let f = frame(&i);
            assert_eq!((f.reuse_frames, f.scale), (0, 1.0));
        }
    }

    #[test]
    fn before_the_upscaler_it_works_at_the_render_size() {
        let mut i = FrameInputs { vectors_at_output: true, ..inputs() };
        i.before = true;
        let f = frame(&i);
        assert_eq!((f.width, f.height, f.motion_w, f.motion_h), (1280, 720, 1920, 1080));
        i.before = false;
        assert_eq!((frame(&i).width, frame(&i).height), (1920, 1080));
    }

    #[test]
    fn vectors_are_a_part_of_the_screen_over_their_own_extent() {
        let mut i = inputs();
        let f = frame(&i);
        assert_eq!((f.motion_w, f.motion_h, f.depth_w, f.depth_h), (1280, 720, 1280, 720));
        assert_eq!((f.motion_scale_x, f.motion_scale_y), (1.0, 1.0));
        i.vectors_at_output = true;
        i.vectors_scale = [1920.0, -1080.0];
        let f = frame(&i);
        assert_eq!((f.motion_w, f.motion_h, f.depth_w, f.depth_h), (1920, 1080, 1280, 720));
        assert_eq!((f.motion_scale_x, f.motion_scale_y), (1.0, -1.0));
        // A scale the title leaves out is one.
        i.vectors_scale = [0.0, 0.0];
        assert_eq!(frame(&i).motion_scale_x, 1.0 / 1920.0);
    }

    #[test]
    fn history_restarts_on_a_reset_and_after_a_gap() {
        let mut i = inputs();
        assert_eq!(frame(&i).flags & RESET, 0);
        assert_eq!(frame_of(std::ptr::null_mut(), &i, true).flags & RESET, RESET);
        i.reset = true;
        assert_eq!(frame(&i).flags & RESET, RESET);
    }

    #[test]
    fn the_flags_are_the_librarys() {
        let mut i = inputs();
        assert_eq!(frame(&i).flags, 0);
        (i.hdr, i.depth_inverted, i.reset, i.auto_exposure) = (true, true, true, true);
        assert_eq!(frame(&i).flags, 1 | 2 | 4 | 8);
        // No exposure texture: the network's own measure.
        (i.hdr, i.depth_inverted, i.reset, i.auto_exposure) = (false, false, false, false);
        i.exposure = std::ptr::null_mut();
        assert_eq!(frame(&i).flags, AUTO_EXPOSURE);
    }

    #[test]
    fn a_bad_pre_exposure_becomes_one() {
        let mut i = inputs();
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            i.pre_exposure = bad;
            assert_eq!(frame(&i).pre_exposure, 1.0);
        }
    }

    #[test]
    fn it_stops_after_many_refusals_in_a_row_only() {
        let mut run = Run::default();
        assert!(run.stale(), "nothing has run yet");
        run.ended(RAN);
        assert!(!run.stale());
        run.ended(WAITING);
        assert!(run.stale(), "a frame without it leaves the history behind");
        for _ in 0..GIVE_UP_AFTER - 1 {
            assert!(!run.ended(FAILED));
        }
        assert!(!run.ended(RAN) && !run.stale());
        for _ in 0..200 {
            assert!(!run.ended(WAITING), "the network's preparation never gives it up");
        }
        for _ in 0..GIVE_UP_AFTER - 1 {
            assert!(!run.ended(FAILED));
        }
        assert!(run.ended(FAILED));
    }

    #[test]
    fn the_copy_is_the_render_rectangle_with_unordered_access() {
        use windows::Win32::Graphics::Dxgi::Common::*;
        let color = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 2560,
            Height: 1440,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let d = scratch_desc(color, [1280, 720]).unwrap();
        assert_eq!((d.Width, d.Height, d.Format), (1280, 720, DXGI_FORMAT_R16G16B16A16_FLOAT));
        assert_eq!(d.Flags, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        assert!(scratch_desc(color, [2561, 720]).is_none(), "larger than the colour");
        assert!(scratch_desc(color, [0, 720]).is_none());
        let msaa = D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..color };
        assert!(scratch_desc(msaa, [1280, 720]).is_none());
    }

    #[test]
    fn nothing_is_asked_for_by_default() {
        // The variable unset in tests and the row untouched: off.
        if std::env::var_os("CLANCY_NEURAL_RENDERING").is_none() && WANTED.load(Relaxed) == WANT_UNSET {
            assert!(!requested());
            assert!(!wanted_at(true) && !wanted_at(false));
        }
    }
}
