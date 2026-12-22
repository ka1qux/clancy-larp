//! Reflex (NVIDIA's low latency mode): the driver holds the title's update
//! thread at the start of a game tick until the card can take the frame that
//! tick makes, so the frame's input is read as late as it can be and no
//! frame waits in the queue behind another.
//!
//! The driver needs two things from an application: a call in which it may
//! sleep, just before a frame's simulation reads its input, and markers that
//! say where a frame's simulation, its submission and its present begin and
//! end, each with the frame's number. The title has neither (a console has
//! no such driver), so the layer gives both from what it knows of the
//! title's frame:
//!
//! - The sleep and the simulation's markers stand around the title's
//!   in-game tick (`clancy_game::hooks::Hooks::ingame_tick`), on its update
//!   thread: the tick runs the job graph that reads the pads, updates the
//!   game, then waits for the render thread and builds the frame's draws.
//! - The submission begins where the title's submit thread begins a frame
//!   (the origin event, [`crate::frame`]) and ends at its present; the
//!   present's markers stand around the layer's present of it. With frame
//!   generation that is where the frame is handed over: the driver puts the
//!   number on the swap chain's next present, whichever picture that shows.
//!
//! A frame's number is given at its tick and has to stand on its present,
//! which another thread makes a tick or two later. It goes there with the
//! frame, by the three places where the title hands a frame on:
//!
//! - The update thread flips the frame heaps once in the tick, when the
//!   render thread has finished the frame before and before it is let into
//!   this one ([`frame_built`]): the tick's number waits there for the
//!   render thread. A number still waiting from an earlier flip is of a
//!   frame the render thread never began.
//! - The render thread begins a frame by posting its token item to the
//!   submit thread ([`frame_posted`], `Hooks::post_frame_token`): the
//!   number joins a queue in the items' order, or with no number waiting
//!   (a frame no tick built: the loading screen) a new one does.
//! - The submit thread runs that item as the origin event and takes the
//!   queue's oldest number; the present that follows carries it.
//!
//! A tick that builds no frame (a change of the game's state) marks a
//! simulation whose number no present takes.
//!
//! The calls are NVAPI's (`nvapi64.dll`): the driver's own on Windows, and
//! under Proton dxvk-nvapi's, which hands them to vkd3d-proton's low latency
//! device (`VK_NV_low_latency2`). dxvk-nvapi numbers the frames anew in the
//! order it first sees each; vkd3d-proton takes the number 0 as none,
//! expects the presents' numbers to rise, and gives each submission the
//! lowest number of a simulation start above the last present's end. Numbers
//! from one counter, first marked at their ticks and presented in the ticks'
//! order, meet all of it; where frames of ticks and frames of none mix (into
//! and out of the loading screen) a present can come out of order, and
//! vkd3d-proton then leaves it without a number.
//!
//! While Intel's XeSS frame generation presents, its latency library (XeLL) needs the same things, the
//! same way, on any card: a wait before the input is read and the same six markers, by the number the
//! frame is presented under. It is given them here in the driver's place ([`To::Xell`],
//! `crate::xefg`), and Reflex is off: only one of the two may hold the title.
//!
//! The mode is asked for ([`set`]: off, on, or on with boost, which also
//! holds the card at its highest clock whatever the load) by the layer's
//! settings, at the start and from its menu while the title runs. What is
//! asked for is given to the driver by the title's thread that next comes
//! to a tick, an origin event or a present, so NVAPI is first called where
//! the host device is sure to be there, and is not loaded at all while the
//! mode stays off.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::{AcqRel, Relaxed, Release}};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use windows::core::Interface;

/// NVAPI's functions, by their numbers for `nvapi_QueryInterface`.
const INITIALIZE: u32 = 0x0150_E828;
const SET_SLEEP_MODE: u32 = 0xAC1C_A9E0;
const SLEEP: u32 = 0x852C_D1D2;
const SET_LATENCY_MARKER: u32 = 0xD998_4C05;

/// `NV_SET_SLEEP_MODE_PARAMS_V1`.
#[repr(C)]
struct SleepMode {
    version: u32,
    low_latency: u8,
    boost: u8,
    /// The shortest frame the driver's sleep allows, 0 for no limit.
    minimum_interval_us: u32,
    use_markers: u8,
    use_min_queue_time: u8,
    reserved: [u8; 30],
}

/// `NV_LATENCY_MARKER_PARAMS_V1`.
#[repr(C)]
struct Marker {
    version: u32,
    frame: u64,
    kind: u32,
    reserved0: u64,
    reserved: [u8; 56],
}

const _: () = assert!(size_of::<SleepMode>() == 44 && size_of::<Marker>() == 88);

/// A structure's version word: its size, and version 1 above it.
const fn version<T>() -> u32 {
    size_of::<T>() as u32 | 1 << 16
}

/// `NV_LATENCY_MARKER_TYPE`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
enum Kind {
    SimulationStart = 0,
    SimulationEnd = 1,
    SubmitStart = 2,
    SubmitEnd = 3,
    PresentStart = 4,
    PresentEnd = 5,
    PcLatencyPing = 8,
}

struct Api {
    /// Through Streamline (`crate::slfg`, whose frame generation needs its
    /// Reflex): the NVAPI fields are not used.
    streamline: bool,
    /// The host device (it lives as long as the process), as NVAPI takes it.
    device: usize,
    set_sleep_mode: unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32,
    sleep: unsafe extern "C" fn(*mut c_void) -> i32,
    marker: unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32,
}

/// What the driver's low latency mode is asked to be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Mode {
    Off = 0,
    On = 1,
    /// On, and the card held at its highest clock.
    Boost = 2,
}

