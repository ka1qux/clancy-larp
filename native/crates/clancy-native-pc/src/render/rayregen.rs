//! AMD FSR Ray Regeneration in the place of the engine's own filters for traced reflections
//! (`CLANCY_FSR_RAY_REGEN=1`, or the `F1` row `fsr_ray_regen`; off by default, experimental).
//!
//! Ray Regeneration is AMD's machine-learning denoiser for ray-traced light (`ffx_denoiser.h`
//! of FidelityFX SDK 2.4.0, version 1.2.1), in `amd_fidelityfx_denoiser_dx12.dll` beside FSR's
//! loader. AMD runs it on RX 9000 cards (RDNA 4) under Windows 11 only: on another card the row
//! is dimmed with that reason on AMD cards and hidden on others.
//!
//! What it wants is light as the rays brought it, without the colour of the surface and before any
//! filter. So it does not get the finished picture. The engine traces reflections, filters each picture's
//! samples among neighbours ([`FILTERED`]), takes earlier pictures along ([`RESOLVED`]) and mends where there
//! were none ([`MENDED`]). The first two say where the samples, how far the rays went and the camera are; right
//! behind the last, `rayregen_prep.hlsl` makes the library's inputs of that, the library runs, and
//! `rayregen_put.hlsl` writes what it made where the engine's light for reflections lies. The engine shades with that as with
//! its own. Its filters go on running: where anything is missing, their picture is simply the one that stays.
//!
//! Nothing here is waited for: the library's context is made by a thread of its own. Whatever fails ends it
//! for the run. From Clancy's `clancy-gpu/src/rayregen.rs` (GPL-3.0-or-later).
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::clock;
use super::engine::Pipe;
use super::fsr::{self, BACKEND, Backend, Header, Library, NONE, Named, READ, WRITTEN, alone};
use super::passes::{Is, Pass, texture, turn};
use super::records::Says;
use super::recorder::Recorder;
use super::rr::{self, VIEW, View};
use super::textures::Tex;

/// AMD's library, beside FSR's loader.
pub const LIBRARY: &str = "amd_fidelityfx_denoiser_dx12.dll";

/// `FFX_DENOISER_VERSION` (1.2.1).
const VERSION: u32 = (1 << 22) | (2 << 12) | 1;
/// `FFX_DENOISER_SIGNAL_INDIRECT_SPECULAR`.
const SIGNAL_INDIRECT_SPECULAR: u32 = 1 << 5;
/// `FFX_DENOISER_DISPATCH_RESET`, `FFX_DENOISER_DISPATCH_NON_ENCODED_ALBEDO`.
const DISPATCH_RESET: u32 = 1 << 0;
const DISPATCH_NON_ENCODED_ALBEDO: u32 = 1 << 1;

const CREATE_DENOISER: u64 = 0x0005_0001;
const DISPATCH_DENOISER: u64 = 0x0005_0041;
const DISPATCH_DENOISER_INDIRECT_SPECULAR: u64 = 0x0005_0048;
const QUERY_DENOISER_DEFAULT_KEYVALUE: u64 = 0x0005_0081;
const QUERY_DENOISER_GPU_MEMORY: u64 = 0x0005_0082;
const CONFIGURE_DENOISER_KEYVALUE: u64 = 0x0005_0021;

/// `ffxCreateContextDescDenoiser`.
#[repr(C)]
struct CreateDenoiser {
    header: Header,
    version: u32,
    max_render: [u32; 2],
    signal_flags: u32,
    checkerboard_flags: u32,
    flags: u32,
}

/// `ffxDispatchDescDenoiser`. Matrices row-major with row vectors (`v' = vM`).
#[repr(C)]
struct DispatchDenoiser {
    header: Header,
    command_list: *mut c_void,
    linear_depth: Named,
    motion_vectors: Named,
    normals: Named,
    specular_albedo: Named,
    diffuse_albedo: Named,
    motion_vector_scale: [f32; 3],
    jitter: [f32; 2],
    camera_delta: [f32; 3],
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    depth_bounds: [f32; 2],
    render: [u32; 2],
    frame_index: u32,
    flags: u32,
}

/// `FfxApiDenoiserSignal`.
#[repr(C)]
struct Signal {
    input: Named,
    output: Named,
    checkerboard_origin: u32,
}

/// `ffxDispatchDescDenoiserIndirectSpecular`.
#[repr(C)]
struct DispatchSignal {
    header: Header,
    signal: Signal,
}

/// `ffxQueryDescDenoiserGetDefaultKeyValue`.
#[repr(C)]
struct DefaultKeyValue {
    header: Header,
    key: u64,
    count: u64,
    data: *mut c_void,
}

/// `ffxConfigureDescDenoiserKeyValue`.
#[repr(C)]
struct ConfigureKeyValue {
    header: Header,
    key: u64,
    count: u64,
    data: *const c_void,
}

/// `ffxQueryDescDenoiserGetGPUMemoryUsage`.
#[repr(C)]
struct GpuMemory {
    header: Header,
    device: *mut c_void,
    max_render: [u32; 2],
    signal_flags: u32,
    checkerboard_flags: u32,
    flags: u32,
    usage: *mut [u64; 2],
}

