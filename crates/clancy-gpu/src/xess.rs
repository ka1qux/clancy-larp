//! Intel XeSS super resolution in place of the title's FidelityFX upscaler (`CLANCY_UPSCALER=xess`), on any card:
//! a fourth answer of [`crate::dlss`], whose context, queries and dispatch take a context made for it here.
//!
//! Intel's `libxess.dll` (XeSS SDK 3.0.2, Intel's licence: used as it is, never altered) is loaded from
//! `CLANCY_XESS_PATH`, or the `xess` folder beside `clancy.exe`, and called by function pointer: nothing of Intel's
//! is linked. The structures and numbers are the SDK's public headers' (`xess.h`, `xess_d3d12.h`, packing 8).
//!
//! As DLSS is: the title's jitter queries are answered as FSR answers them (`crate::dlss` `query`), and a dispatch
//! is an XeSS execution recorded into the title's host list where the dispatch stands, with its inputs made
//! readable by compute shaders and the output in the unordered access layout, the layouts XeSS asks for
//! (`crate::dlss` `input_resource`, `output_resource`). XeSS sets its own descriptor heap, root signature and
//! pipeline: the title's next draw or dispatch sets its own again.
//!
//! # The context ([`Runtime`])
//!
//! Made at the first dispatch, for the output size, the flags the title made its context with and a quality
//! setting whose range of render sizes holds the title's ([`quality_for`]). Made again only when the output, the
//! flags or a render size outside that range is asked; the one before is let go once the lists that recorded it
//! have run (their holds): XeSS asks that no list using a context is pending when it is initialized again.
//! Making one is a blocking call that compiles XeSS's kernels: a hitch at the first frame and at a change of mode.
//!
//! # Exposure
//!
//! The title's pre-exposure is taken out by XeSS's exposure multiplier (its inverse), as Intel's guide says. An HDR
//! picture is scaled by the title's exposure texture where the context has one, else by XeSS's own estimate; an
//! SDR one (no FFX_HDR) by 1, with no estimate (the guide's advice for LDR input).
//!
//! # Render size
//!
//! XeSS takes render sizes from a third of the output's up (each quality setting from its optimal size up to the
//! output's, as XeSS 3.0.2 answers on WARP). The layer's ultra performance size (a third, to the nearest 16 pixels)
//! can fall a few pixels under that; while XeSS answers such a side goes to the next 16 pixels instead
//! (`crate::dlss` `render_size`; every other mode keeps the size the other upscalers have), and a change of
//! upscaler to or from XeSS takes the title's frame reset, which makes the sizes again. A render size still outside
//! every range is read as the nearest size XeSS takes (said once).

use std::ffi::{CStr, c_char, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::Interface;

use crate::object::This;

type Handle = *mut c_void;

/// `xess_result_t`: 0 success, above it warnings, below it errors.
fn succeeded(code: i32) -> bool {
    code >= 0
}

/// `xess_quality_settings_t`, from the largest render size to the smallest.
const QUALITIES: [(i32, &str); 7] = [
    (106, "native anti-aliasing"),
    (105, "ultra quality plus"),
    (104, "ultra quality"),
    (103, "quality"),
    (102, "balanced"),
    (101, "performance"),
    (100, "ultra performance"),
];

/// `xess_init_flags_t`.
const INIT_HIGH_RES_MV: u32 = 1 << 0;
const INIT_INVERTED_DEPTH: u32 = 1 << 1;
const INIT_EXPOSURE_SCALE_TEXTURE: u32 = 1 << 2;
const INIT_LDR_INPUT_COLOR: u32 = 1 << 6;
const INIT_JITTERED_MV: u32 = 1 << 7;
const INIT_ENABLE_AUTOEXPOSURE: u32 = 1 << 8;

/// `xess_logging_level_t`: warnings and errors.
const LOG_WARNING: i32 = 2;

/// FidelityFX's context flags (`ffx_upscale.h`), as `crate::dlss` reads them.
const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

const FFX_OK: u32 = 0;
const FFX_ERROR: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

/// `xess_2d_t`.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Size {
    x: u32,
    y: u32,
}

/// `xess_d3d12_init_params_t`.
#[repr(C)]
struct InitParams {
    output: Size,
    quality: i32,
    flags: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
}

