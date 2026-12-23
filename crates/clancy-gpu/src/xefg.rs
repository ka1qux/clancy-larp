//! Intel XeSS frame generation (`CLANCY_XESS_FG=<2..4>`, the multiplier: 2x to 4x, within what the card offers) from
//! Intel's `libxess_fg.dll` and `libxell.dll` in `CLANCY_XESS_PATH`. Unlike [`crate::dlssfg`], whose own pacer shows
//! the frames it generates, XeSS FG is a swap chain: Intel's proxy is made in place of ours ([`swap_chain`]) and
//! generates and paces the frames itself at each present. It needs Intel's latency library (XeLL) beside it, whose
//! markers carry each frame's present id.
//!
//! Off Intel's cards Intel's library makes one frame (2x) and paces one. 3x and 4x there are ours: [`unlock`] lifts
//! the limit in the loaded library, [`pace`] gives each frame its time.
//!
//! XeLL holds the title at the start of a frame until the card can take it, and has to be told where a frame's
//! simulation, submission and present begin and end, by the number the frame is presented under. The title's tick is
//! on its update thread, a frame or two before the present: the numbers go with the frames as Reflex's do
//! ([`crate::reflex`], which calls [`sleep_before`], [`begins`] and [`marker`] in the driver's place while Intel's
//! swap chain presents). `CLANCY_XESS_FG_XELL_TICK=0` gives XeLL everything at the present instead, as before 2.0:
//! its wait then comes after the input was read, and reduces no latency.
//!
//! Each frame's inputs are the ones the upscaler's dispatch gives frame generation ([`crate::dlssfg::dispatched`]:
//! our copies of its depth and motion vectors, its jitter and motion-vector scale, the camera), tagged on the list
//! that copies the frame into the back buffer ([`tag`]), with the picture before the title's interface planes as the
//! HUD-less picture: the interface is kept out of the generated frames. Works with any upscaler of the layer's (FSR,
//! XeSS, DLSS), not with the title's own (no dispatch of ours gives the inputs).
//!
//! The settings menu's frame generation row turns it off and on and changes the multiplier while the title runs, up to
//! what the run was started for ([`live`]).
//!
//! While its swap chain presents,
//! FSR/DLSS frame generation ([`crate::dlssfg`]) and AMD's swap chain ([`crate::fsrfg`]) stay off: one generator.

mod pace;
mod unlock;

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

type Handle = *mut c_void;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RV_ONLY_NOW: u32 = 1;
const UI_MODE_BACKBUFFER_HUDLESS: u32 = 4;
const LOG_WARNING: u32 = 2;
const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const InitParams) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_interpolated: unsafe extern "C" fn(Handle, u32) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
}

/// The library's functions, and how its limit off Intel's cards stands: untouched (`None`), lifted, or why not.
static API: OnceLock<Result<Api, String>> = OnceLock::new();
static UNLOCK: OnceLock<Result<unlock::Raised, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();

/// The multiplier asked for (`CLANCY_XESS_FG`: 2 to 4; anything else: off).
/// The multiplier this run is made for: `CLANCY_XESS_FG`, which wins, else the settings (the frame generator XeSS
/// and frame generation 2x to 4x, as `settings.ini` and the menu give them), fixed when Intel's swap chain is made.
fn asked() -> u32 {
    static VARIABLE: OnceLock<u32> = OnceLock::new();
    let variable = *VARIABLE.get_or_init(|| multiplier_of(std::env::var("CLANCY_XESS_FG").ok().as_deref()));
    match (variable, STARTED.load(Relaxed)) {
        (n @ 2.., _) => n,
        (_, NOT_YET) => from_settings(crate::dlssfg::xess_asked(), crate::dlssfg::asked_count()),
        (_, started) => started,
    }
}

/// `CLANCY_XESS_FG`'s multiplier (2 to 4; 0: none).
fn multiplier_of(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().trim_end_matches(['x', 'X']).parse().ok()).filter(|n| (2..=4).contains(n)).unwrap_or(0)
}

/// The multiplier the settings ask for: XeSS as the generator, `count` frames generated to each. With frame generation
/// off nothing of Intel's is made: no swap chain, no XeLL in place of the card maker's latency reduction (Reflex,
/// Anti-Lag 2, Frame Warp), Intel's library not altered. Turned on in the menu, it comes at the next start (said there).
fn from_settings(xess: bool, count: u32) -> u32 {
    if xess && count > 0 { (count + 1).min(4) } else { 0 }
}

/// Intel's swap chain was asked for by `CLANCY_XESS_FG`.
pub(crate) fn by_variable() -> bool {
    multiplier_of(std::env::var("CLANCY_XESS_FG").ok().as_deref()) > 0
}