/// NVAPI's calls, or why there are none; looked for when the mode is first
/// asked to be on.
static API: OnceLock<Result<Api, String>> = OnceLock::new();
/// The mode asked for, the one last given to the driver (`NONE` before the
/// first), and whether the driver has the mode on.
static WANTED: AtomicU8 = AtomicU8::new(Mode::On as u8);
static GIVEN: AtomicU8 = AtomicU8::new(NONE);
static ACTIVE: AtomicBool = AtomicBool::new(false);
const NONE: u8 = u8::MAX;

/// Asks for `mode`, from any thread at any time.
pub fn set(mode: Mode) {
    WANTED.store(mode as u8, Relaxed);
}

/// For the settings menu: how the mode stands now.
pub fn status() -> String {
    if crate::xefg::carries() {
        return clancy_core::i18n::text("status.reflex_xell").to_owned();
    }
    let wanted = wanted_now();
    if GIVEN.load(Relaxed) != wanted {
        return clancy_core::i18n::text("status.reflex_next_frame").to_owned();
    }
    match API.get() {
        Some(Err(why)) if wanted != Mode::Off as u8 => clancy_core::i18n::format("status.not_there", &[why]),
        _ if wanted != Mode::Off as u8 && !ACTIVE.load(Relaxed) => {
            clancy_core::i18n::text("status.reflex_refused").to_owned()
        }
        _ => String::new(),
    }
}

/// Consecutive pre-tick sleeps longer than `SLEEP_GUARD_LONG_US` trip the
/// session sleep guard after `SLEEP_GUARD_LIMIT` ticks.
const SLEEP_GUARD_LONG_US: u64 = 250_000;
const SLEEP_GUARD_LIMIT: u32 = 3;
static LONG_SLEEP_STREAK: AtomicU32 = AtomicU32::new(0);
static SLEEP_GUARD_TRIPPED: AtomicBool = AtomicBool::new(false);

/// What a row of long sleeps before the game tick does (`CLANCY_REFLEX_SLEEP_GUARD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuardMode {
    /// Unset or on: [`RETRY_LIMIT`] long sleeps in a row and the sleeps alone are given up; the
    /// low latency mode and the markers go on (frame generation keeps the Reflex it needs), and
    /// the sleeps get a new chance when the mode asked for or frame generation changes
    /// ([`SleepGuard`]).
    Retry,
    /// `session`: [`SLEEP_GUARD_LIMIT`] long sleeps in a row turn the low latency mode off for the
    /// rest of the session (but under Streamline frame generation), as before.
    Session,
    /// `0`: no guard.
    Off,
}

/// [`GuardMode`] from the variable's value.
fn parse_guard(value: Option<&std::ffi::OsStr>) -> GuardMode {
    match clancy_core::switch::word_in(
        "CLANCY_REFLEX_SLEEP_GUARD",
        value,
        &["0", "off", "false", "no", "1", "on", "true", "yes", "session"],
    ) {
        Some(w) if ["0", "off", "false", "no"].iter().any(|off| off.eq_ignore_ascii_case(w)) => GuardMode::Off,
        Some("session") => GuardMode::Session,
        _ => GuardMode::Retry,
    }
}

fn guard_mode() -> GuardMode {
    static MODE: OnceLock<GuardMode> = OnceLock::new();
    *MODE.get_or_init(|| parse_guard(std::env::var_os("CLANCY_REFLEX_SLEEP_GUARD").as_deref()))
}

/// [`GuardMode::Retry`]: so many sleeps over [`SLEEP_GUARD_LONG_US`] in a row and the driver is
/// taken to hang the update thread. One alone, or a few with others between them, also comes of a
/// loading screen or of the window being moved.
const RETRY_LIMIT: u32 = 5;

/// [`GuardMode::Retry`]'s state: where the driver's sleep holds the title's update thread for long
/// again and again, the game is better off without it. (A sleep that never returns cannot be
/// helped here: its thread is in the driver.)
#[derive(Debug, Default, PartialEq, Eq)]
struct SleepGuard {
    /// Long sleeps since the last that was not.
    long: u32,
    /// No sleeps any more, until [`Self::chance`] changes.
    given_up: bool,
    /// The mode asked for and whether frame generation is asked for, when the sleeps were last
    /// asked for: a change of either is a new chance (frame generation's pacing sleeps for reasons
    /// of its own).
    chance: Option<(u8, bool)>,
}

impl SleepGuard {
    /// A sleep of `us` microseconds is over: whether it is the one that has the sleeps given up.
    fn slept(&mut self, us: u64) -> bool {
        self.long = if us > SLEEP_GUARD_LONG_US { self.long + 1 } else { 0 };
        let give_up = !self.given_up && self.long >= RETRY_LIMIT;
        self.given_up |= give_up;
        give_up
    }

    /// Whether the driver may sleep now, with the mode asked for and frame generation as `chance`.
    fn may_sleep(&mut self, chance: (u8, bool)) -> bool {
        if self.chance != Some(chance) {
            *self = Self { chance: Some(chance), ..Self::default() };
        }
        !self.given_up
    }
}

fn sleep_guard() -> std::sync::MutexGuard<'static, SleepGuard> {
    static GUARD: Mutex<SleepGuard> = Mutex::new(SleepGuard { long: 0, given_up: false, chance: None });
    GUARD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn sleep_guard_step(streak: u32, us: u64) -> (u32, bool) {
    if us > SLEEP_GUARD_LONG_US {
        let next = streak.saturating_add(1);
        (next, next >= SLEEP_GUARD_LIMIT)
    } else {
        (0, false)
    }
}

fn effective_mode(
    wanted: u8,
    is_nvidia: bool,
    streamline_fg: bool,
    ngx_fg: bool,
    guard_tripped: bool,
) -> u8 {
    if guard_tripped {
        return if is_nvidia && streamline_fg {
            if wanted == Mode::Off as u8 { Mode::On as u8 } else { wanted }
        } else {
            Mode::Off as u8
        };
    }
    if wanted == Mode::Off as u8 && is_nvidia && (streamline_fg || ngx_fg) {
        Mode::On as u8
    } else {
        wanted
    }
}