/// `xess_d3d12_execute_params_t`.
#[repr(C)]
struct ExecuteParams {
    color: *mut c_void,
    velocity: *mut c_void,
    depth: *mut c_void,
    exposure_scale_texture: *mut c_void,
    responsive_mask: *mut c_void,
    output: *mut c_void,
    jitter: [f32; 2],
    exposure_scale: f32,
    reset_history: u32,
    input_width: u32,
    input_height: u32,
    color_base: Size,
    velocity_base: Size,
    depth_base: Size,
    responsive_mask_base: Size,
    reserved: Size,
    output_base: Size,
    descriptor_heap: *mut c_void,
    descriptor_heap_offset: u32,
}

const _: () = assert!(size_of::<Version>() == 8);
const _: () = assert!(size_of::<InitParams>() == 64);
const _: () = assert!(std::mem::offset_of!(InitParams, temp_buffer_heap) == 24);
const _: () = assert!(std::mem::offset_of!(InitParams, pipeline_library) == 56);
const _: () = assert!(size_of::<ExecuteParams>() == 136);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, output) == 40);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, jitter) == 48);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, input_width) == 64);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, output_base) == 112);
const _: () = assert!(std::mem::offset_of!(ExecuteParams, descriptor_heap) == 120);

type LogFn = unsafe extern "C" fn(*const c_char, i32);

/// The exports of `libxess.dll` this uses.
struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    init: unsafe extern "C" fn(Handle, *const InitParams) -> i32,
    execute: unsafe extern "C" fn(Handle, *mut c_void, *const ExecuteParams) -> i32,
    destroy: unsafe extern "C" fn(Handle) -> i32,
    optimal: unsafe extern "C" fn(Handle, *const Size, i32, *mut Size, *mut Size, *mut Size) -> i32,
    velocity_scale: unsafe extern "C" fn(Handle, f32, f32) -> i32,
    jitter_scale: unsafe extern "C" fn(Handle, f32, f32) -> i32,
    exposure_multiplier: unsafe extern "C" fn(Handle, f32) -> i32,
    logging: unsafe extern "C" fn(Handle, i32, LogFn) -> i32,
}

// SAFETY: function pointers into a library loaded for the life of the process.
unsafe impl Send for Api {}
// SAFETY: as above.
unsafe impl Sync for Api {}

/// Where Intel's library is (asked at the run's start), and its exports (loaded at the title's first context made
/// for XeSS: a run that does not ask for XeSS never loads it).
static FOUND: OnceLock<Result<std::path::PathBuf, String>> = OnceLock::new();
static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();
/// Whether XeSS made a context on the host's device (asked once, at the title's first context).
static PROBED: OnceLock<Result<(), String>> = OnceLock::new();

/// Contexts made and let go, executions, and dispatches that recorded nothing, since the start.
static MADE: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
static EXECUTED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// The folder of Intel's libraries: `CLANCY_XESS_PATH`, else `xess` beside `clancy.exe`.
fn folder() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var("CLANCY_XESS_PATH").ok().filter(|p| !p.trim().is_empty()) {
        return Some(std::path::PathBuf::from(dir.trim()));
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("xess"))
}

/// Intel's library where it is: `libxess.dll` in [`folder`].
fn found() -> Result<std::path::PathBuf, String> {
    let dir = folder().ok_or("CLANCY_XESS_PATH unset and no folder of clancy.exe")?;
    let path = dir.join("libxess.dll");
    if path.is_file() { Ok(path) } else { Err(format!("no {}", path.display())) }
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let path = found()?;
    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    // SAFETY: a terminated path; the library's own folder is searched for what it loads.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module.is_null() {
        return Err(format!("{} did not load", path.display()));
    }
    let find = |name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as usize)
            .ok_or_else(|| format!("libxess.dll has no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($n:literal) => {
            // SAFETY: the SDK's export of the field's signature (`xess.h`, `xess_d3d12.h`).
            unsafe { std::mem::transmute::<usize, _>(find($n)?) }
        };
    }
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(c"xessGetVersion");
    let mut v = Version::default();
    // SAFETY: room for the answer.
    if succeeded(unsafe { get_version(&mut v) }) {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(c"xessD3D12CreateContext"),
        init: f!(c"xessD3D12Init"),
        execute: f!(c"xessD3D12Execute"),
        destroy: f!(c"xessDestroyContext"),
        optimal: f!(c"xessGetOptimalInputResolution"),
        velocity_scale: f!(c"xessSetVelocityScale"),
        jitter_scale: f!(c"xessSetJitterScale"),
        exposure_multiplier: f!(c"xessSetExposureMultiplier"),
        logging: f!(c"xessSetLoggingCallback"),
    })
}

