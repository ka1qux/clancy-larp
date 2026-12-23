//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod framepace;

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

struct Clock {
    start: Instant,
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);
/// When the last frame began, for even pacing ([`even_pacing`]).
static LAST_BEGIN: Mutex<Option<Instant>> = Mutex::new(None);

/// How the title's frames are paced beyond the clock's ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The clock alone.
    Off,
    /// Even pacing of the frames' begins, always.
    Even,
    /// The flips held one interval apart, the interval found from the scene ([`framepace`]). The
    /// default since 2.0.
    Adaptive,
}

/// The mode of `CLANCY_PACING` (`adaptive`, `even`, `off` or `0`) when it is set to one, else of
/// `CLANCY_EVEN_PACING` (`1` even, `0` off), else adaptive (the default since 2.0).
fn mode_of(pacing: Option<&str>, even: Option<&str>) -> Mode {
    match pacing {
        Some("adaptive") => Mode::Adaptive,
        Some("even") => Mode::Even,
        Some("off" | "0") => Mode::Off,
        _ => match even.map(str::trim) {
            Some("1") => Mode::Even,
            Some("0") => Mode::Off,
            _ => Mode::Adaptive,
        },
    }
}

/// The pacing mode, read once and logged.
///
/// - Even pacing (`CLANCY_PACING=even` or `CLANCY_EVEN_PACING=1`): frames begin at least one
///   interval apart, never sooner to catch up (see [`wait`]). It acts only where the title's wait
///   for a frame's begin blocks: in the runs counted (`crate::framewaits`) the title polls that
///   event once a frame, and even pacing held nothing. Before 2.0 it was the default while AMD's
///   frame generation generated.
/// - Adaptive pacing, the default since 2.0 (`CLANCY_PACING=off` or `0`, or
///   `CLANCY_EVEN_PACING=0`, for the clock alone), at the title's blocking flip wait instead
///   ([`FlipPacer`]): each flip held to one interval after the last one ended, the interval being
///   what the scene keeps ([`framepace`]) where the title cannot keep its own, else its own. Left
///   out where the generator's swap chain paces the pictures ([`paced_by_generator`]).
fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        // (The word as listed, whatever its case in the variable.)
        let pacing = clancy_core::switch::word("CLANCY_PACING", &["adaptive", "even", "off", "0"]);
        let even = std::env::var("CLANCY_EVEN_PACING").ok();
        let mode = mode_of(pacing, even.as_deref());
        match mode {
            Mode::Off => tracing::info!("frame pacing: the clock alone (CLANCY_PACING=off or 0, or CLANCY_EVEN_PACING=0)"),
            Mode::Even => tracing::info!(
                "frame pacing: even (a frame begins at least one interval after the last, never sooner to catch up)"
            ),
            Mode::Adaptive => tracing::info!(
                "frame pacing: adaptive (flips at least one interval apart: the title's, or where it cannot keep it one \
                 found from the scene; the clock alone with a generator that paces its own pictures; CLANCY_PACING=off \
                 for the clock alone)"
            ),
        }
        mode
    })
}

/// Even pacing of the frames' begins now. (Adaptive pacing spaces the flips instead.)
fn even_pacing() -> bool {
    match mode() {
        Mode::Even => true,
        Mode::Off | Mode::Adaptive => false,
    }
}

/// The flip event: the title's blocking wait before each present.
const FLIP: u32 = 2;

/// Whether the presents go through a generator's own swap chain, which paces the pictures it
/// shows by itself (Intel's, Streamline's, AMD's with `CLANCY_FSR_FG_PROXY`): adaptive pacing
/// leaves the flips to the clock then.
fn paced_by_generator() -> bool {
    crate::xefg::presents() || crate::slfg::live() || crate::fsrfg::proxy()
}

/// A sleep that ends this little after its target keeps the schedule.
const OVERSLEPT: Duration = Duration::from_millis(2);

/// What holds the title's flips with [`Mode::Adaptive`], for one interval of the clock. One hold
/// for each flip: the adaptive pacer's while it holds, else even pacing at the title's own
/// interval, so that a slow frame is not followed by flips sooner than that to catch up (which
/// the pacer, going by the median, does not see).
struct FlipPacer {
    interval: Duration,
    pacer: framepace::Pacer,
    /// When the last flip ended: as planned if the sleep was on time.
    ended: Option<Instant>,
    /// When the flip waiting now is to end.
    target: Option<Instant>,
}