/// The calls while the mode is on. A change of what is asked for is given
/// to the driver first.
/// The mode asked for; at least on while NVIDIA frame generation (Streamline
/// or direct NGX DLSS-G) generates frames, which needs Reflex.
fn wanted_now() -> u8 {
    if crate::xefg::carries() {
        return Mode::Off as u8;
    }
    let is_nvidia = crate::host::host().is_some_and(|h| h.reports_nvidia());
    let streamline_fg = crate::slfg::live() && crate::dlssfg::asked_count() != 0;
    let ngx_fg = is_nvidia && crate::dlssfg::ngx_fg_active();
    let guard_tripped = SLEEP_GUARD_TRIPPED.load(Relaxed);
    effective_mode(WANTED.load(Relaxed), is_nvidia, streamline_fg, ngx_fg, guard_tripped)
}

/// What is given the wait and the markers.
#[derive(Clone, Copy)]
enum To {
    Driver(&'static Api),
    /// Intel's XeLL (`crate::xefg`), or its count of the time to the present alone.
    Xell,
}

fn to() -> Option<To> {
    if !crate::xefg::carries() {
        return api().map(To::Driver);
    }
    // On from before Intel's swap chain was made: off now.
    if ACTIVE.load(Relaxed) {
        give(Mode::Off as u8);
    }
    Some(To::Xell)
}

/// `frame` begins with no tick of its own, or with one from before XeLL was there: XeLL has its wait and an empty
/// simulation all the same, or it would not know the number.
fn begin_late(to: To, frame: u64) {
    if matches!(to, To::Xell) && !crate::xefg::has_begun(frame) {
        crate::xefg::sleep_before(frame);
        crate::xefg::begins(frame, false);
        mark(to, frame, Kind::SimulationStart);
        mark(to, frame, Kind::SimulationEnd);
    }
}

fn api() -> Option<&'static Api> {
    let wanted = wanted_now();
    if GIVEN.load(Relaxed) != wanted {
        give(wanted);
    }
    if ACTIVE.load(Relaxed) { API.get()?.as_ref().ok() } else { None }
}