/// Intel's swap chain was to be made in this run (asked for at the start).
pub(crate) fn tried() -> bool {
    !matches!(STARTED.load(Relaxed), 0 | NOT_YET)
}

/// What [`asked`] said when Intel's swap chain was to be made ([`NOT_YET`]: not yet).
static STARTED: AtomicU32 = AtomicU32::new(NOT_YET);
const NOT_YET: u32 = u32::MAX;

/// The folder of Intel's libraries: `CLANCY_XESS_PATH`, else `xess` beside `clancy.exe`, where the launcher puts them.
fn folder() -> Option<std::path::PathBuf> {
    match std::env::var("CLANCY_XESS_PATH").ok().filter(|p| !p.trim().is_empty()) {
        Some(dir) => Some(dir.into()),
        None => std::env::current_exe().ok()?.parent().map(|d| d.join("xess")),
    }
}

/// Intel's two libraries are where [`load`] looks.
pub(crate) fn files_there() -> bool {
    folder().is_some_and(|d| d.join("libxess_fg.dll").is_file() && d.join("libxell.dll").is_file())
}

/// The frames XeSS generated to each of the title's when it last generated any (0: paused or off since).
pub(crate) fn generated_each() -> u32 {
    SHOWN_EACH.load(Relaxed).saturating_sub(1)
}

/// XeSS frame generation is asked for in this run.
pub(crate) fn on() -> bool {
    asked() > 0
}

/// The upscaler's dispatch gathers its inputs: asked for, and not turned off in the menu since.
pub(crate) fn takes_inputs() -> bool {
    on() && !TURNED_OFF.load(Relaxed)
}

static TURNED_OFF: AtomicBool = AtomicBool::new(false);

/// Intel's swap chain presents in this run (made at the swap chain's creation). Read without [`RUNNING`]'s lock: the
/// presenting thread holds it through XeLL's wait ([`sleep`]), and other threads ask this each frame.
pub(crate) fn presents() -> bool {
    PRESENTS.load(Relaxed)
}

static PRESENTS: AtomicBool = AtomicBool::new(false);

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

/// The multiplier the menu asks for where it is past what this run goes up to, and that (0: neither).
static PAST: AtomicU32 = AtomicU32::new(0);
static MOST: AtomicU32 = AtomicU32::new(0);

/// For the settings menu, while Intel's swap chain presents: how it stands.
pub(crate) fn menu_status() -> String {
    use clancy_core::i18n::{format, text};
    let mut said = match status() {
        _ if TURNED_OFF.load(Relaxed) => text("status.xess_off").to_owned(),
        Some((version, shown)) => format("status.xess_on", &[&version, &shown]),
        None => text("status.xess_waiting").to_owned(),
    };
    // Another generator picked in the menu while this one presents (the default too): the one of the next start.
    if !crate::dlssfg::xess_asked() && crate::dlssfg::changed_live() {
        said.push(' ');
        said.push_str(&format("status.xess_until_restart", &[&crate::dlssfg::asked_generator_name()]));
    }
    if PAST.load(Relaxed) != 0 {
        said.push(' ');
        // Started for 2x, nothing was made ready for more; else Intel's library kept its limit (the log says why).
        let why = match PAST.load(Relaxed) {
            // 5x and 6x are other generators'.
            5.. => "status.fg_most",
            _ if asked() > 2 => "status.xess_most_library",
            _ => "status.xess_most_start",
        };
        said.push_str(&format(why, &[&MOST.load(Relaxed)]));
    }
    said
}

/// For the overlay: XeSS FG's version and the multiplier while it generates.
pub(crate) fn status() -> Option<(String, u32)> {
    let each = SHOWN_EACH.load(Relaxed);
    (each > 1).then(|| (VERSION.get().cloned().unwrap_or_default(), each))
}

// (Each export goes to the field of its signature: the field names the type.)
#[allow(clippy::missing_transmute_annotations)]
fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let dir = folder().ok_or("no folder for Intel's libraries")?.display().to_string();
    let open = |name: &str| -> Result<_, String> {
        let path = format!(r"{}\{name}", dir.trim_end_matches(['\\', '/']));
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() { Err(format!("no {path}")) } else { Ok(module) }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    // Before either library has a context.
    let vendor = crate::host::host().and_then(|h| h.vendor());
    if unlock::needed(asked(), vendor.is_none_or(|v| v == INTEL), unlock::enabled()) {
        let _ = UNLOCK.set(unlock::apply(fg, xell, unlock::ring2()));
    }
    let find = |m, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export of the field's signature.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut v = Version::default();
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: room for the answer.
    if unsafe { get_version(&mut v) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_interpolated: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
    })
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// Intel's PCI vendor id.
const INTEL: u32 = 0x8086;

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    id: u32,
    /// `id` is the frame's being presented ([`settle`]), and it came with the frame from its tick.
    settled: bool,
    from_tick: bool,
    flags: u32,
    enabled: bool,
    tagged: bool,
    /// The multiplier it runs at, and the most this run goes up to.
    multiplier: u32,
    most: u32,
    /// The frames shown at 3x and 4x are held to even steps ([`pace`]); the title's presents they are taken from, and
    /// its frame time in milliseconds (0: not known).
    paces: bool,
    rhythm: pace::Rhythm,
    frame_ms: f32,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    /// Frames in a row with inputs since generation was last paused ([`resumes`]).
    streak: u32,
    meter: Meter,
}