impl FlipPacer {
    fn new(interval: Duration) -> Self {
        FlipPacer { interval, pacer: framepace::Pacer::default(), ended: None, target: None }
    }

    /// The wait of a flip that arrives at `now` and would `wait` for the clock.
    fn arrived(&mut self, now: Instant, wait: Duration, limit: Duration) -> Duration {
        let title_us = self.interval.as_micros().min(u128::from(u32::MAX)) as u32;
        let hold = self.pacer.arrived(now, title_us).or_else(|| {
            let even = (self.ended? + self.interval).saturating_duration_since(now);
            if even > wait {
                self.pacer.held_at_cap();
            }
            Some(even)
        });
        let wait = held_wait(wait, hold, limit);
        self.target = Some(now + wait);
        wait
    }

    /// That flip's wait ended at `now`.
    fn released(&mut self, now: Instant) {
        self.pacer.released(now);
        self.ended = Some(match self.target.take() {
            Some(target) if now >= target && now - target < OVERSLEPT => target,
            _ => now,
        });
    }
}

/// The flips' pacer. Taken with [`take_free`] and held over the wait, so a flip's arrival and
/// release pair stay its own; a flip that finds it taken is not paced.
static PACER: Mutex<Option<FlipPacer>> = Mutex::new(None);

/// The slot's lock if it is free. One left by a panic is taken too, emptied, with a warning: the
/// pacing starts over rather than ending unsaid.
fn take_free<T>(slot: &Mutex<Option<T>>) -> Option<MutexGuard<'_, Option<T>>> {
    match slot.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Poisoned(e)) => {
            tracing::warn!("frame pacing: a thread panicked while it held the flips' pacer; it starts over");
            slot.clear_poison();
            let mut guard = e.into_inner();
            *guard = None;
            Some(guard)
        }
    }
}

/// The slot's pacer for the clock's `interval`: a new one where it was made for another (the cap
/// changed) or there is none.
fn pacer_for(slot: &mut Option<FlipPacer>, interval: Duration) -> &mut FlipPacer {
    if slot.as_ref().is_some_and(|p| p.interval != interval) {
        *slot = None;
    }
    slot.get_or_insert_with(|| FlipPacer::new(interval))
}

/// The wait for a successful blocking flip with the adaptive pacer's `hold` from arrival: the
/// clock's own `wait`, made longer up to the hold, never past the caller's `limit` and never
/// shorter (the title's own wait is left alone).
fn held_wait(wait: Duration, hold: Option<Duration>, limit: Duration) -> Duration {
    hold.map_or(wait, |hold| wait.max(hold.min(limit)))
}

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    _period: u32,
    _flags: u32,
) -> HRESULT {
    let interval = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    REQUESTED_US.store(u64::try_from(interval.as_micros()).unwrap_or(u64::MAX), Ordering::Relaxed);
    let selected = selected_interval(interval);
    tracing::info!(?interval, ?selected, "frame interval: requested and selected");
    start_clock(selected);
    S_OK
}

/// The interval the title last asked for, in microseconds (0: none yet).
static REQUESTED_US: AtomicU64 = AtomicU64::new(0);
/// The frame-rate cap of the title's settings as last applied (the F10
/// menu's or `settings.ini`'s `frame_rate`), 0 before any.
static SETTING_RATE: AtomicU32 = AtomicU32::new(0);

/// Whether the player chose that cap (`settings.ini` or the menu), rather than it being the
/// value of the title's own settings.
static CHOSEN: AtomicBool = AtomicBool::new(false);

/// When the F10 menu last changed the settings' cap while the title ran
/// ([`setting_rate_changed`]), for [`CHANGE_WINDOW`].
static CHANGED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// How long after a change of the cap what the title asks for is taken as asked for the new cap.
/// The title's requests that follow its settings' apply came out of the title as they were
/// before the change (a cap of 30 moved to 120 in F10 was asked 33.3 ms again and the game stayed
/// at 30: the log of a smoke test, 22/12), and a change of the cap is no time for a 30 Hz sequence.
const CHANGE_WINDOW: Duration = Duration::from_secs(5);

