//! The pace of the frames Intel's swap chain shows at 3x and 4x off Intel's cards (`CLANCY_XESS_FG_PACING`).
//!
//! There Intel's library paces one generated frame: with two or three it hands them to DXGI one right after another
//! and times only the last, so they come in a clump with a gap after it. Its swap chain presents on one of DXGI's own,
//! which it makes from the factory it is given. The factory given here is a stand-in for DXGI's that hands every call
//! on, and hands out a stand-in for the swap chain it makes, which hands every call on too but has each frame shown at
//! its time: a step after the frame shown before, the step being the title's own frame time shared between the frames
//! shown for it. Intel's library is not touched for this.
//!
//! No thread waits for that time: Intel's library makes some of its presents on the title's submitting thread, and a
//! frame held there would keep the next one's work from the card. The queue Intel's library presents on waits instead
//! ([`Gate`]), for a fence a thread of ours signals when the frame is due. (Were that queue the title's own, the
//! presenting thread would be held after all.) The queue's passing of each present is timed too ([`Shown::line`]).
//!
//! The rule needs no notion of which frame of a group a `Present` is: a clump is drawn out into even steps, a frame
//! that comes late is shown at once, and generation paused (one frame shown for each of the title's) holds nothing.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicPtr, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError, mpsc};
use std::time::Instant;

use windows::Win32::Foundation::{E_POINTER, HWND, S_OK};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Device, ID3D12Fence};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_PRESENT_TEST, IDXGIDeviceSubObject, IDXGIFactory, IDXGIFactory1, IDXGIFactory2, IDXGIFactory3,
    IDXGIFactory4, IDXGIFactory5, IDXGIFactory6, IDXGIFactory7, IDXGIObject, IDXGISwapChain, IDXGISwapChain1,
    IDXGISwapChain2, IDXGISwapChain3, IDXGISwapChain4,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// `CLANCY_XESS_FG_PACING`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// `0`: Intel's own pace.
    Off,
    /// The default: even steps where more than one frame is generated off Intel's cards.
    On,
    /// `measure`: Intel's own pace, timed (2x too).
    Measure,
}

pub(super) fn mode() -> Mode {
    mode_of(std::env::var("CLANCY_XESS_FG_PACING").ok().as_deref())
}

fn mode_of(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("measure") => Mode::Measure,
        _ => Mode::On,
    }
}

/// Nanoseconds since the first call.
fn now() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    // One, so that no time is 0 (none yet).
    START.get_or_init(Instant::now).elapsed().as_nanos() as i64 + 1
}

/// The title's presents: the time between them, and from it the step between the frames shown.
#[derive(Default)]
pub(super) struct Rhythm {
    last: i64,
    /// The last frame times, the newest at `next - 1`.
    times: [i64; Rhythm::KEPT],
    count: usize,
    next: usize,
}

impl Rhythm {
    const KEPT: usize = 15;
    /// Frame times the step waits for.
    const NEEDED: usize = 4;
    /// A longer time between two presents is a loading screen or a stop: the times start over.
    const GAP_NS: i64 = 250_000_000;

    /// The title presents at `now`: its frame time (the middle of the last ones), 0 while it is not known.
    fn frame_time(&mut self, now: i64) -> i64 {
        let took = now - self.last;
        let first = self.last == 0;
        self.last = now;
        if first || took <= 0 || took > Rhythm::GAP_NS {
            (self.count, self.next) = (0, 0);
            return 0;
        }
        self.times[self.next] = took;
        self.next = (self.next + 1) % Rhythm::KEPT;
        self.count = (self.count + 1).min(Rhythm::KEPT);
        if self.count < Rhythm::NEEDED {
            return 0;
        }
        let mut sorted = self.times;
        sorted[..self.count].sort_unstable();
        sorted[self.count / 2]
    }
}

/// The step between frames for `shown` of them each `frame_time`, a little short of even: were it not, the pace itself
/// would set the title's frame time and never let it get faster. `held` in a row (more than two of the title's frames'
/// worth with not one late) says that it does, and the step is shortened until a frame is late again.
fn step(frame_time: i64, shown: u32, held: u32) -> i64 {
    if shown < 2 {
        return 0;
    }
    let percent = if held > 2 * shown { 90 } else { 98 };
    frame_time / i64::from(shown) * percent / 100
}