/// What a log line every 5 s says of the presents through Intel's swap chain: the times between them, the pictures
/// shown, XeLL's waits, and the frames generation paused for (no inputs, or switched off and on again).
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused; {}{}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                if !steady().xell_waits() {
                    "XeLL does not wait".to_owned()
                } else if ticked() {
                    "XeLL waits before the game tick".to_owned()
                } else {
                    format!(
                        "XeLL waited {:.1} ms a present, longest {:.1}",
                        self.sleep_ms / f64::from(self.presents.max(1)),
                        self.sleep_longest_ms
                    )
                },
                latency().map(|(ms, n)| format!("; {ms:.1} ms from a tick's start to the end of its present ({n} frames)")).unwrap_or_default(),
            );
            if let Some(said) = pace::line() {
                tracing::info!("XeSS frame generation: {said}");
            }
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one, when XeSS FG is asked for; `None` (asked for or
/// not) leaves the plain one to the caller. Depth inverted, motion vectors at render size without jitter: the
/// title's (1.0.2.1); a frame of another kind is presented without generation.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    // Fixed now for the run: a swap chain made again (a new window) is made as the first.
    let _ = STARTED.compare_exchange(NOT_YET, asked(), Relaxed, Relaxed);
    if !on() {
        return None;
    }
    let api = api()?;
    let vendor = crate::host::host().and_then(|h| h.vendor());
    // The most generated frames where the limit was lifted; else what the library offers.
    let lifted = match UNLOCK.get() {
        Some(Ok(raised)) => {
            let most = match raised {
                unlock::Raised::Ours(ring) => {
                    tracing::info!(
                        ring_of_two = ring,
                        "XeSS frame generation: Intel's limit of 2x on this card lifted in memory, up to {}x (Intel's library altered in this process only, its file untouched; CLANCY_XESS_FG_UNLOCK=0 leaves it as it is)",
                        unlock::MOST + 1
                    );
                    unlock::MOST
                }
                unlock::Raised::Others(n, model_kept) => {
                    tracing::info!("XeSS frame generation: another tool (MFG Unlocker) has lifted Intel's limit, up to {}x; nothing altered here", n + 1);
                    if !model_kept {
                        tracing::info!("XeSS frame generation: the other tool left the library's choice of model as it is: above 2x it takes the model Intel made for its own cards");
                    }
                    (*n).min(unlock::MOST)
                }
            };
            Some(most)
        }
        Some(Err(why)) => {
            tracing::warn!("XeSS frame generation: Intel's limit of 2x on this card stays: {why}");
            None
        }
        None => None,
    };
    let mut xell = null_mut();
    // SAFETY: the host device and room for the handle.
    if unsafe { (api.xell_create)(device.as_raw(), &mut xell) } != SUCCESS || xell.is_null() {
        tracing::warn!("XeSS frame generation: XeLL could not be made; presenting without it");
        return None;
    }
    // SAFETY: a made XeLL context. Latency reduction on (`bLowLatencyMode`, bit 0): Intel's swap chain generates
    // nothing while it is off ("Frame generation will be disabled if XeLL is not initialized and enabled",
    // xess_fg_developer_guide); each frame id is first given to `xellSleep` ([`sleep`]).
    unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) };
    let mut fg = null_mut();
    // SAFETY: as above.
    if unsafe { (api.create)(device.as_raw(), &mut fg) } != SUCCESS || fg.is_null() {
        tracing::warn!("XeSS frame generation: not supported on this device; presenting without it");
        return None;
    }
    let flags = INIT_INVERTED_DEPTH;
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        // The most the card offers (a fixed number past it is refused: "invalid argument" off Intel cards, which
        // offer one); the multiplier asked is set below within it.
        max_interpolated_frames: lifted.unwrap_or(u32::MAX),
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: UI_MODE_BACKBUFFER_HUDLESS,
    };
    // Our stand-in for DXGI's factory where the frames shown are to be paced, or timed ([`pace`]).
    let mode = pace::mode();
    let paces = mode == pace::Mode::On
        && vendor.is_some_and(|v| v != INTEL)
        && lifted.is_some_and(|n| n > 1)
        // A tool that lifts the limit paces the frames too.
        && !matches!(UNLOCK.get(), Some(Ok(unlock::Raised::Others(..))));
    let stand_in = (paces || mode == pace::Mode::Measure).then(|| pace::factory(factory, Some(queue))).flatten();
    let factory = stand_in.as_ref().unwrap_or(factory);
    let mut chain = null_mut();
    // SAFETY: live handles; the description, factory and queue outlive the call.
    let code = unsafe {
        (api.set_logging)(fg, LOG_WARNING, log, null_mut());
        (api.set_latency)(fg, xell);
        let code = (api.init_from_desc)(fg, hwnd, desc, null(), queue.as_raw(), factory.as_raw(), &params);
        if code == SUCCESS { (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut chain) } else { code }
    };
    if code != SUCCESS || chain.is_null() {
        tracing::warn!(code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        return None;
    }
    crate::sessionwatch::made(crate::sessionwatch::Made::FrameGeneration, 0);
    let mut props = Properties::default();
    // SAFETY: a made context and room for the answer.
    unsafe { (api.properties)(fg, &mut props) };
    let most = props.max_supported_interpolations.max(1).min(lifted.unwrap_or(u32::MAX));
    let interpolated = (asked() - 1).min(most);
    // SAFETY: as above.
    let set = unsafe { (api.set_interpolated)(fg, interpolated) };
    if set != SUCCESS {
        tracing::warn!(code = set, interpolated, "XeSS frame generation: the number of generated frames was refused");
    }
    let paces = paces && pace::in_place();
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        asked = asked(),
        most = most + 1,
        multiplier = interpolated + 1,
        lifted = lifted.is_some(),
        paces,
        "XeSS frame generation: its swap chain presents"
    );
    if asked() > most + 1 {
        tracing::warn!(
            asked = asked(),
            most = most + 1,
            "XeSS frame generation: Intel's library makes at most {}x on this card with its limit in place; MVFG (CLANCY_FRAME_GENERATOR=mvfg) makes 3x and 4x on any card",
            most + 1
        );
    }
    let nvidia = crate::host::host().is_some_and(|h| h.reports_nvidia());
    let at_tick = xell_at_tick();
    let steady = steady();
    if steady != Steady::Off {
        tracing::info!(
            xell_waits = steady.xell_waits(),
            "XeSS frame generation: resumes after two frames with inputs, switched on before its inputs are tagged"
        );
    }
    XELL.store(xell, Release);
    TICKED.store(at_tick, Release);
    CARRIES.store(at_tick || !nvidia, Release);
    MOST.store(most + 1, Relaxed);
    *held() = Some(Running {
        fg,
        xell,
        id: 0,
        settled: false,
        from_tick: false,
        flags,
        enabled: false,
        tagged: false,
        multiplier: interpolated + 1,
        most: most + 1,
        paces,
        rhythm: pace::Rhythm::default(),
        frame_ms: 0.0,
        slept: None,
        streak: 0,
        meter: Meter::new(),
    });
    PRESENTS.store(true, Relaxed);
    SHOWN_EACH.store(0, Relaxed);
    // SAFETY: the SDK hands out an IDXGISwapChain4 with a reference for us.
    unsafe { IDXGISwapChain4::from_raw(chain) }.cast().ok()
}