/// The cap the clock follows and whether the player chose it: `CLANCY_FRAME_RATE` when set (it
/// fixes the setting), else the settings' `frame_rate` (0 before any apply).
fn rate_in_force() -> (u32, bool) {
    std::env::var("CLANCY_FRAME_RATE")
        .ok()
        .and_then(|rate| rate.trim().parse::<u32>().ok())
        .map_or_else(|| (SETTING_RATE.load(Ordering::Relaxed), CHOSEN.load(Ordering::Relaxed)), |rate| (rate, true))
}

/// Whether the cap changed in the last [`CHANGE_WINDOW`].
fn changed_lately() -> bool {
    CHANGED_AT.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at.elapsed() < CHANGE_WINDOW)
}

/// The clock's interval for a requested one. The title still requests a
/// 60 Hz device clock with a 40, 120 or 240 setting. A request for a longer interval (the
/// title's 30 Hz) is kept only where the player chose no cap above 30: the title asks 33.3 ms
/// for a cap of 30 in its own settings, which must not hold a player who chose more.
fn selected_interval(interval: Duration) -> Duration {
    let (rate, chosen) = rate_in_force();
    selected_for(interval, rate, chosen, changed_lately())
}

/// [`selected_interval`] for a cap of `rate` frames a second (0: none known), `chosen` by the
/// player or the title's own, `changed` being that the cap changed lately ([`CHANGE_WINDOW`]):
/// - just changed, the clock is the cap's own, 30 to 1000 (a request of the title's, longer or
///   shorter, says what the cap was before);
/// - else a cap the player chose above 30 is the clock, whatever the title asks, for as long as
///   it is chosen; a chosen 30 takes the place of a request of a 60 Hz clock;
/// - else (the title's own value) a cap above 30 takes the place of a request of a 60 Hz clock,
///   and a longer request is kept.
fn selected_for(interval: Duration, rate: u32, chosen: bool, changed: bool) -> Duration {
    if (changed && (30..=1000).contains(&rate)) || (chosen && (31..=1000).contains(&rate)) {
        return Duration::from_secs(1) / rate;
    }
    let least = if chosen { 30 } else { 31 };
    if (least..=1000).contains(&rate) && interval <= SIXTIETH {
        return Duration::from_secs(1) / rate;
    }
    interval
}

/// The clock runs at `interval` from now, after the last tick handed out.
fn start_clock(interval: Duration) {
    let first = LAST.iter().map(|t| t.load(Ordering::Relaxed)).max().unwrap_or(0);
    *clock() = Some(Clock { start: Instant::now(), interval, first });
}

/// The title's settings applied a frame-rate cap of `rate` frames a second, `chosen` by the
/// player or the title's own (`frame_rate`, field 0x660). The title keeps asking for a 60 Hz device
/// clock whatever its cap, so a cap of 120 or 240 takes effect here: the
/// clock is set again from the interval the title asked for.
pub fn setting_rate(rate: u32, chosen: bool) {
    let same_choice = CHOSEN.swap(chosen, Ordering::Relaxed) == chosen;
    if SETTING_RATE.swap(rate, Ordering::Relaxed) == rate && same_choice {
        return;
    }
    let requested = REQUESTED_US.load(Ordering::Relaxed);
    if requested == 0 {
        return; // set_interval has not run yet; it reads the rate then.
    }
    let interval = Duration::from_micros(requested);
    let selected = selected_interval(interval);
    if clock_interval() != selected {
        tracing::info!(rate, ?interval, ?selected, "frame interval: the settings' frame-rate cap changed");
        start_clock(selected);
    }
}

/// The F10 menu's change of the frame-rate cap while the game runs, handed to the title's settings
/// manager: as [`setting_rate`], and for [`CHANGE_WINDOW`] the title's requests for its interval
/// are taken as asked for this cap. (The title's own applies, the start's first among them, are
/// no such change: what they ask for is kept as it always was.)
pub fn setting_rate_changed(rate: u32, chosen: bool) {
    if SETTING_RATE.load(Ordering::Relaxed) != rate {
        *CHANGED_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
    setting_rate(rate, chosen);
}

/// The frame-rate cap the clock runs at now, in frames a second (the title's interval, or the
/// settings' cap over it): the performance warnings' "at the cap".
pub(crate) fn cap_fps() -> f32 {
    1.0 / clock_interval().as_secs_f32().max(1e-6)
}

/// The clock's interval now (a sixtieth before the title set one).
fn clock_interval() -> Duration {
    clock().as_ref().map_or(SIXTIETH, |c| c.interval)
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: SIXTIETH,
        first: 0,
    });
    let interval = c.interval;
    let (tick, wait) = tick_after(c.start.elapsed(), interval, c.first, last(kind).load(Ordering::Relaxed));
    (tick, wait, interval)
}