const _: () = {
    assert!(std::mem::size_of::<CreateDenoiser>() == 40);
    assert!(std::mem::offset_of!(DispatchDenoiser, command_list) == 16);
    assert!(std::mem::offset_of!(DispatchDenoiser, linear_depth) == 24);
    assert!(std::mem::offset_of!(DispatchDenoiser, diffuse_albedo) == 216);
    assert!(std::mem::offset_of!(DispatchDenoiser, motion_vector_scale) == 264);
    assert!(std::mem::offset_of!(DispatchDenoiser, jitter) == 276);
    assert!(std::mem::offset_of!(DispatchDenoiser, camera_delta) == 284);
    assert!(std::mem::offset_of!(DispatchDenoiser, view) == 296);
    assert!(std::mem::offset_of!(DispatchDenoiser, projection) == 360);
    assert!(std::mem::offset_of!(DispatchDenoiser, depth_bounds) == 424);
    assert!(std::mem::offset_of!(DispatchDenoiser, render) == 432);
    assert!(std::mem::offset_of!(DispatchDenoiser, frame_index) == 440);
    assert!(std::mem::size_of::<DispatchDenoiser>() == 448);
    assert!(std::mem::offset_of!(Signal, checkerboard_origin) == 96);
    assert!(std::mem::size_of::<DispatchSignal>() == 120);
    assert!(std::mem::size_of::<DefaultKeyValue>() == 40);
    assert!(std::mem::size_of::<ConfigureKeyValue>() == 40);
    assert!(std::mem::offset_of!(GpuMemory, usage) == 48);
};

// --- Asked for, and why it does nothing -------------------------------------

const WANT_UNSET: u8 = 0;
const WANT_OFF: u8 = 1;
const WANT_ON: u8 = 2;

static WANTED: AtomicU8 = AtomicU8::new(WANT_UNSET);

fn env_requested() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let on = std::env::var("CLANCY_FSR_RAY_REGEN").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"));
        if on {
            tracing::info!("CLANCY_FSR_RAY_REGEN=1: AMD FSR Ray Regeneration asked for (experimental; RX 9000 under FSR)");
        }
        on
    })
}

fn wants(wanted: u8, env: impl FnOnce() -> bool) -> bool {
    match wanted {
        WANT_ON => true,
        WANT_OFF => false,
        _ => env(),
    }
}

/// Whether the player asked for it (the row, else the variable).
pub(crate) fn requested() -> bool {
    wants(WANTED.load(Relaxed), env_requested)
}

/// The settings' row, live: off lets go of the context and the textures once in-flight lists finish.
pub(crate) fn set(on: bool) {
    WANTED.store(if on { WANT_ON } else { WANT_OFF }, Relaxed);
    if !on {
        TRACKED.store(false, Relaxed);
        release();
    }
}

/// Lets go of the denoiser context and textures (kept until the card is through with them: [`Session::sweep`]).
fn release() {
    let mut session = held(&SESSION);
    if session.denoiser.is_some() || session.textures.is_some() {
        tracing::info!("FSR Ray Regeneration: context and textures let go");
    }
    session.leave();
}

fn held<T>(lock: &'static Mutex<T>) -> MutexGuard<'static, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the row is shown at all: on an AMD card only.
pub(crate) fn offered() -> bool {
    super::card::radeon().is_some()
}

/// Why it does nothing as things stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unused {
    Card,
    Windows,
    Upscaler,
    Library,
    Rays,
    Memory,
    Refused,
}

impl Unused {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Unused::Card => "status.fsr_ray_regen_card",
            Unused::Windows => "status.fsr_ray_regen_windows",
            Unused::Upscaler => "status.fsr_ray_regen_upscaler",
            Unused::Library => "status.fsr_ray_regen_library",
            Unused::Rays => "status.fsr_ray_regen_rays",
            Unused::Memory => "status.fsr_ray_regen_memory",
            Unused::Refused => "status.fsr_ray_regen_refused",
        }
    }
}

/// What it depends on.
#[derive(Clone, Copy)]
struct Known {
    rdna4: bool,
    windows: bool,
    fsr: bool,
    library: bool,
    rays: bool,
    given_up: Option<Unused>,
}

/// What will not change comes first, then what the player can change, then what came of it in this run.
fn unused_why(k: Known) -> Option<Unused> {
    [(k.rdna4, Unused::Card), (k.windows, Unused::Windows), (k.fsr, Unused::Upscaler), (k.library, Unused::Library), (k.rays, Unused::Rays)]
        .into_iter()
        .find_map(|(fine, why)| (!fine).then_some(why))
        .or(k.given_up)
}

/// The first build of Windows 11, which AMD asks for. (One that does not say its build is let through: the library has its own say.)
const WINDOWS: u32 = 22000;

fn windows_fits() -> bool {
    static FITS: OnceLock<bool> = OnceLock::new();
    *FITS.get_or_init(|| crate::panels::windows_build().is_none_or(|build| build >= WINDOWS))
}

fn library_present() -> bool {
    fsr::folder().is_some_and(|dir| dir.join(LIBRARY).is_file())
}

/// Why the row does nothing on this PC as things stand; `None` when active/ready.
pub(crate) fn unused() -> Option<Unused> {
    let rdna4 = super::card::rdna4();
    unused_why(Known {
        rdna4,
        windows: windows_fits(),
        fsr: super::upscaler::is_fsr(),
        library: rdna4 && library_present(),
        rays: super::hooks::rays(),
        given_up: GIVEN_UP.get().copied(),
    })
}

/// It stays off for the rest of the run: said once, and everything of it goes.
fn give_up(session: &mut Session, as_what: Unused, why: &str) {
    if GIVEN_UP.set(as_what).is_ok() {
        tracing::warn!(why, "FSR Ray Regeneration: off for the run; the engine's own filters make its reflections, as without it");
    }
    TRACKED.store(false, Relaxed);
    session.leave();
}

/// What [`settle`] found last.
static TRACKED: AtomicBool = AtomicBool::new(false);