/// `CLANCY_XESS_FG_XELL_TICK`: XeLL's wait and markers where the frame's tick, submission and present are; `0` gives
/// it all of them at the present, as before.
fn xell_at_tick() -> bool {
    at_tick(std::env::var("CLANCY_XESS_FG_XELL_TICK").ok().as_deref())
}

fn at_tick(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// `CLANCY_XESS_FG_STEADY`: how generation starts again after a pause, and whether XeLL waits at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Steady {
    /// As before 2.0 (`0`): generation on again at the first frame with inputs, switched on after its inputs are
    /// tagged, and XeLL's wait at every frame.
    Off,
    /// The default since 2.0 (unset, or `resume`): on again only after two frames in a row with inputs, switched on
    /// before they are tagged (nothing is tagged while it is off); XeLL still waits.
    Resume,
    /// As `Resume`, and XeLL is given its markers only (`1`, never by default): `xellSleep` is never called, neither before the game tick
    /// (#912) nor at the present. Latency reduction is then on in name only and reduces nothing, and
    /// `CLANCY_XESS_FG_XELL_TICK` no longer changes any wait (only where the markers go).
    All,
}

impl Steady {
    fn parse(value: Option<&str>) -> Steady {
        match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("1" | "on" | "true" | "yes" | "all") => Steady::All,
            Some("0" | "off" | "false" | "no") => Steady::Off,
            _ => Steady::Resume,
        }
    }

    fn xell_waits(self) -> bool {
        self != Steady::All
    }
}

fn steady() -> Steady {
    static STEADY: OnceLock<Steady> = OnceLock::new();
    *STEADY.get_or_init(|| Steady::parse(std::env::var("CLANCY_XESS_FG_STEADY").ok().as_deref()))
}