/// Gives the mode asked for to the driver: one thread at a time.
#[cold]
fn give(wanted: u8) {
    static GIVING: Mutex<()> = Mutex::new(());
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if GIVEN.load(Relaxed) == wanted {
        return;
    }
    let on = wanted != Mode::Off as u8;
    // Off with NVAPI never loaded: nothing to tell the driver.
    let api = if on { Some(API.get_or_init(load)) } else { API.get() };
    let active = match api {
        None => false,
        Some(Err(why)) => {
            if on {
                tracing::info!("Reflex: not available: {why}");
            }
            false
        }
        Some(Ok(api)) => {
            let boost = wanted == Mode::Boost as u8;
            let mut mode = SleepMode {
                version: version::<SleepMode>(),
                low_latency: u8::from(on),
                boost: u8::from(boost),
                minimum_interval_us: 0,
                use_markers: 1,
                use_min_queue_time: 0,
                reserved: [0; 30],
            };
            // SAFETY: the host device and a structure of the version it
            // names. The mode is the device's: a swap chain made later
            // takes it.
            let status = if api.streamline {
                crate::slfg::reflex_set(u32::from(on) + u32::from(boost))
            } else {
                unsafe { (api.set_sleep_mode)(api.device as *mut c_void, &mut mode) }
            };
            if status != 0 {
                tracing::warn!(status, "Reflex: NvAPI_D3D_SetSleepMode refused the low latency mode (status -3: the driver has none)");
                false
            } else if on {
                tracing::info!(
                    boost,
                    "Reflex: low latency mode on; the update thread sleeps before each game tick for as long as the driver says"
                );
                true
            } else {
                tracing::info!("Reflex: low latency mode off");
                false
            }
        }
    };
    ACTIVE.store(active, Relaxed);
    GIVEN.store(wanted, Relaxed);
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let host = crate::host::host().ok_or("no host device")?;
    if !host.reports_nvidia() {
        return Err("host adapter is not NVIDIA".into());
    }
    if crate::slfg::reflex_ready() {
        unsafe extern "C" fn unused_mode(_: *mut c_void, _: *mut SleepMode) -> i32 {
            -1
        }
        unsafe extern "C" fn unused_sleep(_: *mut c_void) -> i32 {
            -1
        }
        unsafe extern "C" fn unused_marker(_: *mut c_void, _: *mut Marker) -> i32 {
            -1
        }
        tracing::info!("Reflex: through Streamline (its frame generation needs Streamline's Reflex and PCL markers)");
        return Ok(Api { streamline: true, device: 0, set_sleep_mode: unused_mode, sleep: unused_sleep, marker: unused_marker });
    }
    let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
    // SAFETY: a terminated name.
    let module = unsafe { LoadLibraryW(name.as_ptr()) };
    if module.is_null() {
        return Err("no nvapi64.dll: the card's driver is not NVIDIA's".into());
    }
    // SAFETY: a loaded module and a terminated name.
    let query = unsafe { GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()) }
        .ok_or("nvapi64.dll has no nvapi_QueryInterface")?;
    // SAFETY: NVAPI's one export, which takes a function's number and
    // returns the function or null.
    let query: unsafe extern "C" fn(u32) -> *mut c_void = unsafe { std::mem::transmute(query) };
    let find = |id: u32, name: &str| {
        // SAFETY: as above.
        let f = unsafe { query(id) };
        if f.is_null() { Err(format!("NVAPI has no {name}")) } else { Ok(f) }
    };
    // SAFETY: each is NVAPI's function of that number, with its signature
    // from NVAPI's header.
    let (initialize, set_sleep_mode, sleep, marker) = unsafe {
        (
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(find(INITIALIZE, "NvAPI_Initialize")?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32>(find(
                SET_SLEEP_MODE,
                "NvAPI_D3D_SetSleepMode",
            )?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> i32>(find(SLEEP, "NvAPI_D3D_Sleep")?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32>(find(
                SET_LATENCY_MARKER,
                "NvAPI_D3D_SetLatencyMarker",
            )?),
        )
    };
    // SAFETY: NVAPI's initialisation, which takes nothing.
    let status = unsafe { initialize() };
    if status != 0 {
        return Err(format!("NvAPI_Initialize: status {status}"));
    }
    crate::pclstats::init();
    Ok(Api { streamline: false, device: host.device.as_raw() as usize, set_sleep_mode, sleep, marker })
}

/// The counter the frames' numbers come from (the first is 1).
static LAST: AtomicU64 = AtomicU64::new(0);

fn number() -> u64 {
    LAST.fetch_add(1, Relaxed) + 1
}

/// The frame of the tick being run (only the update thread ticks), and the
/// last one whose heaps flipped.
static TICK: AtomicU64 = AtomicU64::new(0);
static FLIPPED: AtomicU64 = AtomicU64::new(0);

/// The frame the update thread has built and the render thread has not
/// begun, 0 for none.
static BUILT: AtomicU64 = AtomicU64::new(0);

/// A frame's number, and whether a tick gave it.
type Frame = (u64, bool);

/// Frames whose token item the render thread has posted and the submit
/// thread has not run, oldest first, and the frame the submit thread is in.
#[derive(Default)]
struct Submitting {
    posted: VecDeque<Frame>,
    current: Option<Frame>,
}

/// The render thread ends a frame only when the submit thread has made the
/// present before last (one present is in flight), so more posted frames
/// than this are of items that did not come to the origin event.
const POSTED: usize = 4;

fn submitting() -> std::sync::MutexGuard<'static, Submitting> {
    static SUBMITTING: OnceLock<Mutex<Submitting>> = OnceLock::new();
    SUBMITTING.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Since the last line: sleeps, their microseconds and the longest; presents
/// that carried a tick's number and those that carried their own; built
/// frames the render thread did not begin and posted ones the submit thread
/// did not; calls NVAPI refused.
static SLEEPS: AtomicU64 = AtomicU64::new(0);
static SLEPT_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);
static OF_A_TICK: AtomicU64 = AtomicU64::new(0);
static OF_THEIR_OWN: AtomicU64 = AtomicU64::new(0);
static NOT_BEGUN: AtomicU64 = AtomicU64::new(0);
static NOT_RUN: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static PENDING_PING: AtomicBool = AtomicBool::new(false);
static PINGS: AtomicU64 = AtomicU64::new(0);

/// Records an incoming `PC_Latency_Stats_Ping` window message so the next
/// frame attaches [`Kind::PcLatencyPing`] to measure PC latency end-to-end.
pub fn handle_window_message(message: u32) -> bool {
    let ping = crate::pclstats::ping_message();
    if ping != 0 && message == ping {
        PENDING_PING.store(true, Release);
        true
    } else {
        false
    }
}

fn mark(to: To, frame: u64, kind: Kind) {
    let api = match to {
        To::Driver(api) => api,
        To::Xell => return crate::xefg::marker(frame, kind as u32),
    };
    if api.streamline {
        if crate::slfg::pcl_marker(frame, kind as u32) != 0 {
            REFUSED.fetch_add(1, Relaxed);
        }
        return;
    }
    let kind_raw = kind as u32;
    let mut marker = Marker { version: version::<Marker>(), frame, kind: kind_raw, reserved0: 0, reserved: [0; 56] };
    // SAFETY: the host device and a structure of the version it names.
    if unsafe { (api.marker)(api.device as *mut c_void, &mut marker) } != 0 {
        REFUSED.fetch_add(1, Relaxed);
    }
    crate::pclstats::marker(kind_raw, frame);
}

fn parse_sleep_enabled(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether [`tick_begin`] invokes the driver's pre-tick sleep (`CLANCY_REFLEX_SLEEP`,
/// default `1`). Setting `CLANCY_REFLEX_SLEEP=0` keeps Reflex initialized and all
/// Streamline PCL frame markers active (required by DLSS Frame Generation) while
/// allowing one queued frame ahead so copy-queue work can overlap with graphics
/// work instead of waiting behind the pre-tick sleep.
fn sleep_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_sleep_enabled(std::env::var("CLANCY_REFLEX_SLEEP").ok().as_deref());
        if !on {
            tracing::info!(
                "Reflex: pre-tick CPU sleep disabled (CLANCY_REFLEX_SLEEP=0); Streamline Reflex & PCL markers remain active for frame generation"
            );
        }
        on
    })
}

/// The title's update thread is about to run a game tick: the driver's
/// sleep, then the simulation of a new frame begins.
pub fn tick_begin() {
    let Some(to) = to() else { return };
    let frame = number();
    match to {
        To::Driver(api) => driver_sleep(api, frame),
        To::Xell => {
            let _zone = clancy_tracy::zone!("XeLL's wait before the game tick");
            if let Some(us) = crate::xefg::sleep_before(frame) {
                slept(us);
                // Ticks with no present between them (the window in the background, Alt+Tab) are not XeLL's fault.
                let presented = crate::xefg::presented_since_tick();
                if xell_too_long(presented, us) {
                    let back = crate::xefg::untick();
                    tracing::warn!(
                        last_ms = us / 1000,
                        back_after = back,
                        "XeLL: its wait before the game tick was over 250 ms 3 times in a row with frames presented; it waits at the present until that many presents have come"
                    );
                }
            }
            crate::xefg::begins(frame, true);
        }
    }
    TICK.store(frame, Relaxed);
    mark(to, frame, Kind::SimulationStart);
    ping(to, frame);
}

/// [`too_long`] for XeLL's wait: a wait after a tick with no present since the one before leaves the count as it is.
fn xell_too_long(presented: bool, us: u64) -> bool {
    presented && too_long(us)
}