/// When the frame next in turn at `now` is shown: a `step` after the one shown at `last` (0: none yet), or now.
fn slot(last: i64, now: i64, step: i64) -> i64 {
    if step <= 0 || last == 0 { now } else { (last + step).clamp(now, now + step) }
}

/// The frame time and the frames shown for it, as [`presents`] was last told; whether the pace is held to them.
static FRAME_NS: AtomicI64 = AtomicI64::new(0);
static EACH: AtomicU32 = AtomicU32::new(1);
static HOLDS: AtomicBool = AtomicBool::new(false);

/// What was shown since the last line.
struct Shown {
    last: i64,
    /// Frames held in a row.
    held_run: u32,
    /// Of up to [`Shown::MOST`] steps: the step, and the even one at the time.
    steps: Vec<(i64, i64)>,
    held: u32,
    held_ns: i64,
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown::new());

fn shown() -> std::sync::MutexGuard<'static, Shown> {
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shown {
    const MOST: usize = 8192;

    const fn new() -> Shown {
        Shown { last: 0, held_run: 0, steps: Vec::new(), held: 0, held_ns: 0 }
    }

    /// A frame is next in turn at `now`: when it is due, with `each` shown every `frame_time`.
    fn due(&mut self, now: i64, frame_time: i64, each: u32) -> i64 {
        let at = slot(self.last, now, step(frame_time, each, self.held_run));
        if at > now {
            self.held_run = self.held_run.saturating_add(1);
            self.held += 1;
            self.held_ns += at - now;
        } else {
            self.held_run = 0;
        }
        at
    }

    /// A frame was shown at `now`.
    fn passed(&mut self, now: i64, frame_time: i64, each: u32) {
        if self.last != 0 && frame_time > 0 && self.steps.len() < Shown::MOST {
            self.steps.push((now - self.last, frame_time / i64::from(each.max(1))));
        }
        self.last = now;
    }

    /// The log's words for what was shown since the last, and a new start. The times are those at which the
    /// queue of the presents passed them, not the screen's.
    fn line(&mut self) -> Option<String> {
        let steps = std::mem::take(&mut self.steps);
        let (held, held_ns) = (std::mem::take(&mut self.held), std::mem::take(&mut self.held_ns));
        if steps.len() < 20 {
            return None;
        }
        let off = steps.iter().filter(|(s, even)| (s - even).abs() * 4 > *even).count();
        let ms = |ns: i64| ns as f64 / 1e6;
        let even = steps.iter().map(|(_, even)| even).sum::<i64>() / steps.len() as i64;
        let mut sorted: Vec<i64> = steps.iter().map(|(s, _)| *s).collect();
        sorted.sort_unstable();
        let part = |of: usize| ms(sorted[(sorted.len() - 1) * of / 100]);
        Some(format!(
            "{} steps between the frames shown, {:.2} ms each if even: p5 {:.2}, p50 {:.2}, p95 {:.2}, p99 {:.2}, longest {:.2} ms; {:.1} % off by more than a quarter; {held} held, {:.2} ms on average",
            steps.len(),
            ms(even),
            part(5),
            part(50),
            part(95),
            part(99),
            part(100),
            100.0 * off as f64 / steps.len() as f64,
            ms(held_ns) / f64::from(held.max(1)),
        ))
    }
}

/// [`Shown::line`], with the line's own start.
pub(super) fn line() -> Option<String> {
    shown().line()
}

/// The title presents, with `each` frames shown for this one (1: none generated), their pace held if `holds`: the
/// title's frame time in milliseconds, 0 while it is not known.
pub(super) fn presents(rhythm: &mut Rhythm, each: u32, holds: bool) -> f32 {
    let time = rhythm.frame_time(now());
    FRAME_NS.store(time, Relaxed);
    EACH.store(each.max(1), Relaxed);
    HOLDS.store(holds, Relaxed);
    time as f32 / 1e6
}