/// Whether a frame with inputs, the `streak`-th in a row, is to be generated from: at once while generation runs,
/// after a pause only from the second (a menu or a video ends with a frame or two of another kind).
fn resumes(running: bool, streak: u32) -> bool {
    running || streak >= 2
}

/// XeLL's context, for the title's update and submit threads: not behind [`RUNNING`]'s lock, which the presenting
/// thread may hold while XeLL has another wait.
static XELL: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
/// XeLL is given its wait and markers by [`crate::reflex`].
static TICKED: AtomicBool = AtomicBool::new(false);
/// The frames' numbers go with them from their ticks ([`crate::reflex`]): for XeLL, or for [`latency`] alone.
static CARRIES: AtomicBool = AtomicBool::new(false);

pub(crate) fn ticked() -> bool {
    TICKED.load(Acquire)
}

pub(crate) fn carries() -> bool {
    CARRIES.load(Acquire)
}

/// XeLL's waits before the tick were far too long several times in a row, with frames presented: it gets everything
/// at the present until this many presents have come; each time again, twice as many. Returns how many.
pub(crate) fn untick() -> u64 {
    let times = UNTICKED.fetch_add(1, Relaxed).min(6);
    let after = BACK_AFTER << times;
    UNTICK_UNTIL.store(PRESENTED.load(Relaxed) + after, Relaxed);
    TICKED.store(false, Release);
    after
}

/// Presents before XeLL waits at the tick again ([`untick`]), the first time.
const BACK_AFTER: u64 = 300;
/// Presents so far, the one at which XeLL waits at the tick again (0: none), the times it was given up on, and the
/// presents as of the last tick.
static PRESENTED: AtomicU64 = AtomicU64::new(0);
static UNTICK_UNTIL: AtomicU64 = AtomicU64::new(0);
static UNTICKED: AtomicU32 = AtomicU32::new(0);
static AT_TICK: AtomicU64 = AtomicU64::new(0);
/// The present id of our own count, while XeLL waited at the present.
static OWN_ID: AtomicU32 = AtomicU32::new(0);

/// A frame was presented since the last tick (asked at each tick).
pub(crate) fn presented_since_tick() -> bool {
    let now = PRESENTED.load(Relaxed);
    AT_TICK.swap(now, Relaxed) != now
}

/// A frame was presented: where XeLL was given up on for long enough, it waits at the tick again, and the frames
/// are numbered past our own count.
fn presented() {
    let now = PRESENTED.fetch_add(1, Relaxed) + 1;
    let until = UNTICK_UNTIL.load(Relaxed);
    if until != 0 && now >= until && UNTICK_UNTIL.compare_exchange(until, 0, Relaxed, Relaxed).is_ok() {
        crate::reflex::number_past(u64::from(OWN_ID.load(Relaxed)) + 64);
        TICKED.store(true, Release);
        tracing::info!("XeLL: back to waiting before the game tick");
    }
}

/// XeLL's own call for `frame`: its wait (`None`) or a marker. XeLL takes calls from any thread.
fn xell(frame: u64, marker: Option<u32>) {
    // Present ids and XeLL's are 32 bits.
    let id = frame as u32;
    #[cfg(test)]
    if testing::took(id, marker) {
        return;
    }
    let context = XELL.load(Acquire);
    if context.is_null() {
        return;
    }
    let Some(Ok(api)) = API.get() else { return };
    // SAFETY: a live XeLL context (it is never destroyed).
    unsafe {
        match marker {
            None => (api.xell_sleep)(context, id),
            Some(kind) => (api.xell_marker)(context, id, kind),
        }
    };
}

/// The last frames begun: the number, when (microseconds of [`micros`]), and whether at a tick.
static BEGUN: Mutex<[(u64, u64, bool); 16]> = Mutex::new([(0, 0, false); 16]);
/// Microseconds from ticks' starts to the ends of their frames' presents since the last line, and the frames.
static LATENCY_US: AtomicU64 = AtomicU64::new(0);
static LATENCY_OF: AtomicU64 = AtomicU64::new(0);

fn micros() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

fn begun() -> std::sync::MutexGuard<'static, [(u64, u64, bool); 16]> {
    BEGUN.lock().unwrap_or_else(|e| e.into_inner())
}

/// XeLL's wait before `frame`, its first call with that number: just before the frame's input is read. The time it
/// took in microseconds, where it was asked.
pub(crate) fn sleep_before(frame: u64) -> Option<u64> {
    if !ticked() || !steady().xell_waits() {
        return None;
    }
    let started = std::time::Instant::now();
    xell(frame, None);
    Some(started.elapsed().as_micros() as u64)
}