fn api() -> Option<&'static Api> {
    API.get()?.as_ref().ok()
}

/// Looks for Intel's library, once (the run's start, `apps/clancy`): where it is, or why not. It is loaded only
/// when the title makes a context for XeSS ([`probe`]).
pub fn prepare() -> Result<String, String> {
    match FOUND.get_or_init(found) {
        Ok(path) => Ok(format!("Intel XeSS at {} (loaded when asked for)", path.display())),
        Err(why) => Err(why.clone()),
    }
}

/// XeSS can answer in this run: its library is there, and it did not fail to load nor refuse the host's device.
pub(crate) fn ready() -> bool {
    FOUND.get().is_some_and(Result::is_ok) && API.get().is_none_or(Result::is_ok) && PROBED.get().is_none_or(Result::is_ok)
}

/// Whether XeSS makes a context on the host's device, asked once (a context made and let go): where it does not,
/// the title's contexts go to another upscaler and the settings say why.
pub(crate) fn probe() -> bool {
    PROBED
        .get_or_init(|| {
            let api = match API.get_or_init(load) {
                Ok(api) => api,
                Err(why) => {
                    crate::dlss::missing(crate::dlss::XESS, why);
                    tracing::warn!("XeSS: {why}; the card's maker's upscaler answers from the title's next frame reset");
                    return Err(why.clone());
                }
            };
            tracing::info!(version = version().unwrap_or("?"), "XeSS: Intel's library loaded");
            let host = crate::host::host().ok_or("no host device")?;
            let mut handle: Handle = null_mut();
            // SAFETY: the host's device and room for the handle.
            let code = unsafe { (api.create)(host.device.as_raw(), &mut handle) };
            if !succeeded(code) || handle.is_null() {
                let why = format!("Intel XeSS refused this card or driver (code {code})");
                crate::dlss::missing(crate::dlss::XESS, &why);
                tracing::warn!("XeSS: {why}; the card's maker's upscaler answers from the title's next frame reset");
                return Err(why);
            }
            // SAFETY: the context just made, never used.
            unsafe { (api.destroy)(handle) };
            Ok(())
        })
        .is_ok()
}

/// Intel's library failed to load, or refused the host's card or driver (asked at the title's first context made
/// for XeSS): XeSS asked for goes to the card's maker's upscaler (`crate::dlss` `resolve`).
pub(crate) fn refused() -> bool {
    PROBED.get().is_some_and(Result::is_err)
}

/// [`refused`], with the host's device asked ([`probe`]) as soon as there is one: XeSS is asked for and its library
/// is there, so the library is loaded here (at the title's first question of which upscaler answers, or the
/// settings menu's).
pub(crate) fn refused_by_now() -> bool {
    if PROBED.get().is_none() && FOUND.get().is_some_and(Result::is_ok) && crate::host::host_if_initialized().is_some() {
        probe();
    }
    refused()
}

/// The version of Intel's library, where it loaded.
pub(crate) fn version() -> Option<&'static str> {
    VERSION.get().map(String::as_str)
}

unsafe extern "C" fn log(message: *const c_char, level: i32) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if message.is_null() || SAID.fetch_add(1, Relaxed) >= 50 {
        return;
    }
    // SAFETY: the SDK passes a terminated message, valid for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    tracing::warn!(level, "XeSS: {} (the first 50 said)", text.trim_end());
}