/// The next frames are numbered past `n` (frames numbered by `crate::xefg` itself while XeLL waited at the present).
pub(crate) fn number_past(n: u64) {
    LAST.fetch_max(n, Relaxed);
}

/// Counts a wait of `us` microseconds for the sleep guard: whether it is the one that trips it.
fn too_long(us: u64) -> bool {
    let (next, trip) = sleep_guard_step(LONG_SLEEP_STREAK.load(Relaxed), us);
    LONG_SLEEP_STREAK.store(if trip { 0 } else { next }, Relaxed);
    trip
}

/// The driver's sleep before `frame`, unless it is turned off.
fn driver_sleep(api: &Api, frame: u64) {
    if !sleep_enabled() || SLEEP_GUARD_TRIPPED.load(Relaxed) {
        return;
    }
    let guard = guard_mode();
    if guard == GuardMode::Retry
        && !sleep_guard().may_sleep((WANTED.load(Relaxed), crate::dlssfg::asked_count() != 0))
    {
        return;
    }
    let _zone = clancy_tracy::zone!("Reflex: the driver's sleep before the game tick");
    let before = Instant::now();
    let refused = if api.streamline {
        crate::slfg::reflex_sleep(frame) != 0
    } else {
        // SAFETY: the host device.
        unsafe { (api.sleep)(api.device as *mut c_void) != 0 }
    };
    if refused {
        REFUSED.fetch_add(1, Relaxed);
    }
    let us = before.elapsed().as_micros() as u64;
    slept(us);
    if guard == GuardMode::Retry {
        if sleep_guard().slept(us) {
            tracing::warn!(
                streak = RETRY_LIMIT,
                last_ms = us / 1000,
                through_streamline = api.streamline,
                "Reflex: the driver held the update thread over 250 ms 5 times in a row before the game tick; no more \
                 sleeps until the mode or frame generation changes; the low latency mode and the markers go on \
                 (CLANCY_REFLEX_SLEEP_GUARD)"
            );
        }
        return;
    }
    if guard == GuardMode::Session && too_long(us) && !SLEEP_GUARD_TRIPPED.swap(true, Relaxed) {
        tracing::warn!(
            streak = SLEEP_GUARD_LIMIT,
            last_ms = us / 1000,
            streamline_fg = crate::slfg::live(),
            "Reflex: pre-tick sleep exceeded 250 ms 3 times in a row; disabling Reflex sleep for this session"
        );
    }
}

/// Marks a latched `PC_Latency_Stats_Ping` on `frame`, once.
fn ping(to: To, frame: u64) {
    if matches!(to, To::Driver(_)) && PENDING_PING.swap(false, AcqRel) {
        mark(to, frame, Kind::PcLatencyPing);
        PINGS.fetch_add(1, Relaxed);
    }
}

/// Counts a sleep before a game tick of `us` microseconds, for [`line`].
fn slept(us: u64) {
    SLEEPS.fetch_add(1, Relaxed);
    SLEPT_US.fetch_add(us, Relaxed);
    LONGEST_US.fetch_max(us, Relaxed);
}

/// The game tick [`tick_begin`] opened has returned.
pub fn tick_end() {
    let frame = TICK.swap(0, Relaxed);
    if frame != 0
        && let Some(to) = to()
    {
        mark(to, frame, Kind::SimulationEnd);
    }
}

/// The update thread flips the frame heaps: the tick it is in has a frame
/// for the render thread. Outside a tick (the title's start and end) and at
/// a tick's second flip, nothing.
pub fn frame_built() {
    let frame = TICK.load(Relaxed);
    if frame != 0 && FLIPPED.swap(frame, Relaxed) != frame && BUILT.swap(frame, Relaxed) != 0 {
        NOT_BEGUN.fetch_add(1, Relaxed);
    }
}

/// The render thread posts a frame's token item, with the token the frame's
/// record has: 0 for a new frame, whose item the submit thread runs as the
/// origin event. A record that has its token is shown again with no origin
/// event; its present takes a number of its own.
pub fn frame_posted(token: u64) {
    let built = BUILT.swap(0, Relaxed);
    if token != 0 {
        NOT_BEGUN.fetch_add(u64::from(built != 0), Relaxed);
        return;
    }
    if !ACTIVE.load(Relaxed) && !crate::xefg::carries() {
        return;
    }
    let frame = if built != 0 { (built, true) } else { (number(), false) };
    let mut submitting = submitting();
    submitting.posted.push_back(frame);
    while submitting.posted.len() > POSTED {
        submitting.posted.pop_front();
        NOT_RUN.fetch_add(1, Relaxed);
    }
}

/// The title's submit thread begins a frame at the origin event: the oldest
/// posted one, or with none posted one of its own.
pub(crate) fn submit_begin() {
    let Some(to) = to() else { return };
    let frame = {
        let mut submitting = submitting();
        let frame = submitting.posted.pop_front().unwrap_or_else(|| (number(), false));
        submitting.current = Some(frame);
        frame.0
    };
    begin_late(to, frame);
    mark(to, frame, Kind::SubmitStart);
}

/// Per-present marker state separating submission end (`SubmitEnd`) from the
/// swap chain call (`PresentStart` / `PresentEnd`).
///
/// Inactive (`frame == 0`) whenever the host is non-NVIDIA or Reflex is off,
/// keeping non-NVIDIA present paths untouched, unless XeLL takes the markers.
pub(crate) struct Present {
    frame: u64,
    submit_ended: bool,
    present_started: bool,
    present_ended: bool,
}