/// Before each picture is upscaled: whether it has a part in the next, which is said for every draw until then. (To find out takes a look at the disk and
/// a lock: some microseconds, which thousands of draws on many threads must not pay.) What it does not need any more goes here.
pub(super) fn settle(fsr: bool) -> bool {
    let on = fsr && requested() && offered() && unused().is_none();
    TRACKED.store(on, Relaxed);
    if HOLDS.load(Relaxed) {
        if !on && held(&SESSION).has() {
            release();
        }
        held(&SESSION).sweep();
    }
    on
}

/// What the engine told its upscaler of the picture before: it is the same for the next, whose reflections come first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Told {
    /// From its vectors to parts of the picture.
    pub(super) to_uv: [f32; 2],
    pub(super) jittered: bool,
    pub(super) planes: [f32; 2],
    /// That picture had nothing to do with those before it.
    pub(super) reset: bool,
}

static TOLD: Mutex<Option<Told>> = Mutex::new(None);

pub(super) fn tell(told: Told) {
    *held(&TOLD) = Some(told);
}

/// Whether the G-buffer passes are followed for it: asked at every draw.
#[inline]
pub(super) fn tracking() -> bool {
    TRACKED.load(Relaxed)
}

/// For the settings menu: why the row does nothing, or that it is waiting for an input.
pub(crate) fn status() -> String {
    match unused() {
        Some(why) => clancy_native_core::i18n::text(why.key()).to_owned(),
        None if requested() && SKIPPED_LAST.load(Relaxed) => clancy_native_core::i18n::text("status.fsr_ray_regen_waiting").to_owned(),
        None => String::new(),
    }
}

static GIVEN_UP: OnceLock<Unused> = OnceLock::new();
/// There is something of it on the card, or being made.
static HOLDS: AtomicBool = AtomicBool::new(false);
static DENOISED: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static SKIPPED_LAST: AtomicBool = AtomicBool::new(false);

/// The engine's own light stays for this picture.
fn skip(why: &str) {
    SKIPPED_LAST.store(true, Relaxed);
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = held(&SAID);
    if said.len() < 16 && !said.iter().any(|s| s == why) {
        said.push(why.to_owned());
        tracing::info!(why, "FSR Ray Regeneration: a picture keeps the engine's own reflections (said once per reason)");
    }
}

// --- Pure math --------------------------------------------------------------

const KEY_MAX_RADIANCE: u64 = 3;
const KEY_RADIANCE_CLIP_STD_K: u64 = 4;
pub(crate) const HALF_MOST: f32 = 65504.0;

pub(crate) fn camera_position(view: &[[f32; 4]; 4]) -> [f32; 3] {
    let t = view[3];
    std::array::from_fn(|j| -(t[0] * view[j][0] + t[1] * view[j][1] + t[2] * view[j][2]))
}

pub(crate) fn depth_bounds(planes: [f32; 2]) -> [f32; 2] {
    let far = planes[0].abs().max(planes[1].abs());
    if far.is_finite() && far > 0.0 && far < 1.0e7 { [0.0, far * 0.999] } else { [0.0, 1.0e6] }
}

pub(crate) fn vectors_to_uv(vectors_scale: [f32; 2], extent: [u32; 2]) -> [f32; 2] {
    std::array::from_fn(|i| {
        let scale = if vectors_scale[i] == 0.0 || !vectors_scale[i].is_finite() { 1.0 } else { vectors_scale[i] };
        scale / extent[i].max(1) as f32
    })
}