/// A present on its way to the screen.
struct Going {
    /// Its value on both fences.
    number: u64,
    /// The queue waits for [`Gate::open`] at `number` before it.
    waits: bool,
    frame_time: i64,
    each: u32,
}

/// The way of one swap chain's presents through their queue.
struct Gate {
    queue: ID3D12CommandQueue,
    /// The queue waits for it before a present, and signals the other after it.
    open: ID3D12Fence,
    passed: ID3D12Fence,
    /// The last present's number, and the thread that opens the gate ([`Gate::watch`]); it ends with the sender.
    last: Mutex<(u64, mpsc::Sender<Going>)>,
}

impl Gate {
    /// How long a present may take to pass its queue once let through; past it the thread goes on.
    const PASS_MS: u32 = 200;

    fn new(queue: ID3D12CommandQueue) -> Option<Gate> {
        // SAFETY: plain object creation on the queue's own device.
        let (open, passed) = unsafe {
            let mut device: Option<ID3D12Device> = None;
            queue.GetDevice(&mut device).ok()?;
            let device = device?;
            let fence = || device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).ok();
            (fence()?, fence()?)
        };
        let (sender, going) = mpsc::channel();
        let (opens, passes) = (open.clone(), passed.clone());
        std::thread::Builder::new()
            .name("clancy-xess-pace".into())
            .spawn(move || Gate::watch(&going, &opens, &passes))
            .ok()?;
        Some(Gate { queue, open, passed, last: Mutex::new((0, sender)) })
    }

    /// Lets each present through when it is due and notes when it has passed, in their order.
    fn watch(going: &mpsc::Receiver<Going>, open: &ID3D12Fence, passed: &ID3D12Fence) {
        use windows::Win32::System::Threading::{
            CreateEventW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST, WaitForSingleObject,
        };
        // SAFETY: this thread, and an event of its own for as long as the process runs.
        let Ok(event) = (unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            CreateEventW(None, false, false, None)
        }) else {
            // Nothing can be timed: everything is let through.
            for g in going {
                // SAFETY: our own fence.
                let _ = unsafe { open.Signal(g.number) };
            }
            return;
        };
        for g in going {
            if g.waits {
                let due = {
                    let now = now();
                    shown().due(now, g.frame_time, g.each)
                };
                wait_until(due);
                // SAFETY: our own fence. (Refused only on a lost device, whose queues wait for nothing.)
                let _ = unsafe { open.Signal(g.number) };
            }
            // SAFETY: our own fence and event.
            unsafe {
                if passed.GetCompletedValue() < g.number && passed.SetEventOnCompletion(g.number, event).is_ok() {
                    WaitForSingleObject(event, Gate::PASS_MS);
                }
            }
            shown().passed(now(), g.frame_time, g.each);
        }
        // SAFETY: our own event, used by none now.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    }

    /// Around the call that hands a frame to DXGI.
    fn present(&self, call: impl FnOnce() -> HRESULT) -> HRESULT {
        let holds = HOLDS.load(Relaxed);
        let (frame_time, each) = (FRAME_NS.load(Relaxed), EACH.load(Relaxed));
        let waits = holds;
        // Through the call: another thread's wait must not come between this one's and its present.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.0 += 1;
        let number = last.0;
        // Told first: the queue never waits for what the thread does not know of.
        let told = last.1.send(Going { number, waits, frame_time, each }).is_ok();
        if told && waits {
            // SAFETY: a live queue and fence; the thread signals this value.
            let _ = unsafe { self.queue.Wait(&self.open, number) };
        }
        let result = call();
        // SAFETY: as above.
        let _ = unsafe { self.queue.Signal(&self.passed, number) };
        result
    }
}

/// The queue the title's own work runs on, as its `IUnknown`.
static TITLES_QUEUE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

fn same_object(object: &impl Interface, unknown: *mut c_void) -> bool {
    object.cast::<IUnknown>().is_ok_and(|u| u.as_raw() == unknown)
}