impl Present {
    pub(crate) const fn inactive() -> Self {
        Self {
            frame: 0,
            submit_ended: false,
            present_started: false,
            present_ended: false,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.frame != 0
    }

    fn mark_submit_end(&mut self) -> Option<Kind> {
        if self.frame != 0 && !self.submit_ended {
            self.submit_ended = true;
            Some(Kind::SubmitEnd)
        } else {
            None
        }
    }

    fn mark_swap_start(&mut self) -> ([Option<Kind>; 2], usize) {
        let mut out = [None, None];
        let mut len = 0;
        if let Some(end) = self.mark_submit_end() {
            out[len] = Some(end);
            len += 1;
        }
        if self.frame != 0 && !self.present_started {
            self.present_started = true;
            out[len] = Some(Kind::PresentStart);
            len += 1;
        }
        (out, len)
    }

    fn mark_swap_end(&mut self) -> Option<Kind> {
        if self.frame != 0 && self.present_started && !self.present_ended {
            self.present_ended = true;
            Some(Kind::PresentEnd)
        } else {
            None
        }
    }

    fn finish_markers(&mut self) -> Option<Kind> {
        if self.present_started {
            self.mark_swap_end()
        } else {
            self.mark_submit_end()
        }
    }

    pub(crate) fn submit_end(&mut self) {
        if let Some(kind) = self.mark_submit_end()
            && let Some(to) = to()
        {
            mark(to, self.frame, kind);
        }
    }

    pub(crate) fn swap_start(&mut self) {
        let (kinds, len) = self.mark_swap_start();
        if len != 0
            && let Some(to) = to()
        {
            for kind in kinds[..len].iter().flatten() {
                if *kind == Kind::PresentStart {
                    ping(to, self.frame);
                }
                mark(to, self.frame, *kind);
            }
        }
    }

    pub(crate) fn swap_end(&mut self) {
        if let Some(kind) = self.mark_swap_end()
            && let Some(to) = to()
        {
            mark(to, self.frame, kind);
        }
    }

    pub(crate) fn finish(mut self) {
        if let Some(kind) = self.finish_markers()
            && let Some(to) = to()
        {
            mark(to, self.frame, kind);
        }
    }
}

/// The title presents: pops the frame number for [`Present`] so
/// [`crate::slfg::before_present`] sees [`presenting`], while deferring
/// `SubmitEnd` until copy submission and `PresentStart`/`PresentEnd` around
/// `swap_chain.Present`. Returns [`Present::inactive`] on non-NVIDIA hosts
/// or when Reflex is off, unless XeLL takes the markers.
pub(crate) fn present_begin() -> Present {
    if !crate::xefg::carries() && !crate::host::host().is_some_and(|h| h.reports_nvidia()) {
        return Present::inactive();
    }
    let Some(to) = to() else { return Present::inactive() };
    let (frame, ticked) = submitting().current.take().unwrap_or_else(|| (number(), false));
    if matches!(to, To::Xell) && !crate::xefg::has_begun(frame) {
        begin_late(to, frame);
        mark(to, frame, Kind::SubmitStart);
    }
    if ticked { &OF_A_TICK } else { &OF_THEIR_OWN }.fetch_add(1, Relaxed);
    PRESENTING.store(frame, Relaxed);
    Present {
        frame,
        submit_ended: false,
        present_started: false,
        present_ended: false,
    }
}

/// The number of the frame being presented (0: none, Reflex inactive), for
/// Streamline's tags of it (`crate::slfg`) and XeSS's (`crate::xefg`).
static PRESENTING: AtomicU64 = AtomicU64::new(0);

pub(crate) fn presenting() -> u64 {
    if ACTIVE.load(Relaxed) || crate::xefg::carries() { PRESENTING.load(Relaxed) } else { 0 }
}

/// The log's lines of what was counted since the last, while the mode is
/// on, right after the frame line (`crate::host`'s meter): the sleeps for a
/// release build too, indented as that line's continuation, where there
/// were any (none with `CLANCY_REFLEX_SLEEP=0` or without a game tick).
pub(crate) fn line() {
    // Taken while the mode is off too: sleeps from before it went off are
    // not of the time since the last line once it is on again.
    let sleeps = SLEEPS.swap(0, Relaxed);
    let slept = SLEPT_US.swap(0, Relaxed);
    let longest = LONGEST_US.swap(0, Relaxed);
    if crate::xefg::carries() {
        if sleeps != 0 {
            tracing::info!(
                "  XeLL: {} waits before a game tick since the last line, {:.1} ms on average, the longest {:.1} ms; presents with a tick's frame number {}, with one of their own {}",
                sleeps,
                slept as f64 / 1e3 / sleeps as f64,
                longest as f64 / 1e3,
                OF_A_TICK.swap(0, Relaxed),
                OF_THEIR_OWN.swap(0, Relaxed),
            );
        }
        return;
    }
    if !ACTIVE.load(Relaxed) {
        return;
    }
    if sleeps != 0 {
        tracing::info!(
            "  Reflex: {} sleeps before a game tick since the last line, {:.1} ms on average, the longest {:.1} ms",
            sleeps,
            slept as f64 / 1e3 / sleeps as f64,
            longest as f64 / 1e3,
        );
    }
    tracing::debug!(
        "Reflex since the last line: {} sleeps before a game tick, {:.1} ms on average, the longest {:.1} ms; presents with a tick's frame number {} and with one of their own {}; built frames the render thread did not begin {} and posted ones the submit thread did not {}; pcl pings {}; calls refused {}",
        sleeps,
        slept as f64 / 1e3 / sleeps.max(1) as f64,
        longest as f64 / 1e3,
        OF_A_TICK.swap(0, Relaxed),
        OF_THEIR_OWN.swap(0, Relaxed),
        NOT_BEGUN.swap(0, Relaxed),
        NOT_RUN.swap(0, Relaxed),
        PINGS.swap(0, Relaxed),
        REFUSED.swap(0, Relaxed),
    );
}

/// For tests of [`line`] through the frame meter (`crate::host`'s
/// `meter_tests`, under their lock: the mode and the counts are
/// process-wide).
#[cfg(test)]
pub(crate) mod testing {
    use super::{ACTIVE, LONGEST_US, Relaxed, SLEEPS, SLEPT_US};