pub(crate) fn radiance_ceiling(default: Option<f32>) -> Option<f32> {
    match default {
        Some(d) if d.is_finite() && d < HALF_MOST => Some(HALF_MOST),
        _ => None,
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

/// So many of the engine's frames may pass from one picture to the next: recorders run a little before or behind.
const GAP: u64 = 2;
/// No car goes as far in a frame (meters); no turn of a camera in play is as wide (the cosine, about 20 degrees); no zoom as quick.
const JUMP: f32 = 5.0;
const TURN: f32 = 0.94;
const ZOOM: f32 = 0.05;

/// Whether the picture before says something of this one: the same camera went on from there.
fn goes_on(before: &View, now: &View) -> bool {
    let way: [f32; 3] = std::array::from_fn(|i| now.eye()[i] - before.eye()[i]);
    let (a, b) = (before.axes(), now.axes());
    let lens = (0..2).all(|i| (now.projection[i][i] / before.projection[i][i] - 1.0).abs() < ZOOM);
    dot(way, way) < JUMP * JUMP && (0..3).all(|i| dot(a[i], b[i]) > TURN) && lens
}

/// How far away the camera before would have seen a point of this one's: `dot(place, xyz) + w`.
fn seen_before(before: &View, now: &View) -> [f32; 4] {
    let back = before.axes()[2];
    let axes = now.axes();
    let way: [f32; 3] = std::array::from_fn(|i| now.eye()[i] - before.eye()[i]);
    [dot(axes[0], back), dot(axes[1], back), dot(axes[2], back), dot(way, back)]
}

/// What the library and our textures take on the card: for each pixel (136 by AMD's own figure for one signal at 1080p, the rest is ours), and besides.
const MEMORY: [u64; 2] = [212, 32 << 20];
/// So much is to be left after that.
const SPARE: u64 = 256 << 20;

fn has_room([used, room]: [u64; 2], size: [u32; 2]) -> bool {
    used + u64::from(size[0]) * u64::from(size[1]) * MEMORY[0] + MEMORY[1] + SPARE <= room
}

// --- Our two programs --------------------------------------------------------

const PREP_DXIL: &[u8] = include_bytes!("../../shaders/rayregen_prep.dxil");
const PUT_DXIL: &[u8] = include_bytes!("../../shaders/rayregen_put.dxil");
const PREP_WORDS: usize = 20;

struct Passes {
    prep: Pass,
    put: Pass,
}

impl Passes {
    fn make(device: &ID3D12Device) -> Result<Passes, String> {
        Ok(Passes { prep: Pass::with_buffers(device, PREP_DXIL, PREP_WORDS as u32, 10, 5, [1, 0])?, put: Pass::with_buffers(device, PUT_DXIL, 4, 2, 1, [1, 0])? })
    }
}

// --- Denoiser context & textures --------------------------------------------

struct Denoiser {
    api: &'static Library,
    context: Mutex<*mut c_void>,
    max: [u32; 2],
}

// SAFETY: the context is used under its lock only.
unsafe impl Send for Denoiser {}
// SAFETY: as above.
unsafe impl Sync for Denoiser {}

impl Drop for Denoiser {
    fn drop(&mut self) {
        let ctx = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        if !ctx.is_null() {
            // SAFETY: a context the library made; no list that uses it is still running.
            unsafe { (self.api.destroy)(ctx, std::ptr::null()) };
        }
    }
}

impl Denoiser {
    fn make(api: &'static Library, device: &ID3D12Device, max: [u32; 2]) -> Result<Denoiser, String> {
        let mut backend = Backend { header: alone(BACKEND), device: device.as_raw() };
        let mut desc = CreateDenoiser {
            header: Header { kind: CREATE_DENOISER, next: &mut backend.header },
            version: VERSION,
            max_render: max,
            signal_flags: SIGNAL_INDIRECT_SPECULAR,
            checkerboard_flags: 0,
            flags: 0,
        };
        let mut context = std::ptr::null_mut();
        // SAFETY: the library's create with a chain of live descriptions.
        let code = unsafe { (api.create)(&mut context, &mut desc.header, std::ptr::null()) };
        if code != 0 || context.is_null() {
            return Err(format!("AMD's library refused the context (code {code})"));
        }
        let made = Denoiser { api, context: Mutex::new(context), max };
        made.settle(device);
        Ok(made)
    }

    fn default_of(&self, ctx: &mut *mut c_void, key: u64) -> Option<f32> {
        let mut value = 0f32;
        let mut q = DefaultKeyValue {
            header: alone(QUERY_DENOISER_DEFAULT_KEYVALUE),
            key,
            count: 1,
            data: (&raw mut value).cast(),
        };
        // SAFETY: the library's query on its context, writing one float.
        (unsafe { (self.api.query)(ctx, &mut q.header) } == 0).then_some(value)
    }

    fn settle(&self, device: &ID3D12Device) {
        let mut ctx = self.context.lock().unwrap_or_else(|e| e.into_inner());
        let mut usage = [0u64; 2];
        let mut q = GpuMemory {
            header: alone(QUERY_DENOISER_GPU_MEMORY),
            device: device.as_raw(),
            max_render: self.max,
            signal_flags: SIGNAL_INDIRECT_SPECULAR,
            checkerboard_flags: 0,
            flags: 0,
            usage: &mut usage,
        };
        // SAFETY: the library's query on its context, writing two numbers.
        let memory = (unsafe { (self.api.query)(&mut *ctx, &mut q.header) } == 0).then_some(usage);
        let max_radiance = self.default_of(&mut ctx, KEY_MAX_RADIANCE);
        let clip_k = self.default_of(&mut ctx, KEY_RADIANCE_CLIP_STD_K);
        let lifted = radiance_ceiling(max_radiance).filter(|&ceiling| {
            let c = ConfigureKeyValue {
                header: alone(CONFIGURE_DENOISER_KEYVALUE),
                key: KEY_MAX_RADIANCE,
                count: 1,
                data: (&raw const ceiling).cast(),
            };
            // SAFETY: the library's configure on its context, reading one float.
            unsafe { (self.api.configure)(&mut *ctx, &c.header) == 0 }
        });
        let versions = fsr::versions_of(device, CREATE_DENOISER);
        tracing::info!(
            size = format_args!("{}x{}", self.max[0], self.max[1]),
            versions = %versions.join(", "),
            context_mb = memory.map(|u| (u[0] >> 20) as i64).unwrap_or(-1),
            aliasable_mb = memory.map(|u| (u[1] >> 20) as i64).unwrap_or(-1),
            max_radiance = ?max_radiance,
            radiance_clip_std_k = ?clip_k,
            max_radiance_given = ?lifted,
            "FSR Ray Regeneration: context made (traced reflections, in the place of the engine's own filters)"
        );
    }
}

#[derive(Clone)]
struct Textures {
    size: [u32; 2],
    /// This picture's and the one's before, in turns.
    depth: [ID3D12Resource; 2],
    motion: ID3D12Resource,
    normals: ID3D12Resource,
    specular: ID3D12Resource,
    light: ID3D12Resource,
    output: ID3D12Resource,
}

impl Textures {
    fn make(device: &ID3D12Device, size: [u32; 2]) -> Result<Textures, String> {
        let half = || texture(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT);
        Ok(Textures {
            size,
            depth: [texture(device, size, DXGI_FORMAT_R32_FLOAT)?, texture(device, size, DXGI_FORMAT_R32_FLOAT)?],
            motion: half()?,
            normals: half()?,
            specular: half()?,
            light: half()?,
            output: half()?,
        })
    }
}

/// The last picture the library made.
#[derive(Clone, Copy)]
struct Last {
    frame: u64,
    view: View,
}

struct Session {
    denoiser: Option<Arc<Denoiser>>,
    textures: Option<Textures>,
    passes: Option<Passes>,
    /// A thread makes a context.
    making: bool,
    left: Vec<(Instant, Option<Arc<Denoiser>>, Option<Textures>, Vec<ID3D12Resource>)>,
    turn: usize,
    frame_index: u32,
    last: Option<Last>,
}

static SESSION: Mutex<Session> =
    Mutex::new(Session { denoiser: None, textures: None, passes: None, making: false, left: Vec::new(), turn: 0, frame_index: 0, last: None });

impl Session {
    fn has(&self) -> bool {
        self.denoiser.is_some() || self.textures.is_some()
    }

    /// What there is goes once the card is through with it.
    fn leave(&mut self) {
        if self.has() {
            self.left.push((Instant::now(), self.denoiser.take(), self.textures.take(), rr::take_surfaces()));
        }
        self.last = None;
    }

    fn sweep(&mut self) {
        self.left.retain(|(since, ..)| super::hooks::may_need(*since));
        HOLDS.store(self.making || self.has() || !self.left.is_empty(), Relaxed);
    }

    /// Whether the library is ready for pictures of this size. If not, a thread sees to it: that takes too long for a frame.
    fn ready(&mut self, api: &'static Library, device: &ID3D12Device, size: [u32; 2]) -> Result<(), Halt> {
        if self.making {
            return Err(Halt::Skip("the library is being made ready".into()));
        }
        if self.denoiser.as_ref().is_some_and(|d| d.max == size) && self.textures.as_ref().is_some_and(|t| t.size == size) {
            return Ok(());
        }
        self.leave();
        if super::card::memory_used().is_some_and(|there| !has_room(there, size)) {
            return Err(Halt::Off(Unused::Memory, "the card has too little memory left for it".into()));
        }
        HOLDS.store(true, Relaxed);
        self.making = true;
        let device = device.clone();
        let make = move || {
            let made = Denoiser::make(api, &device, size).and_then(|d| Ok((d, Textures::make(&device, size)?, Passes::make(&device)?)));
            let mut session = held(&SESSION);
            session.making = false;
            match made {
                // (Switched off meanwhile: nothing ever used it.)
                Ok(_) if !requested() || GIVEN_UP.get().is_some() => {}
                Ok((denoiser, textures, passes)) => {
                    (session.denoiser, session.textures) = (Some(Arc::new(denoiser)), Some(textures));
                    // (Those there are fit any size, and lists on their way may still use them.)
                    session.passes.get_or_insert(passes);
                    session.last = None;
                }
                Err(why) => give_up(&mut session, Unused::Refused, &why),
            }
        };
        if let Err(why) = std::thread::Builder::new().name("ray regeneration".into()).spawn(make) {
            self.making = false;
            return Err(Halt::Off(Unused::Refused, format!("no thread for it: {why}")));
        }
        Err(Halt::Skip("the library is being made ready".into()))
    }
}

/// Why a picture goes without it.
#[derive(Debug)]
enum Halt {
    /// This one.
    Skip(String),
    /// And all others of this run.
    Off(Unused, String),
}

impl From<&str> for Halt {
    fn from(why: &str) -> Halt {
        Halt::Skip(why.to_owned())
    }
}

// --- In the engine's frame ---------------------------------------------------

/// The engine's three steps behind its traced reflections: among neighbours, among pictures, and the mending where there was no picture before.
const FILTERED: u64 = 0x6338_1c32_50b2_87fa;
const RESOLVED: u64 = 0x7188_3e40_620a_567a;
const MENDED: u64 = 0x6fad_2980_c277_4c90;
/// A resolve for other settings, whose further steps nobody has seen.
const OTHERS: [u64; 2] = [0x0ffd_3b91_1e35_e7d0, 0x6547_aeee_f562_cc81];

/// In the tables of the first: how far the rays went, whose they are, their light.
const FAR: u32 = 2;
const WHOSE: u32 = 4;
const SAMPLES: u32 = 8;
/// In those of the second: what surfaces take of it (the stencil), the camera, what it writes.
const TAKES: u32 = 7;
const CAMERA: u32 = 19;
const LIT: u32 = 18;
/// In those of the last.
const MENDS: [u32; 2] = [3, 5];
/// In the table every program can read: by what light is scaled, how things moved, depth.
const SCALES: u32 = 22;
const VECTORS: u32 = 66;
const DEPTH: u32 = 94;

/// What the first step names.
struct Samples {
    frame: u64,
    depth: u32,
    far: Weak<Tex>,
    whose: Weak<Tex>,
    samples: Weak<Tex>,
}

/// What the second does.
struct Resolved {
    frame: u64,
    view: View,
    depth: Weak<Tex>,
    vectors: Weak<Tex>,
    takes: Weak<Tex>,
    lit: Weak<Tex>,
    /// The title's address of the scales.
    scales: u64,
}

static SAMPLED: Mutex<Option<Samples>> = Mutex::new(None);
static RESOLVES: Mutex<Option<Resolved>> = Mutex::new(None);

/// By what the engine multiplies its samples: where that is on the card, or as a number.
#[derive(Clone, Copy)]
enum Scale {
    At(u64),
    Is(f32),
}

impl Scale {
    fn words(self) -> ([u32; 2], u64) {
        match self {
            Scale::At(address) => ([0, 0], address),
            Scale::Is(scale) => ([1, scale.to_bits()], 0),
        }
    }
}

/// The engine's textures for one picture, all at home.
struct Engine<'a> {
    depth: &'a Arc<Tex>,
    vectors: &'a Arc<Tex>,
    takes: &'a Arc<Tex>,
    far: &'a Arc<Tex>,
    whose: &'a Arc<Tex>,
    samples: &'a Arc<Tex>,
    lit: &'a Arc<Tex>,
}

fn size(tex: &Tex) -> [u32; 2] {
    [tex.title.width as u32, tex.title.height]
}

impl Engine<'_> {
    fn all(&self) -> [&Arc<Tex>; 7] {
        [self.depth, self.vectors, self.takes, self.far, self.whose, self.samples, self.lit]
    }

    /// Whether the rays are one for each pixel; an error if the textures do not belong together.
    fn fits(&self) -> Result<bool, String> {
        let of = size(self.lit);
        if [self.depth, self.vectors, self.takes].iter().any(|t| size(t) != of) {
            return Err(format!("the engine writes {of:?}, with depth of {:?}, vectors of {:?} and surfaces of {:?}", size(self.depth), size(self.vectors), size(self.takes)));
        }
        let grid = size(self.samples);
        let whole = grid == of;
        if !(whole || grid == of.map(|s| s.div_ceil(2))) || size(self.far) != grid || size(self.whose) != grid {
            return Err(format!("rays of {grid:?}, {:?} and {:?} for a picture of {of:?}", size(self.far), size(self.whose)));
        }
        let number = |t: &Tex| t.view_format(42, false, 0) == Some(42);
        let fits = number(self.lit) && self.lit.view_format(42, true, 0) == Some(42) && number(self.whose) && self.takes.view_format(22, false, 1) == Some(22);
        if fits { Ok(whole) } else { Err("the engine's textures are of other formats".into()) }
    }

    fn seen(tex: &Tex) -> Result<(&ID3D12Resource, DXGI_FORMAT), String> {
        Ok((&tex.resource, DXGI_FORMAT(tex.view_format(0, false, 0).ok_or("a texture cannot be read")? as i32)))
    }
}