/// XeSS's flags for a context the title made with FidelityFX's `ffx_flags`, given an exposure texture or not.
fn init_flags(ffx_flags: u32, exposure_texture: bool) -> u32 {
    let hdr = ffx_flags & FFX_HDR != 0;
    let mut flags = 0;
    if !hdr {
        flags |= INIT_LDR_INPUT_COLOR;
    }
    if ffx_flags & FFX_DEPTH_INVERTED != 0 {
        flags |= INIT_INVERTED_DEPTH;
    }
    if ffx_flags & FFX_DISPLAY_RESOLUTION_MV != 0 {
        flags |= INIT_HIGH_RES_MV;
    }
    if ffx_flags & FFX_MV_JITTERED != 0 {
        flags |= INIT_JITTERED_MV;
    }
    if hdr {
        flags |= if exposure_texture { INIT_EXPOSURE_SCALE_TEXTURE } else { INIT_ENABLE_AUTOEXPOSURE };
    }
    flags
}

/// The render sizes a quality setting takes for an output: optimal, least and most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    optimal: [u32; 2],
    least: [u32; 2],
    most: [u32; 2],
}

impl Range {
    fn holds(&self, render: [u32; 2]) -> bool {
        (0..2).all(|i| self.least[i] <= render[i] && render[i] <= self.most[i])
    }

    /// How far `render` is from the range (0 inside it).
    fn distance(&self, render: [u32; 2]) -> u32 {
        (0..2).map(|i| self.least[i].saturating_sub(render[i]) + render[i].saturating_sub(self.most[i])).sum()
    }
}

/// The quality setting for `render`, of those `ranges` gives (`None`: one XeSS refused): one whose range holds it,
/// the optimal size nearest; else the one nearest it. With the range, and whether it holds `render`.
fn quality_for(render: [u32; 2], ranges: &[(i32, Option<Range>)]) -> Option<(i32, Range, bool)> {
    let off = |r: &Range| r.optimal[0].abs_diff(render[0]) + r.optimal[1].abs_diff(render[1]);
    let known = ranges.iter().filter_map(|(q, r)| r.map(|r| (*q, r)));
    let inside = known.clone().filter(|(_, r)| r.holds(render)).min_by_key(|(_, r)| off(r));
    inside.map(|(q, r)| (q, r, true)).or_else(|| known.min_by_key(|(_, r)| (r.distance(render), off(r))).map(|(q, r)| (q, r, false)))
}

/// The render size XeSS is told: the title's, held to the range.
fn input_size(render: [u32; 2], range: &Range) -> [u32; 2] {
    [0, 1].map(|i| render[i].clamp(range.least[i], range.most[i].max(range.least[i])))
}

/// What a context is made for: the output and XeSS's flags (its quality setting goes with its range).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    output: [u32; 2],
    flags: u32,
}

/// An XeSS context, made and initialized, with what its last execution was told. Let go when the last share goes:
/// the title's context's, and each host list's that recorded it, after it has run.
pub(crate) struct Runtime {
    handle: usize,
    key: Key,
    range: Range,
    /// Velocity scale, exposure multiplier, and the dispatch of the last execution (0: none yet), set under the lock
    /// with the execution.
    told: Mutex<Told>,
}

#[derive(Default)]
struct Told {
    velocity: Option<[f32; 2]>,
    exposure: Option<f32>,
    dispatch: u64,
}

// SAFETY: the handle is used under `told`'s lock, and destroyed once, in `Drop`.
unsafe impl Send for Runtime {}
// SAFETY: as above.
unsafe impl Sync for Runtime {}

impl Drop for Runtime {
    fn drop(&mut self) {
        let Some(api) = api() else { return };
        // SAFETY: a context of ours; every list that recorded it has run (their holds).
        let code = unsafe { (api.destroy)(self.handle as Handle) };
        if !succeeded(code) {
            tracing::warn!(code, "XeSS: a context could not be let go");
        }
        RELEASED.fetch_add(1, Relaxed);
    }
}

/// `CLANCY_XESS_JITTER=negate`: the jitter given to XeSS with its sign turned (for a test of the sign: the title's
/// goes to XeSS as it goes to DLSS).
fn jitter_negated() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("CLANCY_XESS_JITTER").is_ok_and(|v| v.trim().eq_ignore_ascii_case("negate")))
}