/// Sleeps to just before `at` on the thread's own fine timer, and turns for the rest.
fn wait_until(at: i64) {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer, TIMER_ALL_ACCESS,
        WaitForSingleObject,
    };
    /// Left to turning: the timer wakes a little late.
    const TURN_NS: i64 = 600_000;
    struct Timer(HANDLE);
    impl Drop for Timer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: our own handle.
                unsafe { CloseHandle(self.0) };
            }
        }
    }
    thread_local! {
        // SAFETY: a plain unnamed timer.
        static TIMER: Timer = Timer(unsafe {
            CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)
        });
    }
    let left = at - now() - TURN_NS;
    if left > 0 {
        TIMER.with(|t| {
            let due = -(left / 100);
            // SAFETY: our own timer (null where it could not be made), a due time that outlives the call.
            let set = !t.0.is_null() && unsafe { SetWaitableTimer(t.0, &due, 0, None, std::ptr::null(), 0) } != 0;
            if set {
                // SAFETY: as above.
                unsafe { WaitForSingleObject(t.0, INFINITE) };
            } else {
                std::thread::sleep(std::time::Duration::from_nanos(left as u64));
            }
        });
    }
    while now() < at {
        std::hint::spin_loop();
    }
}

/// A stand-in for a COM object: its methods are the ones of `table`, and the object they stand for is in the second
/// word, where [`forward`] reads it.
#[repr(C)]
struct StandIn {
    table: *const *const c_void,
    /// One reference is held.
    inner: *mut c_void,
    references: AtomicU32,
    /// The interfaces it answers for itself; the rest are the inner object's own.
    own: &'static [GUID],
    /// A swap chain's presents.
    gate: Option<Gate>,
}

/// Method `SLOT` of the object the stand-in is for, with the call's own arguments: `this` alone is changed, so the
/// signature does not matter.
#[unsafe(naked)]
unsafe extern "system" fn forward<const SLOT: usize>() {
    core::arch::naked_asm!(
        "mov rcx, [rcx + 8]",
        "mov rax, [rcx]",
        "jmp qword ptr [rax + {at}]",
        at = const SLOT * 8,
    )
}

unsafe extern "system" fn query(this: *mut StandIn, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: a live stand-in, a readable identifier and room for a pointer.
    unsafe {
        if (*this).own.contains(&*iid) {
            add_ref(this);
            *out = this.cast();
            return S_OK;
        }
        let inner = (*this).inner;
        let ask: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
            std::mem::transmute(method(inner, 0));
        ask(inner, iid, out)
    }
}

unsafe extern "system" fn add_ref(this: *mut StandIn) -> u32 {
    // SAFETY: a live stand-in.
    unsafe { (*this).references.fetch_add(1, Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut StandIn) -> u32 {
    use std::sync::atomic::Ordering::AcqRel;
    // SAFETY: a live stand-in; at none left it is ours alone, and so is the reference it holds.
    unsafe {
        let left = (*this).references.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this);
            drop(IUnknown::from_raw(gone.inner));
            drop(gone);
        }
        left
    }
}

/// Method `slot` of the COM object at `object`.
unsafe fn method(object: *mut c_void, slot: usize) -> *const c_void {
    // SAFETY: the caller's live object with that many methods.
    unsafe { *(*object.cast::<*const *const c_void>()).add(slot) }
}

/// A stand-in for `inner`, whose reference it takes.
fn stand_in(inner: *mut c_void, table: *const *const c_void, own: &'static [GUID], gate: Option<Gate>) -> *mut c_void {
    Box::into_raw(Box::new(StandIn { table, inner, references: AtomicU32::new(1), own, gate })).cast()
}

struct Table<const N: usize>([*const c_void; N]);
// SAFETY: function pointers.
unsafe impl<const N: usize> Sync for Table<N> {}

macro_rules! forwards {
    ($($slot:literal)*) => { [$(forward::<$slot> as *const c_void),*] };
}