/// What the first program is told.
#[allow(clippy::too_many_arguments)]
fn prep_words(size: [u32; 2], view: &View, before: Option<&View>, told: &Told, whole: bool, scale: Scale) -> [u32; PREP_WORDS] {
    let p = &view.projection;
    let [near, wide, high] = view.reach();
    let jitter = view.pixels(size);
    let past = before.map_or(jitter, |b| b.pixels(size));
    let seen = before.map_or([0.0; 4], |b| seen_before(b, view));
    let ([known, scale], _) = scale.words();
    let mut words = [0; PREP_WORDS];
    words[..2].copy_from_slice(&size);
    let numbers = [told.to_uv[0], told.to_uv[1], wide, high, near, p[2][2], jitter[0], jitter[1], past[0], past[1], seen[0], seen[1], seen[2], seen[3]];
    words[2..16].copy_from_slice(&numbers.map(f32::to_bits));
    words[16] = u32::from(before.is_some()) | u32::from(whole) << 1 | u32::from(told.jittered) << 2;
    (words[17], words[18]) = (known, scale);
    words
}

/// Records what makes the library's inputs; `guides`: what surfaces mirror of each colour, and how they face.
#[allow(clippy::too_many_arguments)]
fn prepare(device: &ID3D12Device, list: &ID3D12GraphicsCommandList7, pass: &mut Pass, e: &Engine, guides: [&ID3D12Resource; 2], t: &Textures, turned: usize, words: &[u32; PREP_WORDS], scales: u64) -> Result<(), String> {
    const HALF: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let (now, before) = (&t.depth[turned], &t.depth[1 - turned]);
    let reads = [
        Some(Engine::seen(e.depth)?),
        Some(Engine::seen(e.vectors)?),
        Some((&e.takes.resource, DXGI_FORMAT_X32_TYPELESS_G8X24_UINT)),
        Some((guides[1], HALF)),
        Some((guides[0], HALF)),
        Some(Engine::seen(e.samples)?),
        Some(Engine::seen(e.far)?),
        Some((&e.whose.resource, DXGI_FORMAT_R32_UINT)),
        Some((&e.lit.resource, DXGI_FORMAT_R32_UINT)),
        Some((before, DXGI_FORMAT_R32_FLOAT)),
    ];
    let writes = [(now, DXGI_FORMAT_R32_FLOAT), (&t.motion, HALF), (&t.normals, HALF), (&t.specular, HALF), (&t.light, HALF)];
    // (The engine's are turned once each, should two of them be one.)
    let mut engine = e.all();
    engine.sort_by_key(|t| t.id);
    let engine: Vec<_> = engine.iter().enumerate().filter(|(i, t)| *i == 0 || engine[i - 1].id != t.id).map(|(_, t)| &t.resource).collect();
    let read = || engine.iter().copied().chain(guides).chain([before]);
    read().for_each(|t| turn(list, t, Is::Home, Is::Read));
    writes.iter().for_each(|(t, _)| turn(list, t, Is::Home, Is::Written));
    pass.run_with(device, list, words, &reads, &writes, &[scales], t.size.map(|s| s.div_ceil(8)));
    writes.iter().for_each(|(t, _)| turn(list, t, Is::Written, Is::Home));
    read().for_each(|t| turn(list, t, Is::Read, Is::Home));
    Ok(())
}