    /// The mode on, as if the driver had taken it, until dropped; then off
    /// with no sleeps counted.
    pub(crate) struct On;

    impl On {
        pub(crate) fn new() -> Self {
            ACTIVE.store(true, Relaxed);
            On
        }
    }

    impl Drop for On {
        fn drop(&mut self) {
            ACTIVE.store(false, Relaxed);
            for count in [&SLEEPS, &SLEPT_US, &LONGEST_US] {
                count.store(0, Relaxed);
            }
        }
    }

    /// A sleep before a game tick of `us` microseconds, counted as
    /// `tick_begin` counts the driver's.
    pub(crate) fn slept(us: u64) {
        super::slept(us);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GuardMode, Kind, Mode, Present, RETRY_LIMIT, SLEEP_GUARD_LONG_US, SleepGuard, effective_mode, parse_guard,
        parse_sleep_enabled, sleep_guard_step,
    };

    #[test]
    fn the_sleep_guard_retries_by_default_or_as_asked() {
        let at = |v: &str| parse_guard(Some(std::ffi::OsStr::new(v)));
        assert_eq!(parse_guard(None), GuardMode::Retry);
        for retry in ["", "1", "on", " YES ", "what"] {
            assert_eq!(at(retry), GuardMode::Retry, "{retry:?}");
        }
        assert_eq!(at("session"), GuardMode::Session);
        for off in ["0", " off ", "FALSE", "no"] {
            assert_eq!(at(off), GuardMode::Off, "{off:?}");
        }
    }

    #[test]
    fn only_a_sleep_that_hangs_again_and_again_is_given_up() {
        let mut guard = SleepGuard::default();
        // Pacing, also of generated frames and at a low frame rate, for an hour and more.
        for i in 0..500_000u64 {
            assert!(!guard.slept(i % (SLEEP_GUARD_LONG_US + 1)));
        }
        assert_eq!(guard, SleepGuard::default());
        // Single long ones, and rows one short of it.
        for _ in 0..100 {
            for _ in 1..RETRY_LIMIT {
                assert!(!guard.slept(2_000_000));
            }
            assert!(!guard.slept(SLEEP_GUARD_LONG_US), "the limit itself is not over it");
            assert!(!guard.given_up);
        }
        // A row of them: given up, and said once.
        let said: Vec<bool> = (0..RETRY_LIMIT + 2).map(|_| guard.slept(SLEEP_GUARD_LONG_US + 1_000)).collect();
        assert_eq!(said.iter().position(|&s| s), Some(RETRY_LIMIT as usize - 1));
        assert_eq!(said.iter().filter(|&&s| s).count(), 1);
        assert!(guard.given_up);
        // A short one after it changes nothing.
        assert!(!guard.slept(0) && guard.given_up);
    }

    #[test]
    fn a_change_of_the_mode_or_of_frame_generation_is_a_new_chance() {
        let (on, boost) = (Mode::On as u8, Mode::Boost as u8);
        let mut guard = SleepGuard::default();
        let hang = |guard: &mut SleepGuard, chance| {
            for _ in 0..RETRY_LIMIT {
                assert!(guard.may_sleep(chance));
                guard.slept(1_000_000);
            }
            assert!(!guard.may_sleep(chance) && !guard.may_sleep(chance), "for as long as nothing changes");
        };
        hang(&mut guard, (on, false));
        assert!(guard.may_sleep((boost, false)), "another mode");
        hang(&mut guard, (boost, false));
        assert!(guard.may_sleep((boost, true)), "frame generation on");
        hang(&mut guard, (boost, true));
        assert!(guard.may_sleep((boost, false)), "and off again");
        // The row of long ones begins anew with it.
        for _ in 1..RETRY_LIMIT {
            assert!(!guard.slept(1_000_000));
        }
        assert!(guard.may_sleep((boost, false)));
        assert!(guard.slept(1_000_000) && guard.given_up, "the fifth in a row");
    }

    #[test]
    fn reflex_sleep_defaults_on_and_honors_disable_values() {
        assert!(parse_sleep_enabled(None));
        assert!(parse_sleep_enabled(Some("")));
        assert!(parse_sleep_enabled(Some("1")));
        assert!(parse_sleep_enabled(Some("true")));
        assert!(!parse_sleep_enabled(Some("0")));
        assert!(!parse_sleep_enabled(Some("off")));
        assert!(!parse_sleep_enabled(Some("FALSE")));
        assert!(!parse_sleep_enabled(Some(" no ")));
    }

    #[test]
    fn effective_mode_promotes_reflex_for_nvidia_streamline_and_ngx_fg() {
        let off = Mode::Off as u8;
        let on = Mode::On as u8;
        let boost = Mode::Boost as u8;
        assert_eq!(effective_mode(off, true, true, false, false), on);
        assert_eq!(effective_mode(off, true, false, true, false), on);
        assert_eq!(effective_mode(off, true, false, false, false), off);
        assert_eq!(effective_mode(off, false, true, true, false), off);
        assert_eq!(effective_mode(boost, true, false, true, false), boost);
        // Once the sleep guard trips, disable Reflex unless Streamline FG still
        // needs PCL markers active (pre-tick sleep stays skipped by the guard).
        assert_eq!(effective_mode(on, true, false, false, true), off);
        assert_eq!(effective_mode(boost, true, false, true, true), off);
        assert_eq!(effective_mode(off, true, true, false, true), on);
        assert_eq!(effective_mode(boost, true, true, false, true), boost);
    }