/// Makes and initializes a context for `output`, `flags` and the quality setting fit for `render`; None, said once,
/// where XeSS refuses.
fn make(api: &Api, render: [u32; 2], output: [u32; 2], flags: u32) -> Option<Runtime> {
    let _zone = clancy_tracy::zone!("upscaler: XeSS context");
    let host = crate::host::host()?;
    let mut handle: Handle = null_mut();
    // SAFETY: the host's device and room for the handle.
    let code = unsafe { (api.create)(host.device.as_raw(), &mut handle) };
    if !succeeded(code) || handle.is_null() {
        once_failed("making a context", code);
        return None;
    }
    let size = Size { x: output[0], y: output[1] };
    let ranges: Vec<(i32, Option<Range>)> = QUALITIES
        .iter()
        .map(|&(q, _)| {
            let (mut optimal, mut least, mut most) = (Size::default(), Size::default(), Size::default());
            // SAFETY: a made context and room for the answers.
            let code = unsafe { (api.optimal)(handle, &size, q, &mut optimal, &mut least, &mut most) };
            let range = (succeeded(code) && most.x != 0 && most.y != 0)
                .then(|| Range { optimal: [optimal.x, optimal.y], least: [least.x, least.y], most: [most.x, most.y] });
            (q, range)
        })
        .collect();
    let Some((quality, range, holds)) = quality_for(render, &ranges) else {
        // SAFETY: the context made above.
        unsafe { (api.destroy)(handle) };
        once_failed("finding a quality setting for the output", -1);
        return None;
    };
    if !holds {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                render = format_args!("{}x{}", render[0], render[1]),
                takes = format_args!("{}x{} to {}x{}", range.least[0], range.least[1], range.most[0], range.most[1]),
                "XeSS: the render size is outside every size XeSS takes for this output; it reads the nearest it takes \
                 (said once)"
            );
        }
    }
    let params = InitParams {
        output: size,
        quality,
        flags,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
    };
    let name = QUALITIES.iter().find(|(q, _)| *q == quality).map_or("?", |(_, n)| n);
    // SAFETY: a made context and its parameters.
    let code = unsafe {
        (api.logging)(handle, LOG_WARNING, log);
        (api.init)(handle, &params)
    };
    if !succeeded(code) {
        // SAFETY: the context made above, never used in a list.
        unsafe { (api.destroy)(handle) };
        once_failed("initializing a context", code);
        return None;
    }
    let sign = if jitter_negated() { -1.0 } else { 1.0 };
    // SAFETY: an initialized context.
    unsafe { (api.jitter_scale)(handle, sign, sign) };
    MADE.fetch_add(1, Relaxed);
    tracing::info!(
        version = version().unwrap_or("?"),
        quality = name,
        render = format_args!("{}x{}", render[0], render[1]),
        takes = format_args!("{}x{} to {}x{}", range.least[0], range.least[1], range.most[0], range.most[1]),
        output = format_args!("{}x{}", output[0], output[1]),
        flags = format_args!("{flags:#x}"),
        "XeSS: a context made"
    );
    Some(Runtime { handle: handle as usize, key: Key { output, flags }, range, told: Mutex::new(Told::default()) })
}

fn once_failed(what: &str, code: i32) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::error!(what, code, "XeSS: a call failed; the output keeps what it had (said once)");
    }
}

/// The XeSS side of a title's context: its runtime, and what the last that could not be made was asked for (not
/// tried again while the title asks the same).
#[derive(Default)]
pub(crate) struct Side {
    runtime: Mutex<Option<Arc<Runtime>>>,
    refused: Mutex<Option<([u32; 2], [u32; 2], u32)>>,
}

/// What a dispatch of the title's gives XeSS (`crate::dlss` `dispatch` reads it from the description).
pub(crate) struct Asked {
    pub(crate) flags: u32,
    pub(crate) color: This,
    pub(crate) depth: This,
    pub(crate) vectors: This,
    pub(crate) exposure: This,
    pub(crate) output: This,
    pub(crate) jitter: [f32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) render: [u32; 2],
    pub(crate) upscale: [u32; 2],
    pub(crate) pre_exposure: f32,
    pub(crate) reset: bool,
    pub(crate) planes: [f32; 2],
    pub(crate) fov: f32,
    /// The context's dispatch, counted from 1 (`crate::dlss` `Context::dispatches`).
    pub(crate) dispatch: u64,
}