/// Records what writes the library's light where the engine has its own.
fn put(device: &ID3D12Device, list: &ID3D12GraphicsCommandList7, pass: &mut Pass, e: &Engine, t: &Textures, scale: Scale) {
    let ([known, number], scales) = scale.words();
    let reads = [&t.output, &e.takes.resource];
    reads.iter().for_each(|t| turn(list, t, Is::Home, Is::Read));
    turn(list, &e.lit.resource, Is::Home, Is::Written);
    let words = [t.size[0], t.size[1], known, number];
    let seen = [Some((reads[0], DXGI_FORMAT_R16G16B16A16_FLOAT)), Some((reads[1], DXGI_FORMAT_X32_TYPELESS_G8X24_UINT))];
    pass.run_with(device, list, &words, &seen, &[(&e.lit.resource, DXGI_FORMAT_R32_UINT)], &[scales], t.size.map(|s| s.div_ceil(8)));
    turn(list, &e.lit.resource, Is::Written, Is::Home);
    reads.iter().for_each(|t| turn(list, t, Is::Read, Is::Home));
}

/// Records the library's part; its answer if it is not 0.
fn regenerate(list: &ID3D12GraphicsCommandList7, denoiser: &Denoiser, t: &Textures, turned: usize, view: &View, before: Option<&View>, planes: [f32; 2], frame_index: u32) -> Result<(), u32> {
    let inputs = [&t.depth[turned], &t.motion, &t.normals, &t.specular, &t.light];
    inputs.iter().for_each(|t| turn(list, t, Is::Home, Is::Read));
    turn(list, &t.output, Is::Home, Is::Written);
    let [depth, motion, normals, specular, light] = inputs.map(|t| fsr::resource(t, READ));
    let world = view.of_world();
    let eye = camera_position(&world);
    let mut signal = DispatchSignal {
        header: alone(DISPATCH_DENOISER_INDIRECT_SPECULAR),
        signal: Signal { input: light, output: fsr::resource(&t.output, WRITTEN), checkerboard_origin: 0 },
    };
    let desc = DispatchDenoiser {
        header: Header { kind: DISPATCH_DENOISER, next: &mut signal.header },
        command_list: list.as_raw(),
        linear_depth: depth,
        motion_vectors: motion,
        normals,
        specular_albedo: specular,
        // (Wanted for diffuse signals alone.)
        diffuse_albedo: NONE,
        motion_vector_scale: [1.0; 3],
        jitter: view.pixels(t.size),
        camera_delta: before.map_or([0.0; 3], |b| std::array::from_fn(|k| b.eye()[k] - eye[k])),
        view: world,
        projection: view.projection,
        depth_bounds: depth_bounds(planes),
        render: t.size,
        frame_index,
        flags: DISPATCH_NON_ENCODED_ALBEDO | if before.is_none() { DISPATCH_RESET } else { 0 },
    };
    let code = {
        let mut context = denoiser.context.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the library's context, an open list and live textures in the states they are said to be in.
        unsafe { (denoiser.api.dispatch)(&mut *context, &desc.header) }
    };
    inputs.iter().for_each(|t| turn(list, t, Is::Read, Is::Home));
    turn(list, &t.output, Is::Written, Is::Home);
    if code == 0 { Ok(()) } else { Err(code) }
}