/// [`next_tick`]'s rule: `elapsed` into a clock whose tick `first` was at its start, the last
/// wait for the event having ended on tick `last`.
fn tick_after(elapsed: Duration, interval: Duration, first: u64, last: u64) -> (u64, Duration) {
    let elapsed = elapsed.as_nanos();
    let interval_ns = interval.as_nanos().max(1);
    let tick = (first + (elapsed / interval_ns + 1) as u64).max(last + 1);
    let at = u128::from(tick - first) * interval_ns;
    (tick, Duration::from_nanos(at.saturating_sub(elapsed) as u64))
}

/// A wait for `tick`, `wait` away. A blocking wait for an event that has
/// happened since the last wait for it ended (a frame took longer than a
/// tick) ends at once, on the tick that passed: sleeping on to the next one
/// cost 17 ms of every 730 ms frame (one run: "2.0 frame waits sleeping
/// 16.8 ms"). Polls (a time-out shorter than a tick) answer as before.
fn passed_tick(tick: u64, wait: Duration, last: u64, limit: Duration) -> (u64, Duration) {
    if limit >= wait && tick > last + 1 { (tick - 1, Duration::ZERO) } else { (tick, wait) }
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    clancy_tracy::title_thread_name("title: waits for frame events");
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait, interval) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A poll: its time is up before the clock's next tick can come.
    let _timed = crate::framewaits::call(if limit < interval {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    let even = origin && even_pacing() && limit >= clock_interval();
    if even {
        // Even pacing: a frame begins one interval after the last one began, or at once if it is
        // late, but never sooner. On the grid a late frame is followed by one begun at once to
        // catch up (presents 14 ms apart after 45 ms ones at a 33 ms cap), which frame generation
        // shows as a judder.
        let begun = *LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        wait = begun.map_or(Duration::ZERO, |b| (b + clock_interval()).saturating_duration_since(now));
    } else {
        (tick, wait) = passed_tick(tick, wait, last(kind).load(Ordering::Relaxed), limit);
    }
    // Adaptive pacing: a blocking flip wait that ends in time may end later ([`FlipPacer`]). Only
    // the title's thread waits here: nothing of the present, of frame generation's pacer or of
    // the overlay is recorded or moved to another thread, it is only begun later.
    let paces = kind == FLIP
        && limit >= interval
        && wait <= limit
        && mode() == Mode::Adaptive
        && !paced_by_generator();
    let mut paced = if paces { take_free(&PACER) } else { None };
    if let Some(slot) = paced.as_deref_mut() {
        wait = pacer_for(slot, interval).arrived(Instant::now(), wait, limit);
    }
    crate::framewaits::slept(wait.min(limit).as_micros() as u64);
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        std::thread::sleep(wait);
        if let Some(Some(pacer)) = paced.as_deref_mut() {
            pacer.released(Instant::now());
        }
        drop(paced);
        last(kind).fetch_max(tick, Ordering::Relaxed);
        if even {
            // The begin kept on the even schedule when on time (the sleep's few hundred
            // microseconds over do not add up), moved to now when late.
            let now = Instant::now();
            let mut begun = LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
            let target = begun.map_or(now, |b| b + clock_interval());
            *begun = Some(if now.saturating_duration_since(target) < Duration::from_millis(2) { target } else { now });
        }
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        // The title's frame as it begins one: the origin event's new token.
        clancy_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
        crate::cardmem::pressure_tick(frame);
        crate::stall::start();
        crate::reflex::submit_begin();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::trace!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait: returned"
    );
    hr
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pacing_word_wins_over_the_even_switch() {
        assert_eq!(mode_of(None, None), Mode::Adaptive, "the default since 2.0");
        assert_eq!(mode_of(None, Some("1")), Mode::Even);
        assert_eq!(mode_of(None, Some(" 1 ")), Mode::Even);
        assert_eq!(mode_of(None, Some("0")), Mode::Off);
        assert_eq!(mode_of(None, Some("2")), Mode::Adaptive);
        assert_eq!(mode_of(Some("0"), None), Mode::Off);
        assert_eq!(mode_of(Some("0"), Some("1")), Mode::Off);
        assert_eq!(mode_of(Some("adaptive"), None), Mode::Adaptive);
        // The launcher's even pacing switch does not undo a pacing chosen by name.
        assert_eq!(mode_of(Some("adaptive"), Some("1")), Mode::Adaptive);
        assert_eq!(mode_of(Some("off"), Some("1")), Mode::Off);
        assert_eq!(mode_of(Some("even"), Some("0")), Mode::Even);
    }

    const THIRTY: Duration = Duration::from_micros(33_333);

    /// The clock's interval for the title's request, at the title's own cap or one the player chose.
    #[test]
    fn a_chosen_cap_above_30_is_the_clock_and_the_titles_own_keeps_a_30_hz_request() {
        let tick = |rate: u32| Duration::from_secs(1) / rate;
        for rate in [40, 60, 120, 240, 1000] {
            assert_eq!(selected_for(SIXTIETH, rate, false, false), tick(rate), "{rate}");
            // The title's own value keeps a request of 30 Hz; the player's choice does not.
            assert_eq!(selected_for(THIRTY, rate, false, false), THIRTY, "{rate}");
            assert_eq!(selected_for(THIRTY, rate, true, false), tick(rate), "{rate}");
        }
        // At 30, or with no cap known, a 30 Hz request stays.
        assert_eq!(selected_for(THIRTY, 30, true, false), THIRTY);
        assert_eq!(selected_for(SIXTIETH, 30, true, false), tick(30));
        assert_eq!(selected_for(SIXTIETH, 30, false, false), SIXTIETH);
        assert_eq!(selected_for(SIXTIETH, 0, false, true), SIXTIETH);
        assert_eq!(selected_for(THIRTY, 0, false, false), THIRTY);
        // Just changed by F10 to the title's own value: the request is of the cap before.
        assert_eq!(selected_for(SIXTIETH, 30, false, true), tick(30));
        assert_eq!(selected_for(THIRTY, 60, false, true), tick(60));
        assert_eq!(selected_for(THIRTY, 24, false, true), THIRTY);
    }

    /// Starts over a title whose own settings hold 30, with the request before and after the first
    /// apply, and F10 changes while it runs, each with the request repeated 10 s later.
    /// One test: the clock and the rates are the process's.
    #[test]
    fn the_players_cap_holds_over_a_title_that_keeps_30() {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        if std::env::var_os("CLANCY_FRAME_RATE").is_some() {
            return; // the variable fixes the cap
        }
        let reset = || {
            SETTING_RATE.store(0, Ordering::Relaxed);
            CHOSEN.store(false, Ordering::Relaxed);
            REQUESTED_US.store(0, Ordering::Relaxed);
            *CHANGED_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *clock() = None;
        };
        let asks = |us: u32| {
            assert_eq!(set_interval(std::ptr::null(), std::ptr::null(), us, 0, 0), S_OK);
        };
        let at = |fps: f32| {
            let now = cap_fps();
            assert!((now - fps).abs() < fps * 0.01, "the clock runs at {now}, not {fps}");
        };
        // As if the last F10 change was 10 s ago.
        let ten_seconds_on = || {
            let mut changed = CHANGED_AT.lock().unwrap_or_else(|e| e.into_inner());
            *changed = changed.and_then(|at| at.checked_sub(Duration::from_secs(10)));
        };

        for (rate, fps) in [(60, 60.0), (120, 120.0)] {
            // The request first, then the apply.
            reset();
            asks(33_333);
            setting_rate(rate, true);
            at(fps);
            ten_seconds_on();
            asks(33_333);
            at(fps);
            // The apply first, then the request.
            reset();
            setting_rate(rate, true);
            asks(33_333);
            at(fps);
            // Later applies read our own value from the block: the choice stands.
            setting_rate(rate, true);
            ten_seconds_on();
            asks(33_333);
            at(fps);
        }

        // F10 while the game runs, from the title's 30.
        reset();
        setting_rate(30, false);
        asks(33_333);
        for (rate, fps) in [(120, 120.0), (60, 60.0), (240, 240.0), (30, 30.0)] {
            setting_rate_changed(rate, true);
            at(fps);
            asks(33_333);
            at(fps);
            ten_seconds_on();
            asks(33_333);
            at(fps);
        }
        // Back to default from 120: the title's own 30, its request of before notwithstanding.
        setting_rate_changed(120, true);
        asks(16_667);
        setting_rate_changed(30, false);
        at(30.0);
        asks(16_667);
        at(30.0);

        // A chosen 30 over a title that had asked for a 60 Hz clock.
        reset();
        asks(16_667);
        setting_rate(30, true);
        at(30.0);

        // No cap chosen: the title's own values, as before.
        reset();
        setting_rate(30, false);
        asks(33_333);
        at(30.0);
        setting_rate(120, false);
        asks(33_333);
        at(30.0);
        asks(16_667);
        at(120.0);
        reset();
    }

    #[test]
    fn a_hold_only_lengthens_the_clocks_wait_and_never_past_the_limit() {
        let ms = Duration::from_millis;
        assert_eq!(held_wait(ms(3), None, ms(100)), ms(3));
        assert_eq!(held_wait(ms(3), Some(ms(9)), ms(100)), ms(9));
        // The title's own wait is left alone.
        assert_eq!(held_wait(ms(9), Some(ms(3)), ms(100)), ms(9));
        assert_eq!(held_wait(ms(9), Some(Duration::ZERO), ms(100)), ms(9));
        assert_eq!(held_wait(ms(3), Some(ms(40)), ms(20)), ms(20));
    }

    const SIXTY: Duration = Duration::from_micros(16_667);
    const LIMIT: Duration = Duration::from_millis(100);

    /// The title's flips under the clock at a cap of 60, by [`wait`]'s own rules, with or without
    /// adaptive pacing. The title makes each frame on one thread (`make`, begun when the frame
    /// before was taken) and submits it on another (`own`), which then waits for the flip.
    /// Returns the times between flips, in microseconds.
    fn flips(paced: bool, frames: usize, make: impl Fn(usize) -> u64, own: u64) -> Vec<u64> {
        let start = Instant::now();
        let us = Duration::from_micros;
        let mut pacer = FlipPacer::new(SIXTY);
        let (mut took, mut went, mut last) = (us(0), us(0), 0);
        let mut gaps = Vec::with_capacity(frames);
        for i in 0..frames {
            took = went.max(took + us(make(i)));
            let came = took + us(own);
            let (tick, wait) = tick_after(came, SIXTY, 0, last);
            let (tick, mut wait) = passed_tick(tick, wait, last, LIMIT);
            if paced {
                wait = pacer.arrived(start + came, wait, LIMIT);
                pacer.released(start + came + wait);
            }
            last = tick;
            gaps.push((came + wait - went).as_micros() as u64);
            went = came + wait;
        }
        gaps
    }

    /// The `share` percentile of the changes from one time between flips to the next.
    fn step(gaps: &[u64], share: f64) -> u64 {
        let mut steps: Vec<u64> = gaps.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
        steps.sort_unstable();
        steps[((steps.len() - 1) as f64 * share).round() as usize]
    }

    #[test]
    fn a_saw_tooth_of_the_titles_frames_is_flipped_evenly_at_the_rate_it_keeps() {
        // Limited by the processor at a cap of 60: the title's frames take 18 and 34 ms in turn.
        let make = |i: usize| if i % 2 == 0 { 18_000 } else { 34_000 };
        let [clock, held] = [false, true].map(|paced| flips(paced, 3_000, make, 10_000));
        let (clock, held) = (&clock[1_000..], &held[1_000..]);
        let mean = |g: &[u64]| g.iter().sum::<u64>() as f64 / g.len() as f64;
        // Each flip the clock lets go of as soon as it can: the saw-tooth shows.
        assert!(step(clock, 0.95) > 10_000, "{}", step(clock, 0.95));
        // Held one interval apart: as many frames, far more evenly.
        assert!(mean(held) < mean(clock) * 1.03, "{} {}", mean(held), mean(clock));
        assert!(step(held, 0.95) * 4 < step(clock, 0.95), "{} {}", step(held, 0.95), step(clock, 0.95));
        assert!(step(held, 0.99) < 3_000, "{}", step(held, 0.99));
    }

    #[test]
    fn a_title_that_keeps_its_interval_is_left_to_the_clock() {
        // 12 ms frames at a cap of 60: the clock alone paces them, the pacer never holds.
        let [clock, held] = [false, true].map(|paced| flips(paced, 600, |_| 12_000, 4_000));
        assert_eq!(clock, held);
    }

    #[test]
    fn a_slow_frame_near_the_cap_is_not_followed_by_flips_too_soon() {
        // 12 ms frames at a cap of 60, one of 45 ms in 20 (or in 100): the median keeps the cap,
        // so the interval is never the scene's.
        for every in [20, 100] {
            let make = |i: usize| if i % every == every - 1 { 45_000 } else { 12_000 };
            let [clock, held] = [false, true].map(|paced| flips(paced, 6_000, make, 4_000));
            let soon = |g: &[u64]| g[1..].iter().filter(|&&us| us < 15_000).count();
            assert!(soon(&clock) > 100, "{}", soon(&clock));
            assert_eq!(soon(&held), 0);
            // What it costs is the catching up: at most the slow frame's own delay.
            let mean = |g: &[u64]| g.iter().sum::<u64>() / g.len() as u64;
            assert!(mean(&held) <= mean(&clock) + 34_000 / every as u64, "{} {}", mean(&held), mean(&clock));
        }
    }

    #[test]
    fn a_flip_is_held_by_the_scenes_interval_or_by_the_titles_never_both() {
        let us = Duration::from_micros;
        let mut now = Instant::now();
        let mut p = FlipPacer::new(SIXTY);
        // The first flip has none before it.
        assert_eq!(p.arrived(now, us(0), LIMIT), us(0));
        p.released(now);
        // Sooner than the title's interval: held to it, and a small oversleep does not add up.
        assert_eq!(p.arrived(now + us(5_000), us(0), LIMIT), us(11_667));
        p.released(now + us(17_000));
        assert_eq!(p.arrived(now + us(20_000), us(0), LIMIT), us(13_334));
        p.released(now + us(33_334));
        now += us(33_334);
        // A slow scene: once its interval is found the flips are held to that one.
        for _ in 0..80 {
            now += us(24_000);
            now += p.arrived(now, us(0), LIMIT);
            p.released(now);
        }
        let wait = p.arrived(now + us(12_000), us(0), LIMIT);
        assert!(wait > us(10_000) && wait < us(14_000), "{wait:?}");
    }

    #[test]
    fn a_new_cap_starts_the_pacer_over() {
        let us = Duration::from_micros;
        let mut now = Instant::now();
        let mut slot = None;
        for _ in 0..80 {
            now += us(24_000);
            let p = pacer_for(&mut slot, SIXTY);
            now += p.arrived(now, us(0), LIMIT);
            p.released(now);
        }
        // The same interval: the same pacer, still holding to the scene's.
        assert!(pacer_for(&mut slot, SIXTY).arrived(now + us(17_000), us(0), LIMIT) > us(5_000));
        // A cap of 40: nothing held over from the last, and its own interval from the next flip.
        let forty = us(25_000);
        let p = pacer_for(&mut slot, forty);
        assert_eq!(p.interval, forty);
        assert_eq!(p.arrived(now + us(17_000), us(0), LIMIT), us(0));
        p.released(now + us(17_000));
        assert_eq!(p.arrived(now + us(20_000), us(0), LIMIT), us(22_000));
    }

    #[test]
    fn a_taken_pacer_is_passed_by_and_a_poisoned_one_starts_over() {
        let slot = Mutex::new(Some(1));
        let first = take_free(&slot);
        assert!(first.is_some() && take_free(&slot).is_none());
        drop(first);
        let panicked = std::thread::scope(|s| {
            s.spawn(|| {
                let _held = slot.lock();
                panic!("while it held the pacer");
            })
            .join()
        });
        assert!(panicked.is_err() && slot.is_poisoned());
        assert_eq!(take_free(&slot).as_deref(), Some(&None));
        assert!(!slot.is_poisoned());
    }

    #[test]
    fn a_tick_that_passed_ends_a_blocking_wait_at_once_but_not_a_poll() {
        let ms = Duration::from_millis;
        // On time: the next tick. Two ticks late: the one that passed, at once.
        let (tick, wait) = tick_after(ms(12), ms(10), 0, 1);
        assert_eq!(passed_tick(tick, wait, 1, ms(100)), (2, ms(8)));
        let (tick, wait) = tick_after(ms(32), ms(10), 0, 1);
        assert_eq!(passed_tick(tick, wait, 1, ms(100)), (3, ms(0)));
        assert_eq!(passed_tick(tick, wait, 1, ms(1)), (4, ms(8)));
    }
}