    #[test]
    fn sleep_guard_trips_only_on_three_consecutive_long_sleeps() {
        assert_eq!(sleep_guard_step(0, SLEEP_GUARD_LONG_US), (0, false));
        let (s1, t1) = sleep_guard_step(0, SLEEP_GUARD_LONG_US + 1);
        assert_eq!((s1, t1), (1, false));
        let (s2, t2) = sleep_guard_step(s1, SLEEP_GUARD_LONG_US + 1);
        assert_eq!((s2, t2), (2, false));
        // A normal sleep resets the streak.
        assert_eq!(sleep_guard_step(s2, SLEEP_GUARD_LONG_US), (0, false));
        // Three in a row trips the guard.
        assert_eq!(sleep_guard_step(s2, SLEEP_GUARD_LONG_US + 1), (3, true));
    }

    #[test]
    fn present_markers_split_submit_end_from_swap_chain_and_skip_when_inactive() {
        let mut inactive = Present::inactive();
        assert!(!inactive.is_active());
        assert_eq!(inactive.mark_submit_end(), None);
        assert_eq!(inactive.mark_swap_start(), ([None, None], 0));
        assert_eq!(inactive.mark_swap_end(), None);
        assert_eq!(inactive.finish_markers(), None);

        let mut normal = Present {
            frame: 42,
            submit_ended: false,
            present_started: false,
            present_ended: false,
        };
        assert!(normal.is_active());
        let mut seq = Vec::new();
        if let Some(k) = normal.mark_submit_end() {
            seq.push(k);
        }
        let (starts, len) = normal.mark_swap_start();
        for k in starts[..len].iter().flatten() {
            seq.push(*k);
        }
        if let Some(k) = normal.mark_swap_end() {
            seq.push(k);
        }
        if let Some(k) = normal.finish_markers() {
            seq.push(k);
        }
        assert_eq!(seq, vec![Kind::SubmitEnd, Kind::PresentStart, Kind::PresentEnd]);

        let mut early = Present {
            frame: 43,
            submit_ended: false,
            present_started: false,
            present_ended: false,
        };
        assert_eq!(early.finish_markers(), Some(Kind::SubmitEnd));
        assert_eq!(early.finish_markers(), None);
    }

    /// Two frames on their way at once, as in the title: the second's tick runs while the first is submitted and
    /// presented. XeLL gets for each number its wait first, then the six markers in order, and the present is made
    /// under the number of its own tick.
    #[test]
    fn xell_gets_its_wait_and_markers_where_the_frame_is() {
        use super::{frame_built, frame_posted, present_begin, presenting, submit_begin, tick_begin, tick_end};
        let xell = crate::xefg::testing::Taking::new();
        let present = || {
            let mut p = present_begin();
            assert!(p.is_active());
            let id = presenting() as u32;
            p.submit_end();
            p.swap_start();
            p.swap_end();
            p.finish();
            id
        };
        let first = || -> u32 { xell.taken()[0].0 };

        // Frame a: its tick alone.
        tick_begin();
        frame_built();
        let taken = xell.taken();
        let a = taken[0].0;
        assert_eq!(taken, [(a, None), (a, Some(0))]);
        tick_end();
        assert_eq!(xell.taken(), [(a, Some(1))]);
        // The render thread takes a; b's tick begins before a is submitted.
        frame_posted(0);
        tick_begin();
        frame_built();
        let b = first();
        assert!(b > a);
        submit_begin();
        assert_eq!(xell.taken(), [(a, Some(2))]);
        tick_end();
        frame_posted(0);
        assert_eq!(xell.taken(), [(b, Some(1))]);
        assert_eq!(present(), a);
        assert_eq!(xell.taken(), [(a, Some(3)), (a, Some(4)), (a, Some(5))]);
        submit_begin();
        assert_eq!(present(), b);
        assert_eq!(xell.taken(), [2, 3, 4, 5].map(|k| (b, Some(k))));

        // A frame no tick built (a loading screen): the wait and an empty simulation where it is submitted.
        frame_posted(0);
        submit_begin();
        let c = present();
        assert!(c > b);
        let all = [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)];
        assert_eq!(xell.taken(), all.map(|k| (c, k)));
        // And one presented again with no submission.
        let d = present();
        assert!(d > c);
        assert_eq!(xell.taken(), all.map(|k| (d, k)));

        // Given up on: nothing more goes to XeLL here, and the frames are still told apart.
        let back = crate::xefg::untick();
        tick_begin();
        tick_end();
        let e = present();
        assert!(e > d);
        assert_eq!(xell.taken(), []);
        // Until the presents have come back for a while: then XeLL waits at the tick again, its numbers past ours.
        for _ in 2..back {
            present();
        }
        xell.taken();
        assert!(!crate::xefg::ticked());
        present();
        assert!(crate::xefg::ticked());
        xell.taken();
        tick_begin();
        let taken = xell.taken();
        assert!(taken[0].0 > e && taken[0].1.is_none(), "{taken:?}");
    }

    /// Ticks with no present between them (Alt+Tab) never give up on XeLL's wait at the tick; three long ones with
    /// presents do.
    #[test]
    fn long_waits_without_presents_are_not_counted() {
        use super::{LONG_SLEEP_STREAK, xell_too_long};
        LONG_SLEEP_STREAK.store(0, super::Relaxed);
        for _ in 0..10 {
            assert!(!xell_too_long(false, 900_000));
        }
        assert!(!xell_too_long(true, 900_000));
        assert!(!xell_too_long(false, 900_000));
        assert!(!xell_too_long(true, 900_000));
        assert!(xell_too_long(true, 900_000));
        assert!(!xell_too_long(true, 1_000));
    }

    #[test]
    fn handle_window_message_latches_only_matching_ping() {
        crate::pclstats::set_ping_message(0xC123);
        super::PENDING_PING.store(false, super::Relaxed);
        assert!(!super::handle_window_message(0));
        assert!(!super::handle_window_message(0xC124));
        assert!(!super::PENDING_PING.load(super::Relaxed));
        assert!(super::handle_window_message(0xC123));
        assert!(super::PENDING_PING.swap(false, super::Relaxed));
    }
}