impl Recorder {
    /// Behind a dispatch, while it is wanted ([`tracking`]): what the engine's steps say of its reflections is kept, and behind the last of them the
    /// library makes them.
    ///
    /// # Safety
    /// As [`Recorder::dispatch`], right behind it, with nothing more to come into its list: that may end here.
    pub(super) unsafe fn regenerate(&mut self, pipe: Pipe) {
        let Some(program) = self.hashes()[0] else { return };
        // SAFETY: the caller's.
        let done = unsafe {
            match program {
                FILTERED => self.sampled(pipe).ok_or("what the engine's first filter reads is not found".into()),
                RESOLVED => self.resolved(pipe).ok_or("what the engine's second filter reads is not found".into()),
                MENDED => self.regenerated(pipe),
                _ if OTHERS.contains(&program) => Err("the engine filters its reflections another way with these settings".into()),
                _ => return,
            }
        };
        match done {
            Ok(()) => {}
            Err(Halt::Skip(why)) => skip(&why),
            Err(Halt::Off(what, why)) => give_up(&mut held(&SESSION), what, &why),
        }
    }

    /// A texture that an entry shows.
    ///
    /// # Safety
    /// As [`Recorder::says`].
    unsafe fn shown(&mut self, pipe: Pipe, slot: u8, entry: u32, written: bool) -> Option<Arc<Tex>> {
        // SAFETY: the caller's.
        match unsafe { self.says(pipe, slot, entry) }? {
            Says::Shader { resource, .. } if !written => self.shared().textures.get(resource.object),
            Says::Unordered { resource, .. } if written => self.shared().textures.get(resource.object),
            _ => None,
        }
    }

    unsafe fn sampled(&mut self, pipe: Pipe) -> Option<()> {
        *held(&SAMPLED) = None;
        // SAFETY: the caller's.
        let [far, whose, samples, depth] = unsafe {
            [self.shown(pipe, 1, FAR, false)?, self.shown(pipe, 1, WHOSE, false)?, self.shown(pipe, 1, SAMPLES, false)?, self.shown(pipe, 0, DEPTH, false)?]
        };
        let frame = self.shared().space.frames();
        *held(&SAMPLED) = Some(Samples { frame, depth: depth.id, far: Arc::downgrade(&far), whose: Arc::downgrade(&whose), samples: Arc::downgrade(&samples) });
        Some(())
    }

    unsafe fn resolved(&mut self, pipe: Pipe) -> Option<()> {
        *held(&RESOLVES) = None;
        // SAFETY: the caller's, all the way down.
        unsafe {
            let [depth, vectors, takes, lit] = [
                self.shown(pipe, 0, DEPTH, false)?,
                self.shown(pipe, 0, VECTORS, false)?,
                self.shown(pipe, 1, TAKES, false)?,
                self.shown(pipe, 1, LIT, true)?,
            ];
            let Says::Constant { address, size } = self.says(pipe, 1, CAMERA)? else { return None };
            let r = self.shared();
            let mut constants = [0u8; VIEW];
            if (size as usize) < VIEW || !r.space.read(r.space.title_address(address), constants.as_mut_ptr(), VIEW as u64) {
                return None;
            }
            let view = View::of(&constants)?;
            let (scales, _) = self.bytes_said(pipe, 0, SCALES).filter(|(_, bytes)| *bytes >= 8)?;
            let frame = r.space.frames();
            let [depth, vectors, takes, lit] = [depth, vectors, takes, lit].map(|t| Arc::downgrade(&t));
            *held(&RESOLVES) = Some(Resolved { frame, view, depth, vectors, takes, lit, scales });
        }
        Some(())
    }