/// `frame` begins now, at the title's tick or (`tick` false) with none of its own.
pub(crate) fn begins(frame: u64, tick: bool) {
    begun()[frame as usize % 16] = (frame, micros(), tick);
}

/// `frame` has begun, so XeLL has had its wait.
pub(crate) fn has_begun(frame: u64) -> bool {
    begun()[frame as usize % 16].0 == frame
}

/// Where `frame` stands, by [`crate::reflex`]'s markers, which are XeLL's by number.
pub(crate) fn marker(frame: u64, kind: u32) {
    if kind == XELL_PRESENT_END {
        presented();
        let (of, at, tick) = begun()[frame as usize % 16];
        if of == frame && tick {
            LATENCY_US.fetch_add(micros().saturating_sub(at), Relaxed);
            LATENCY_OF.fetch_add(1, Relaxed);
        }
    }
    if ticked() && kind <= XELL_PRESENT_END {
        xell(frame, Some(kind));
    }
}

/// The mean time in milliseconds from a tick's start (its input) to the end of its frame's present, and of how many
/// frames, since last asked.
fn latency() -> Option<(f64, u64)> {
    let (us, of) = (LATENCY_US.swap(0, Relaxed), LATENCY_OF.swap(0, Relaxed));
    (of != 0).then(|| (us as f64 / 1e3 / of as f64, of))
}

/// The present id of the frame being presented, fixed once for it: the number it was given at its tick, or our own
/// count of presents.
fn settle(r: &mut Running) {
    if r.settled {
        return;
    }
    r.settled = true;
    let tick_id = crate::reflex::presenting() as u32;
    // Back from our own count: once the frames' numbers are past it, so that the ids only rise.
    if ticked() && (r.from_tick || tick_id > r.id) {
        r.id = tick_id;
        r.from_tick = true;
    } else if r.from_tick {
        // Past every number given to a frame still on its way.
        r.id = r.id.wrapping_add(64);
        r.from_tick = false;
    }
}

/// The multiplier by the settings menu's count `menu` (generated frames, 0: off): `started` until the count is
/// changed from what it was `at_start` (the launcher starts XeSS with the menu's own row at off), from then on
/// (`follows`) the menu's; 0: off.
fn live(started: u32, at_start: u32, menu: u32, follows: &mut bool) -> u32 {
    *follows |= menu != at_start;
    match (*follows, menu) {
        (false, _) => started,
        (true, 0) => 0,
        (true, n) => n + 1,
    }
}

/// The menu's count when the first swap chain was made, and whether it is followed: kept for the run, so that a swap
/// chain made again (a new window) does not undo the menu's choice.
static MENU: Mutex<Option<(u32, bool)>> = Mutex::new(None);