/// `IDXGISwapChain4`: `Present` and `Present1` wait for their time.
static CHAIN: Table<41> = {
    let mut t = forwards!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40);
    t[0] = query as *const c_void;
    t[1] = add_ref as *const c_void;
    t[2] = release as *const c_void;
    t[PRESENT] = present as *const c_void;
    t[PRESENT1] = present1 as *const c_void;
    Table(t)
};
const PRESENT: usize = 8;
const PRESENT1: usize = 22;
static CHAIN_OWN: [GUID; 8] = [
    IUnknown::IID,
    IDXGIObject::IID,
    IDXGIDeviceSubObject::IID,
    IDXGISwapChain::IID,
    IDXGISwapChain1::IID,
    IDXGISwapChain2::IID,
    IDXGISwapChain3::IID,
    IDXGISwapChain4::IID,
];

/// `IDXGIFactory7`: the swap chain it makes for a window is handed out as a stand-in.
static FACTORY: Table<32> = {
    let mut t = forwards!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31);
    t[0] = query as *const c_void;
    t[1] = add_ref as *const c_void;
    t[2] = release as *const c_void;
    t[FOR_HWND] = for_hwnd as *const c_void;
    Table(t)
};
const FOR_HWND: usize = 15;
static FACTORY_OWN: [GUID; 10] = [
    IUnknown::IID,
    IDXGIObject::IID,
    IDXGIFactory::IID,
    IDXGIFactory1::IID,
    IDXGIFactory2::IID,
    IDXGIFactory3::IID,
    IDXGIFactory4::IID,
    IDXGIFactory5::IID,
    IDXGIFactory6::IID,
    IDXGIFactory7::IID,
];

unsafe extern "system" fn present(this: *mut StandIn, interval: u32, flags: DXGI_PRESENT) -> HRESULT {
    // SAFETY: a live stand-in for a swap chain; the method's own signature.
    unsafe {
        let inner = (*this).inner;
        let method: unsafe extern "system" fn(*mut c_void, u32, DXGI_PRESENT) -> HRESULT = std::mem::transmute(method(inner, PRESENT));
        through(&(*this).gate, flags, || method(inner, interval, flags))
    }
}

unsafe extern "system" fn present1(this: *mut StandIn, interval: u32, flags: DXGI_PRESENT, parameters: *const c_void) -> HRESULT {
    // SAFETY: as in `present`.
    unsafe {
        let inner = (*this).inner;
        let method: unsafe extern "system" fn(*mut c_void, u32, DXGI_PRESENT, *const c_void) -> HRESULT =
            std::mem::transmute(method(inner, PRESENT1));
        through(&(*this).gate, flags, || method(inner, interval, flags, parameters))
    }
}

fn through(gate: &Option<Gate>, flags: DXGI_PRESENT, call: impl FnOnce() -> HRESULT) -> HRESULT {
    match gate {
        // A test presents nothing.
        Some(gate) if flags.0 & DXGI_PRESENT_TEST.0 == 0 => gate.present(call),
        _ => call(),
    }
}

unsafe extern "system" fn for_hwnd(
    this: *mut StandIn,
    queue: *mut c_void,
    hwnd: HWND,
    desc: *const c_void,
    fullscreen: *const c_void,
    output: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    type Make = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        HWND,
        *const c_void,
        *const c_void,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT;
    // SAFETY: a live stand-in for a factory and the caller's own arguments; what it made is handed out with one
    // reference, which goes to the stand-in.
    unsafe {
        let inner = (*this).inner;
        let make: Make = std::mem::transmute(method(inner, FOR_HWND));
        let made = make(inner, queue, hwnd, desc, fullscreen, output, out);
        if made.is_ok() && !out.is_null() && !(*out).is_null() {
            let queue = IUnknown::from_raw_borrowed(&queue).and_then(|q| q.cast::<ID3D12CommandQueue>().ok());
            // On the title's own queue the queue cannot wait in a thread's place, and a thread held there would be
            // the title's: no stand-in, the pace stays Intel's.
            let titles = queue.as_ref().is_some_and(|q| same_object(q, TITLES_QUEUE.load(Relaxed)));
            if titles {
                tracing::warn!("XeSS frame generation: pace not held: Intel presents on the game's queue, so its own pace stays");
            }
            let gate = queue.filter(|_| !titles).and_then(Gate::new);
            let chain = IDXGISwapChain1::from_raw(*out);
            *out = match (gate, chain.cast::<IDXGISwapChain4>()) {
                (Some(gate), Ok(newest)) => {
                    tracing::info!(own_queue = true, "XeSS frame generation: the frames Intel's swap chain shows are timed by the layer");
                    IN_PLACE.store(true, Relaxed);
                    stand_in(newest.into_raw(), CHAIN.0.as_ptr(), &CHAIN_OWN, Some(gate))
                }
                _ => chain.into_raw(),
            };
        }
        made
    }
}