    unsafe fn regenerated(&mut self, pipe: Pipe) -> Result<(), Halt> {
        let r = self.shared();
        let now = r.space.frames();
        let same = |frame: u64| now.abs_diff(frame) <= 1;
        // (Taken: each counts for one picture.)
        let resolved = held(&RESOLVES).take().filter(|s| same(s.frame)).ok_or("the engine's second filter did not come before its last")?;
        let sampled = held(&SAMPLED).take().filter(|s| same(s.frame)).ok_or("the engine's first filter did not come before its last")?;
        let told = (*held(&TOLD)).ok_or("the engine has not told its upscaler anything yet")?;
        let gone = || Halt::from("a texture of the engine's is gone");
        let [depth, vectors, takes, lit] = [&resolved.depth, &resolved.vectors, &resolved.takes, &resolved.lit].map(Weak::upgrade);
        let [far, whose, samples] = [&sampled.far, &sampled.whose, &sampled.samples].map(Weak::upgrade);
        let (depth, vectors, takes, lit) = (depth.ok_or_else(gone)?, vectors.ok_or_else(gone)?, takes.ok_or_else(gone)?, lit.ok_or_else(gone)?);
        let (far, whose, samples) = (far.ok_or_else(gone)?, whose.ok_or_else(gone)?, samples.ok_or_else(gone)?);
        // The three steps are for one picture.
        // SAFETY: the caller's.
        let [mends, into] = unsafe { [self.shown(pipe, 1, MENDS[0], false), self.shown(pipe, 1, MENDS[1], true)] };
        if sampled.depth != depth.id || mends.is_none_or(|t| t.id != takes.id) || into.is_none_or(|t| t.id != lit.id) {
            return Err("the engine's filters are for different pictures".into());
        }
        let e = Engine { depth: &depth, vectors: &vectors, takes: &takes, far: &far, whose: &whose, samples: &samples, lit: &lit };
        let whole = e.fits().map_err(Halt::Skip)?;
        let of = size(&lit);
        let surfaces = rr::surfaces_of(&depth, now).ok_or("the engine's surfaces are not found")?;
        // By what light is scaled: the card writes it, so it is read there if memory of the card's shows it.
        let scales = resolved.scales;
        let at = if scales % 4 == 0 && r.space.backed(scales, 8) { r.space.va(scales) } else { 0 };
        let scale = if at != 0 {
            Scale::At(at)
        } else {
            let mut two = [0u8; 8];
            // SAFETY: room for as many bytes.
            if !unsafe { r.space.read(scales, two.as_mut_ptr(), 8) } {
                return Err("by what the engine scales light is not found".into());
            }
            let [a, b] = [0, 4].map(|n| f32::from_le_bytes([two[n], two[n + 1], two[n + 2], two[n + 3]]));
            Scale::Is(a * b)
        };
        let api = fsr::loader().ok_or("AMD's runtime is not loaded")?;

        let mut session = held(&SESSION);
        session.ready(api, &r.device, of)?;
        let session = &mut *session;
        let (Some(denoiser), Some(textures), Some(passes)) = (session.denoiser.clone(), session.textures.clone(), &mut session.passes) else {
            return Err("the library is not ready".into());
        };
        let view = resolved.view;
        let before = session.last.filter(|l| !told.reset && now.abs_diff(l.frame) <= GAP && goes_on(&l.view, &view)).map(|l| l.view);
        let turned = session.turn;
        let words = prep_words(of, &view, before.as_ref(), &told, whole, scale);
        let mut done = Err(Halt::from("there is no list"));
        let mut all: Vec<_> = e.all().into_iter().chain(&surfaces).cloned().collect();
        all.sort_by_key(|t| t.id);
        all.dedup_by_key(|t| t.id);
        // SAFETY: the caller's.
        unsafe {
            self.aside(&all, |list| {
                let off = |why: String| Halt::Off(Unused::Refused, why);
                clock::part("FSR Ray Regeneration");
                super::rays::barrier(list);
                done = (|| {
                    let [_, specular, normals] = rr::unpack_surfaces(&r.device, list, &surfaces, &depth, &view, of).map_err(off)?;
                    prepare(&r.device, list, &mut passes.prep, &e, [&specular, &normals], &textures, turned, &words, scale.words().1).map_err(off)?;
                    regenerate(list, &denoiser, &textures, turned, &view, before.as_ref(), told.planes, session.frame_index)
                        .map_err(|code| off(format!("AMD's library did not take a picture (code {code})")))?;
                    put(&r.device, list, &mut passes.put, &e, &textures, scale);
                    Ok(())
                })();
            });
        }
        if let Err(why) = done {
            session.last = None;
            return Err(why);
        }
        // (A number missing would make the library forget all it has.)
        session.frame_index = session.frame_index.wrapping_add(1);
        session.turn = 1 - turned;
        session.last = Some(Last { frame: now, view });
        SKIPPED_LAST.store(false, Relaxed);
        if before.is_none() {
            RESETS.fetch_add(1, Relaxed);
        }
        let made = DENOISED.fetch_add(1, Relaxed) + 1;
        // (Again after a while: how often it began anew says whether it is given pictures that follow each other.)
        if made == 1 || made == 1000 {
            tracing::info!(
                pictures = made,
                began_anew = RESETS.load(Relaxed),
                size = format_args!("{}x{}", of[0], of[1]),
                rays = if whole { "one for each pixel" } else { "one for four pixels" },
                scale = match scale {
                    Scale::At(_) => "on the card",
                    Scale::Is(_) => "a number",
                },
                "FSR Ray Regeneration: it makes the engine's traced reflections"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "rayregen_tests.rs"]
mod tests;