/// Follows the menu: whether frames are to be generated. Another multiplier is given to Intel's swap chain with
/// generation off for the change (it may make another model ready: a hitch, once).
fn follow_menu(api: &Api, r: &mut Running) -> bool {
    let menu = crate::dlssfg::asked_count();
    let want = {
        let mut m = MENU.lock().unwrap_or_else(|e| e.into_inner());
        // Asked for by the settings, the menu is followed from the start (frame generation off: nothing generated).
        let (at_start, follows) = m.get_or_insert((menu, !by_variable()));
        live(asked(), *at_start, menu, follows)
    };
    TURNED_OFF.store(want == 0, Relaxed);
    PAST.store(if want > r.most { want } else { 0 }, Relaxed);
    if want == 0 {
        return false;
    }
    let multiplier = want.min(r.most);
    if multiplier != r.multiplier {
        set_enabled(api, r, false);
        // SAFETY: a live context, on the thread that made the swap chain's last call.
        let code = unsafe { (api.set_interpolated)(r.fg, multiplier - 1) };
        if code == SUCCESS {
            tracing::info!(from = r.multiplier, multiplier, asked = want, "XeSS frame generation: another multiplier from the menu");
        } else {
            tracing::warn!(code, from = r.multiplier, multiplier, "XeSS frame generation: another multiplier was refused");
        }
        // Not asked again at each frame either way.
        r.multiplier = multiplier;
    }
    true
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Tags the frame about to be presented, on `list` (the one that copies it into the back buffer): its depth and
/// motion vectors, `hudless` (the picture before the interface planes, in `hudless_state`, `size`) and constants.
/// Without inputs (no dispatch of the layer's upscaler this frame) generation pauses.
///
/// Returns the depth and motion vector copies tagged: the caller holds them on the list until it has run. Intel's
/// swap chain records its reads of them into `list` (valid only now), and the copies' other holders (the layer's
/// slot, the title's list that wrote them) may let go of them before this list runs: a new pair is made when the
/// title's textures change size, and the title's list is reset once it has landed, while this one may still wait
/// on the card (sent ahead). Without this hold the card could read freed memory.
#[must_use]
pub(crate) fn tag(
    list: &ID3D12GraphicsCommandList,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
) -> Option<[ID3D12Resource; 2]> {
    let mut running = held();
    let r = running.as_mut()?;
    let api = api()?;
    settle(r);
    let id = r.id;
    if !r.from_tick {
        sleep(api, r);
        // SAFETY: a live XeLL context; markers of the frame's id.
        unsafe {
            for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
                (api.xell_marker)(r.xell, id, marker);
            }
        }
    }
    r.tagged = false;
    if !follow_menu(api, r) {
        // The last inputs are let go of.
        drop(crate::dlssfg::take_for_xefg());
        pause(api, r);
        return None;
    }
    let Some(input) = crate::dlssfg::take_for_xefg() else {
        r.meter.untagged += 1;
        pause(api, r);
        return None;
    };
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(made = r.flags, frame = want, "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)");
        }
        pause(api, r);
        return None;
    }
    r.streak = r.streak.saturating_add(1);
    // Whether generation ran into this frame: its history starts again where it did not.
    let ran = r.enabled;
    let steady = steady() != Steady::Off;
    if steady {
        if !resumes(r.enabled, r.streak) {
            // Nothing tagged while it is off: Intel's swap chain wants to be on before its inputs are tagged.
            return None;
        }
        set_enabled(api, r, true);
    }
    let tag = |kind: u32, res: &ID3D12Resource, size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    let (view, projection) = input.camera.map_or((IDENTITY, IDENTITY), |(v, p)| (flat(v), flat(p)));
    let constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || !ran),
        // Known where the pace is ours; 0: not given.
        frame_render_time: if r.paces && r.multiplier > 1 { r.frame_ms } else { 0.0 },
    };
    let raw = list.as_raw();
    // SAFETY: a live context and an open list; the resources live until the list has run (the frame's copies are
    // kept by the next frame's dispatch only after this present).
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag(RES_DEPTH, &input.depth, input.vectors_size, rest));
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code == SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    if code != SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        pause(api, r);
        // Some may have been tagged (recorded into the list) before the failure.
        return Some([input.depth, input.vectors]);
    }
    r.tagged = true;
    if !steady {
        set_enabled(api, r, true);
    }
    Some([input.depth, input.vectors])
}

/// Generation paused for this frame: with `CLANCY_XESS_FG_STEADY`, it runs again after two frames with inputs.
fn pause(api: &Api, r: &mut Running) {
    r.streak = 0;
    set_enabled(api, r, false);
}

/// XeLL's wait before the frame of `r.id`, once per id: the first XeLL call with a new id while latency reduction is on.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) && steady().xell_waits() {
        let started = std::time::Instant::now();
        // SAFETY: a live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) {
    if r.enabled != on {
        // SAFETY: a live context.
        unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        r.enabled = on;
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
}

/// Right before the present call: the frame's id handed to the swap chain, and the pace of what it shows.
pub(crate) fn before_present() {
    let mut running = held();
    // Not running: nothing to load (the loader's "not loaded" line is for a run that asked).
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    settle(r);
    let each = if r.enabled && r.tagged { r.multiplier } else { 1 };
    // Where the limit was lifted, 2x too: there the library no longer paces its one generated frame (it came right
    // before the title's in the game: half the steps under 1 ms at 2x, chosen from the menu in a run made for 4x).
    r.frame_ms = pace::presents(&mut r.rhythm, each, r.paces && each > 1);
    // SAFETY: live contexts.
    unsafe {
        if !r.from_tick {
            (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END);
        }
        (api.set_present_id)(r.fg, r.id);
        if !r.from_tick {
            (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START);
        }
    }
}