/// A stand-in for a swap chain that paces was handed out (on a queue of its own).
static IN_PLACE: AtomicBool = AtomicBool::new(false);

pub(super) fn in_place() -> bool {
    IN_PLACE.load(Relaxed)
}

/// The stand-in for `factory`, where the system's DXGI has all the interfaces it answers for; `queue` is the title's.
pub(super) fn factory(factory: &IDXGIFactory2, queue: Option<&ID3D12CommandQueue>) -> Option<IDXGIFactory2> {
    let newest = factory.cast::<IDXGIFactory7>().ok()?;
    let queue = queue.and_then(|q| q.cast::<IUnknown>().ok()).map_or(std::ptr::null_mut(), |q| q.as_raw());
    TITLES_QUEUE.store(queue, Relaxed);
    IN_PLACE.store(false, Relaxed);
    // SAFETY: a COM object of ours with the methods of `IDXGIFactory7`, so of `IDXGIFactory2`, and one reference.
    Some(unsafe { IDXGIFactory2::from_raw(stand_in(newest.into_raw(), FACTORY.0.as_ptr(), &FACTORY_OWN, None)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    #[test]
    fn the_modes_of_the_variable() {
        assert_eq!(mode_of(None), Mode::On);
        assert_eq!(mode_of(Some("")), Mode::On);
        assert_eq!(mode_of(Some("1")), Mode::On);
        assert_eq!(mode_of(Some(" Off ")), Mode::Off);
        assert_eq!(mode_of(Some("0")), Mode::Off);
        assert_eq!(mode_of(Some("Measure")), Mode::Measure);
    }

    #[test]
    fn the_frame_time_is_the_middle_of_the_last_and_starts_over_after_a_stop() {
        let mut r = Rhythm::default();
        let mut t = 1;
        assert_eq!(r.frame_time(t), 0);
        for took in [30, 31, 90] {
            t += took * MS;
            assert_eq!(r.frame_time(t), 0);
        }
        t += 32 * MS;
        assert_eq!(r.frame_time(t), 32 * MS);
        t += 400 * MS;
        assert_eq!(r.frame_time(t), 0);
        // Only the newest are kept.
        for _ in 0..40 {
            t += 20 * MS;
            r.frame_time(t);
        }
        for _ in 0..8 {
            t += 10 * MS;
            r.frame_time(t);
        }
        assert_eq!(r.frame_time(t + 10 * MS), 10 * MS);
    }

    #[test]
    fn a_frame_waits_one_step_and_a_late_one_not_at_all() {
        assert_eq!(slot(0, 100, 10), 100);
        assert_eq!(slot(100, 101, 10), 110);
        assert_eq!(slot(100, 130, 10), 130);
        assert_eq!(slot(100, 101, 0), 101);
        // Never more than a step away.
        assert_eq!(slot(200, 101, 10), 111);
        assert_eq!(step(30 * MS, 1, 0), 0);
        assert_eq!(step(30 * MS, 3, 0), 9_800_000);
        assert_eq!(step(30 * MS, 3, 7), 9 * MS);
    }

    /// A card that renders a title's frame in `render` and generates its frames in `generate`, for `groups` frames:
    /// a generation waits until the frames of the one before are shown (Intel's library keeps one set of them), the
    /// frames of one come at once, or the last of them its share of the frame time later (`last_waits`).
    struct Card {
        each: u32,
        last_waits: bool,
        shown: Shown,
        rhythm: Rhythm,
        generated: i64,
        out: i64,
    }

    impl Card {
        fn new(each: u32, last_waits: bool) -> Card {
            Card { each, last_waits, shown: Shown::new(), rhythm: Rhythm::default(), generated: 1, out: 0 }
        }

        /// The title's own frame time at the end, and the steps of the last fifty frames of it.
        fn run(&mut self, groups: usize, render: i64, generate: i64, holds: bool) -> (i64, Vec<i64>) {
            let (mut steps, mut frame, mut was) = (Vec::new(), 0, 0);
            for group in 0..groups {
                self.generated = (self.generated + render).max(self.out) + generate;
                frame = self.generated - was;
                was = self.generated;
                let time = self.rhythm.frame_time(self.generated);
                for i in 0..self.each {
                    let late = if self.last_waits && i + 1 == self.each { time * i64::from(i) / i64::from(self.each) } else { 0 };
                    let turn = (self.generated + late).max(self.shown.last);
                    let at = if holds { self.shown.due(turn, time, self.each) } else { turn };
                    if group + 50 >= groups {
                        steps.push(at - self.shown.last);
                    }
                    self.shown.passed(at, time, self.each);
                    self.out = at;
                }
            }
            (frame, steps)
        }
    }

    #[test]
    fn a_clump_is_drawn_out_into_even_steps_at_no_cost() {
        for each in [2, 3, 4] {
            for last_waits in [false, true] {
                let mut card = Card::new(each, last_waits);
                let (_, clump) = card.run(100, 26 * MS, 4 * MS, false);
                assert!(each == 2 && last_waits || clump.contains(&0), "{each} {last_waits}: {clump:?}");
                for (render, generate) in [(26, 4), (12, 3), (30, 5)] {
                    let own = (render + generate) * MS;
                    let (frame, steps) = card.run(400, render * MS, generate * MS, true);
                    let even = own / i64::from(each);
                    let off = steps.iter().filter(|s| (**s - even).abs() * 5 > even).count();
                    assert!(off * 20 <= steps.len(), "{each}x {last_waits} {own}: {off} of {steps:?}");
                    // The title is as fast as the card, also after it got faster.
                    assert!((frame - own).abs() * 50 <= own, "{each}x {last_waits}: {frame} for {own}");
                }
            }
        }
    }

    #[test]
    fn the_line_says_how_even_the_steps_were() {
        let mut s = Shown::new();
        assert_eq!(s.line(), None);
        for i in 0..41 {
            s.passed(1 + i * 10 * MS + if i % 4 == 3 { 5 * MS } else { 0 }, 30 * MS, 3);
        }
        let said = s.line().unwrap();
        assert!(said.starts_with("40 steps between the frames shown, 10.00 ms each if even: p5 5.00, p50 10.00, p95 15.00"), "{said}");
        assert!(said.contains("50.0 % off by more than a quarter; 0 held"), "{said}");
        assert_eq!(s.line(), None);
    }

    /// Clumps of three presents through the stand-in for a real swap chain, on the system's software device: they
    /// pass their queue in even steps, and the presenting thread is not held.
    /// Groups of three presents through the stand-in for a real swap chain on the system's software device, its
    /// queue given as the title's (`titles`) or not: the line of the steps, and how long the presenting thread was
    /// held a group.
    fn clumps_through_a_real_queue(titles: bool) -> (Option<String>, i64) {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12_COMMAND_QUEUE_DESC, D3D12CreateDevice};
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
            DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter,
        };
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        use windows::core::w;
        // SAFETY: plain object creation and presents of our own window.
        unsafe {
            let real: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let warp: IDXGIAdapter = real.EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let queue: ID3D12CommandQueue = device.unwrap().CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("STATIC"), w!("clancy pace test"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 320, 240, None, None, None, None,
            )
            .unwrap();
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 320,
                Height: 240,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 6,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
                ..Default::default()
            };
            let ours = factory(&real.cast().unwrap(), titles.then_some(&queue)).unwrap();
            let chain = ours.CreateSwapChainForHwnd(&queue, hwnd, &desc, None, None).unwrap();
            assert_eq!(in_place(), !titles);
            let chain: IDXGISwapChain4 = chain.cast().unwrap();
            // What was handed out: our stand-in on a queue of its own, DXGI's own swap chain on the title's.
            let table = *chain.as_raw().cast::<*const *const c_void>();
            assert_eq!(table == CHAIN.0.as_ptr(), !titles, "a stand-in: {}", !titles);
            assert_eq!(chain.GetDesc1().unwrap().BufferCount, 6);
            let mut rhythm = Rhythm::default();
            let mut blocked = 0;
            for group in 0..150 {
                let until = now() + 30 * MS;
                presents(&mut rhythm, 3, true);
                let from = now();
                for _ in 0..3 {
                    chain.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT_ALLOW_TEARING).ok().unwrap();
                }
                if group == 30 {
                    line();
                    blocked = 0;
                }
                blocked += now() - from;
                wait_until(until);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            // Its end: every reference, the thread's with them.
            drop(chain);
            (line(), blocked / 120)
        }
    }

    /// Clumps of three on a queue of their own: they pass it in even steps, and the presenting thread is not held.
    #[test]
    #[ignore = "opens a window and presents for some seconds"]
    fn clumps_pass_a_real_queue_evenly() {
        let failed = rounds(|| {
            let (said, blocked) = clumps_through_a_real_queue(false);
            let said = said.ok_or("no steps")?;
            println!("{said}; the presenting thread was held {:.2} ms a group", blocked as f64 / 1e6);
            let off: f64 = said.split(" longest ").nth(1).and_then(|s| s.split("; ").nth(1)).and_then(|s| s.split(' ').next()).ok_or("no share")?.parse().map_err(|_| "no share")?;
            if off >= 10.0 {
                return Err(format!("{off} % off: {said}"));
            }
            if blocked >= 5 * MS {
                return Err(format!("the presenting thread held {blocked} ns a group"));
            }
            Ok(())
        });
        assert!(failed.is_none(), "{failed:?}");
    }

    /// A measure on a real device and the system's timers, up to three times: one round as it should be is enough,
    /// as a busy machine (a build beside it) can stop any process for a second or two. The last round's failure if
    /// none was.
    fn rounds(mut round: impl FnMut() -> Result<(), String>) -> Option<String> {
        let mut last = None;
        for n in 1..=3 {
            match round() {
                Ok(()) => return None,
                Err(why) => {
                    println!("round {n} of 3: {why}");
                    last = Some(why);
                }
            }
        }
        last
    }

    /// On the title's own queue nothing is held: the thread that presents (the title's) never waits for a step.
    #[test]
    #[ignore = "opens a window and presents for some seconds"]
    fn on_the_titles_queue_the_thread_is_never_held() {
        let failed = rounds(|| {
            let (_, blocked) = clumps_through_a_real_queue(true);
            println!("the presenting thread was held {:.2} ms a group", blocked as f64 / 1e6);
            if blocked < 3 * MS { Ok(()) } else { Err(format!("the presenting thread held {blocked} ns a group")) }
        });
        assert!(failed.is_none(), "{failed:?}");
    }

    /// The stand-in for the system's own factory: its calls reach the factory, what it answers for itself is itself,
    /// and its references count.
    #[test]
    fn the_factorys_stand_in_hands_calls_on() {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS};
        // SAFETY: plain object creation.
        let Ok(real) = (unsafe { CreateDXGIFactory2::<IDXGIFactory2>(DXGI_CREATE_FACTORY_FLAGS(0)) }) else { return };
        let Some(ours) = factory(&real, None) else { return };
        assert_ne!(ours.as_raw(), real.as_raw());
        let newest: IDXGIFactory7 = ours.cast().unwrap();
        assert_eq!(newest.as_raw(), ours.as_raw());
        assert_eq!(ours.cast::<IUnknown>().unwrap().as_raw(), ours.as_raw());
        // SAFETY: calls with and without a structure returned, through the stand-in.
        unsafe {
            assert_eq!(newest.GetCreationFlags().0, 0);
            assert!(ours.IsCurrent().as_bool());
            assert_eq!(ours.EnumAdapters1(0).is_ok(), real.EnumAdapters1(0).is_ok());
        }
        let weak = ours.as_raw().cast::<StandIn>();
        drop(newest);
        // SAFETY: `ours` keeps it alive.
        assert_eq!(unsafe { (*weak).references.load(Relaxed) }, 1);
    }
}