/// Whether XeSS's history starts again at `dispatch`: the title's reset, a new context, or a dispatch of the
/// context's that did not reach it (the one before is not `last`).
fn restarts(reset: bool, last: u64, dispatch: u64) -> bool {
    reset || last == 0 || last.checked_add(1) != Some(dispatch)
}

/// The title's upscaler dispatch on an XeSS context: recorded where the dispatch stands in the title's list (module
/// comment). The FidelityFX answer: OK where XeSS recorded its work.
pub(crate) fn dispatch(side: &Side, a: &Asked, title_list: This) -> u32 {
    let _zone = clancy_tracy::zone!("upscaler: XeSS");
    let Some(api) = api() else { return FFX_ERROR };
    let mut code = FFX_ERROR;
    let mut ran = false;
    crate::list::with_state(title_list, |list, state| {
        ran = true;
        let found = (
            crate::dlss::input_resource(list, a.color),
            crate::dlss::input_resource(list, a.depth),
            crate::dlss::input_resource(list, a.vectors),
            crate::dlss::output_resource(list, a.output),
        );
        let (Some(color), Some(depth), Some(vectors), Some(output)) = found else {
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    colour = found.0.is_some(),
                    depth = found.1.is_some(),
                    motion_vectors = found.2.is_some(),
                    output = found.3.is_some(),
                    "XeSS: a dispatch recorded nothing; a resource the title named has no host copy (false), and the \
                     output keeps what it had (said once)"
                );
            }
            return;
        };
        let hdr = a.flags & FFX_HDR != 0;
        let exposure = (hdr && a.flags & FFX_AUTO_EXPOSURE == 0).then(|| crate::dlss::input_resource(list, a.exposure)).flatten();
        let flags = init_flags(a.flags, exposure.is_some());
        let (runtime, old) = {
            let mut slot = side.runtime.lock().unwrap_or_else(|e| e.into_inner());
            let fits = slot.as_ref().is_some_and(|r| r.key.output == a.upscale && r.key.flags == flags && r.range.holds(a.render));
            let asked = (a.render, a.upscale, flags);
            let mut refused = side.refused.lock().unwrap_or_else(|e| e.into_inner());
            if fits {
                (slot.clone(), None)
            } else if *refused == Some(asked) {
                // Not made again for a size outside its range while the same is asked: the one there still reads it.
                (slot.clone().filter(|r| r.key.output == a.upscale && r.key.flags == flags), None)
            } else {
                crate::cardzones::own(list, crate::dlss::CARD_UPSCALING);
                let made = make(api, a.render, a.upscale, flags).map(Arc::new);
                // A context that does not hold the size it was made for is not made again for that size.
                *refused = match &made {
                    Some(r) if r.range.holds(a.render) => None,
                    _ => Some(asked),
                };
                match made {
                    Some(made) => {
                        let old = slot.replace(made.clone());
                        (Some(made), old)
                    }
                    None => (slot.clone(), None),
                }
            }
        };
        // The context's share of the one before goes here; the lists that recorded it keep theirs.
        drop(old);
        let Some(runtime) = runtime else { return };
        let input = input_size(a.render, &runtime.range);
        let scale = a.vectors_scale.map(|s| if s == 0.0 { 1.0 } else { s });
        let multiplier = 1.0 / crate::dlss::sanitize_pre_exposure(a.pre_exposure);
        let result = {
            let mut told = runtime.told.lock().unwrap_or_else(|e| e.into_inner());
            let handle = runtime.handle as Handle;
            // SAFETY: an initialized context, under its lock.
            unsafe {
                if told.velocity != Some(scale) && succeeded((api.velocity_scale)(handle, scale[0], scale[1])) {
                    told.velocity = Some(scale);
                }
                if told.exposure != Some(multiplier) && succeeded((api.exposure_multiplier)(handle, multiplier)) {
                    told.exposure = Some(multiplier);
                }
            }
            let params = ExecuteParams {
                color: color.as_raw(),
                velocity: vectors.as_raw(),
                depth: depth.as_raw(),
                exposure_scale_texture: exposure.map_or(null_mut(), Interface::as_raw),
                responsive_mask: null_mut(),
                output: output.as_raw(),
                jitter: a.jitter,
                exposure_scale: 1.0,
                reset_history: u32::from(restarts(a.reset, told.dispatch, a.dispatch)),
                input_width: input[0],
                input_height: input[1],
                color_base: Size::default(),
                velocity_base: Size::default(),
                depth_base: Size::default(),
                responsive_mask_base: Size::default(),
                reserved: Size::default(),
                output_base: Size::default(),
                descriptor_heap: null_mut(),
                descriptor_heap_offset: 0,
            };
            crate::cardzones::own(list, "layer: upscaler (XeSS)");
            // SAFETY: an initialized context, an open host list, and the title's resources in the layouts XeSS
            // asks for, alive until the list has run.
            let result = unsafe { (api.execute)(handle, list.list.as_raw(), &params) };
            told.dispatch = if succeeded(result) { a.dispatch } else { 0 };
            result
        };
        // XeSS left the list with heaps, a root signature and a pipeline of its own.
        state.after_foreign(list);
        // The list's run needs the context: let go only after it.
        list.hold(Box::new(runtime));
        if !succeeded(result) {
            once_failed("recording the upscaling", result);
            crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
            return;
        }
        EXECUTED.fetch_add(1, Relaxed);
        code = FFX_OK;
        crate::overlay::perf::note_upscale(input, [0, 0]);
        crate::dlssfg::dispatched(
            list,
            title_list,
            &crate::dlssfg::Dispatched {
                depth: a.depth,
                vectors: a.vectors,
                render: a.render,
                upscale: a.upscale,
                vectors_scale: a.vectors_scale,
                jitter: a.jitter,
                reset: a.reset,
                planes: a.planes,
                fov: a.fov,
                depth_inverted: a.flags & FFX_DEPTH_INVERTED != 0,
                vectors_jittered: a.flags & FFX_MV_JITTERED != 0,
                vectors_at_output: a.flags & FFX_DISPLAY_RESOLUTION_MV != 0,
            },
        );
        crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
    });
    if !ran {
        SKIPPED.fetch_add(1, Relaxed);
    }
    code
}