/// Right after the present call: what the present showed.
pub(crate) fn after_present() {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and room for the answer.
    unsafe {
        if !r.from_tick {
            (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END);
        }
        (api.last_status)(r.fg, &mut status);
    }
    r.settled = false;
    r.meter.presented(status.frames_presented);
    if !r.from_tick {
        r.id = r.id.wrapping_add(1);
        OWN_ID.store(r.id, Relaxed);
        // The next frame starts here on the presenting thread: XeLL's wait for it.
        sleep(api, r);
    }
    if r.enabled && status.frame_gen_result < 0 {
        // Said for the first few: generation is enabled again at the next tagged frame, so a lasting failure would
        // otherwise say it every other frame.
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 20 {
            tracing::warn!(result = status.frame_gen_result, "XeSS frame generation: generating failed; paused for this frame");
        }
        pause(api, r);
        return;
    }
    if status.frames_presented > 1 {
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::{CARRIES, Release, TICKED};
    use std::sync::{Mutex, PoisonError};

    /// What XeLL was given, while a test takes it: the frame, and the marker (`None`: its wait).
    static TAKEN: Mutex<Option<Vec<(u32, Option<u32>)>>> = Mutex::new(None);

    pub(super) fn took(id: u32, marker: Option<u32>) -> bool {
        let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
        taken.as_mut().map(|t| t.push((id, marker))).is_some()
    }

    /// XeLL as it is given its wait and markers from the title's tick on, until dropped.
    pub(crate) struct Taking;

    impl Taking {
        pub(crate) fn new() -> Taking {
            *TAKEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Vec::new());
            TICKED.store(true, Release);
            CARRIES.store(true, Release);
            Taking
        }

        pub(crate) fn taken(&self) -> Vec<(u32, Option<u32>)> {
            TAKEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut().map(std::mem::take).unwrap_or_default()
        }
    }

    impl Drop for Taking {
        fn drop(&mut self) {
            CARRIES.store(false, Release);
            TICKED.store(false, Release);
            *TAKEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Steady, at_tick, live, resumes};

    #[test]
    fn the_menu_is_followed_once_it_is_changed() {
        // Started at 3x by the launcher, the menu's own row at off.
        let mut follows = false;
        assert_eq!(live(3, 0, 0, &mut follows), 3);
        assert_eq!(live(3, 0, 1, &mut follows), 2);
        assert_eq!(live(3, 0, 3, &mut follows), 4);
        assert_eq!(live(3, 0, 0, &mut follows), 0);
        assert_eq!(live(3, 0, 2, &mut follows), 3);
        // 5x and 6x are asked for as they are; the swap chain is held to its most.
        assert_eq!(live(3, 0, 5, &mut follows), 6);
        // Started with the row at 2x: off is a change, and so is the way back.
        let mut follows = false;
        assert_eq!(live(2, 1, 1, &mut follows), 2);
        assert_eq!(live(2, 1, 0, &mut follows), 0);
        assert_eq!(live(2, 1, 1, &mut follows), 2);
    }

    /// Turned off in the menu, then a swap chain made again for a new window: it stays off.
    #[test]
    fn the_menus_choice_outlives_a_new_swap_chain() {
        let mut follows = false;
        let at_start = 0;
        assert_eq!(live(4, at_start, 1, &mut follows), 2);
        assert_eq!(live(4, at_start, 0, &mut follows), 0);
        // The second swap chain reads the same state ([`super::MENU`]), not its own start.
        assert_eq!(live(4, at_start, 0, &mut follows), 0);
        let mut new_start = false;
        assert_eq!(live(4, 0, 0, &mut new_start), 4, "what a state of its own would have done");
    }

    #[test]
    fn the_steady_key_resumes_by_default_and_never_drops_xells_wait_unless_asked() {
        assert_eq!(Steady::parse(None), Steady::Resume, "the default since 2.0");
        assert_eq!(Steady::parse(Some("")), Steady::Resume);
        assert_eq!(Steady::parse(Some("resume ")), Steady::Resume);
        assert_eq!(Steady::parse(Some("0")), Steady::Off);
        assert_eq!(Steady::parse(Some("OFF")), Steady::Off);
        assert_eq!(Steady::parse(Some(" 1 ")), Steady::All);
        assert_eq!(Steady::parse(Some("On")), Steady::All);
        assert_eq!(Steady::parse(Some("resume")), Steady::Resume);
        assert!(Steady::Off.xell_waits() && Steady::Resume.xell_waits() && !Steady::All.xell_waits());
    }

    /// After a pause the first frame with inputs is not generated from; the second is. While it runs, every one.
    #[test]
    fn generation_resumes_from_the_second_frame_with_inputs() {
        assert!(!resumes(false, 0));
        assert!(!resumes(false, 1));
        assert!(resumes(false, 2));
        assert!(resumes(false, 9));
        assert!(resumes(true, 1));
    }

    #[test]
    fn the_variable_wins_and_else_the_settings_say() {
        use super::{from_settings, multiplier_of};
        assert_eq!(multiplier_of(Some("3")), 3);
        assert_eq!(multiplier_of(Some(" 4x ")), 4);
        assert_eq!(multiplier_of(Some("5")), 0);
        assert_eq!(multiplier_of(None), 0);
        // The menu's frame generation count, 1 to 5 frames generated: 2x to 4x.
        // Off at the start: nothing of Intel's is made.
        assert_eq!(from_settings(true, 0), 0);
        assert_eq!(from_settings(true, 1), 2);
        assert_eq!(from_settings(true, 2), 3);
        assert_eq!(from_settings(true, 5), 4);
        assert_eq!(from_settings(false, 2), 0);
    }

    #[test]
    fn xell_is_given_the_tick_unless_turned_off() {
        assert!(at_tick(None) && at_tick(Some("1")) && at_tick(Some("")));
        assert!(!at_tick(Some("0")) && !at_tick(Some(" Off ")) && !at_tick(Some("no")));
    }
}