/// The words of the upscaler's report line: XeSS's counts since the start, once it has made a context.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() -> Option<String> {
    let made = MADE.load(Relaxed);
    (made != 0).then(|| {
        format!(
            "XeSS {}: {} executions, {} dispatches that recorded nothing; {made} contexts made, {} let go",
            version().unwrap_or("?"),
            EXECUTED.load(Relaxed),
            SKIPPED.load(Relaxed),
            RELEASED.load(Relaxed),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(optimal: [u32; 2], least: [u32; 2], most: [u32; 2]) -> Option<Range> {
        Some(Range { optimal, least, most })
    }

    /// The ranges `libxess.dll` of the XeSS SDK 3.0.2 gives for a 2560x1440 output, on WARP (the ignored test
    /// below, 21/12/2026): from each quality's optimal size up to the output's.
    fn ranges() -> Vec<(i32, Option<Range>)> {
        vec![
            (106, range([2560, 1440], [2560, 1440], [2560, 1440])),
            (105, range([1970, 1108], [1970, 1108], [2560, 1440])),
            (104, range([1707, 960], [1707, 960], [2560, 1440])),
            (103, range([1506, 848], [1506, 848], [2560, 1440])),
            (102, range([1280, 720], [1280, 720], [2560, 1440])),
            (101, range([1114, 627], [1114, 627], [2560, 1440])),
            (100, range([854, 480], [854, 480], [2560, 1440])),
        ]
    }

    #[test]
    fn the_quality_is_one_whose_range_holds_the_render_size_and_nearest_its_optimal() {
        assert_eq!(quality_for([2560, 1440], &ranges()).map(|(q, _, h)| (q, h)), Some((106, true)));
        assert_eq!(quality_for([1280, 720], &ranges()).map(|(q, _, h)| (q, h)), Some((102, true)));
        assert_eq!(quality_for([1712, 960], &ranges()).map(|(q, _, h)| (q, h)), Some((104, true)));
        assert_eq!(quality_for([864, 480], &ranges()).map(|(q, _, h)| (q, h)), Some((100, true)));
        // Under every range: the nearest, said not to hold it.
        assert_eq!(quality_for([848, 480], &ranges()).map(|(q, _, h)| (q, h)), Some((100, false)));
        // One XeSS refused is never picked; none at all, nothing.
        // The layer's modes at 2560x1440 (`crate::dlss` `size_up_to`): each in a range.
        for (render, q) in [([1712, 960], 104), ([1488, 832], 102), ([1280, 720], 102), ([864, 480], 100)] {
            assert_eq!(quality_for(render, &ranges()).map(|(q, _, h)| (q, h)), Some((q, true)), "{render:?}");
        }
        let mut some = ranges();
        some[6].1 = None;
        assert_eq!(quality_for([864, 480], &some).map(|(q, _, h)| (q, h)), Some((101, false)));
        assert_eq!(quality_for([864, 480], &[(100, None)]), None);
    }

    #[test]
    fn a_render_size_outside_the_range_is_read_as_the_nearest_it_takes() {
        let r = Range { optimal: [854, 480], least: [854, 480], most: [2560, 1440] };
        assert_eq!(input_size([848, 480], &r), [854, 480]);
        assert_eq!(input_size([1280, 720], &r), [1280, 720]);
        assert!(r.holds([854, 480]) && !r.holds([848, 480]));
        assert_eq!(r.distance([848, 478]), 8);
    }

    #[test]
    fn the_flags_follow_the_titles_context() {
        // The title's 1.0.2.1 context: HDR, inverted depth, render-size vectors without jitter, an exposure texture.
        let title = FFX_HDR | FFX_DEPTH_INVERTED;
        assert_eq!(init_flags(title, true), INIT_INVERTED_DEPTH | INIT_EXPOSURE_SCALE_TEXTURE);
        assert_eq!(init_flags(title, false), INIT_INVERTED_DEPTH | INIT_ENABLE_AUTOEXPOSURE);
        assert_eq!(init_flags(FFX_DISPLAY_RESOLUTION_MV | FFX_MV_JITTERED, true), INIT_LDR_INPUT_COLOR | INIT_HIGH_RES_MV | INIT_JITTERED_MV);
    }

    #[test]
    fn the_history_starts_again_at_a_reset_a_new_context_or_a_dispatch_missed() {
        assert!(!restarts(false, 41, 42));
        assert!(restarts(true, 41, 42));
        assert!(restarts(false, 0, 1), "a new context");
        assert!(restarts(false, 40, 42), "one that did not reach XeSS");
        assert!(restarts(false, u64::MAX, 0));
    }

    /// Intel's library, where the launcher put it (`CLANCY_XESS_PATH`): loaded, a context made on WARP, and every
    /// quality's range asked. Not on WARP: XeSS may refuse it, which is said and not failed.
    #[test]
    #[ignore = "needs Intel's libxess.dll in CLANCY_XESS_PATH"]
    fn intels_library_loads_and_answers_the_ranges() {
        let line = prepare().expect("libxess.dll is there");
        assert!(line.contains("XeSS"), "{line}");
        let api = API.get_or_init(load).as_ref().expect("its exports");
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain DXGI and D3D12 calls.
        let device = unsafe {
            let adapter: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>().and_then(|f| f.EnumWarpAdapter()).expect("WARP");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a WARP device");
            device.expect("device")
        };
        let mut handle: Handle = null_mut();
        // SAFETY: a live device and room for the handle.
        let code = unsafe { (api.create)(device.as_raw(), &mut handle) };
        if !succeeded(code) {
            eprintln!("XeSS refused WARP (code {code})");
            return;
        }
        let size = Size { x: 2560, y: 1440 };
        for (q, name) in QUALITIES {
            let (mut o, mut l, mut m) = (Size::default(), Size::default(), Size::default());
            // SAFETY: a made context and room for the answers.
            let code = unsafe { (api.optimal)(handle, &size, q, &mut o, &mut l, &mut m) };
            eprintln!("{name}: code {code}, optimal {o:?}, least {l:?}, most {m:?}");
        }
        // SAFETY: the context made above.
        unsafe { (api.destroy)(handle) };
    }
}
