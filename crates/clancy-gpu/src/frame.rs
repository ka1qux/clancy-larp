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

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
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
    /// Even pacing while AMD's frame generation generates, the clock alone otherwise.
    EvenWithFsr,
    /// The flips held one interval apart, the interval found from the scene ([`framepace`]).
    Adaptive,
}

/// The mode of `CLANCY_PACING` (`adaptive`, `even`, `off`) when it is set to one, else of
/// `CLANCY_EVEN_PACING` (`1` even always, `0` off, unset even with AMD's frame generation).
fn mode_of(pacing: Option<&str>, even: Option<&str>) -> Mode {
    match pacing {
        Some("adaptive") => Mode::Adaptive,
        Some("even") => Mode::Even,
        Some("off") => Mode::Off,
        _ => match even.map(str::trim) {
            Some("1") => Mode::Even,
            Some("0") => Mode::Off,
            _ => Mode::EvenWithFsr,
        },
    }
}

/// The pacing mode, read once and logged.
///
/// - Even pacing: frames begin at least one interval apart, never sooner to catch up (see
///   [`wait`]). (Zelbrad/VIda-CLANCY 6426a77.) The default while AMD's frame generation
///   generates: measured there (1.7.1, RX 7800 XT, 1440p, the title at 27 fps under a cap of
///   60) the longest steps between shown pictures 22 % shorter and the slowest 1 % of the
///   title's frames about 60 % faster, no cost in fps; with Intel's frame generation, which
///   paces its own pictures, no gain.
/// - Adaptive pacing (`CLANCY_PACING=adaptive`): where the title cannot keep its interval, each
///   of its blocking flip waits is held to one interval after the last one ended, the interval
///   being what the scene keeps ([`framepace`]); with or without frame generation. Not yet
///   measured here: off until an A/B against even pacing.
fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        // (The word as listed, whatever its case in the variable.)
        let pacing = clancy_core::switch::word("CLANCY_PACING", &["adaptive", "even", "off"]);
        let even = std::env::var("CLANCY_EVEN_PACING").ok();
        let mode = mode_of(pacing, even.as_deref());
        match mode {
            Mode::Off => tracing::info!("frame pacing: the clock alone (CLANCY_PACING=off or CLANCY_EVEN_PACING=0)"),
            Mode::Even => tracing::info!(
                "frame pacing: even (a frame begins at least one interval after the last, never sooner to catch up)"
            ),
            Mode::EvenWithFsr => tracing::info!(
                "frame pacing: even while AMD's frame generation generates (CLANCY_PACING=adaptive, even or off to choose)"
            ),
            Mode::Adaptive => tracing::info!(
                "frame pacing: adaptive (where the title cannot keep its interval, its flips are held one interval apart, \
                 the interval found from the scene)"
            ),
        }
        mode
    })
}

fn even_pacing() -> bool {
    match mode() {
        Mode::Even => true,
        Mode::Off | Mode::Adaptive => false,
        Mode::EvenWithFsr => crate::dlssfg::fsr_generating(),
    }
}

/// The flip event: the title's blocking wait before each present.
const FLIP: u32 = 2;

/// The adaptive pacer of the flips ([`Mode::Adaptive`]) and the clock interval it was made for:
/// another interval (a cap changed) starts a new one. Taken with `try_lock` and held over the
/// wait, so a flip's arrival and release pair stay its own; a flip that finds it taken is not
/// paced.
static PACER: Mutex<Option<(Duration, framepace::Pacer)>> = Mutex::new(None);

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

/// A cap other than the title's own 30 or 60 frames a second (40, 120, 240),
/// if one is asked for: `CLANCY_FRAME_RATE` when set (it fixes the setting),
/// else the settings' `frame_rate`.
fn override_rate() -> Option<u32> {
    std::env::var("CLANCY_FRAME_RATE")
        .ok()
        .and_then(|rate| rate.trim().parse::<u32>().ok())
        .or_else(|| Some(SETTING_RATE.load(Ordering::Relaxed)))
        .filter(|rate| (31..=1000).contains(rate))
}

/// The clock's interval for a requested one. The title still requests a
/// 60 Hz device clock with a 40, 120 or 240 setting; requests for longer intervals,
/// such as a 30 Hz sequence, are kept.
fn selected_interval(interval: Duration) -> Duration {
    override_rate()
        .filter(|_| interval <= SIXTIETH)
        .map_or(interval, |rate| Duration::from_secs(1) / rate)
}

/// The clock runs at `interval` from now, after the last tick handed out.
fn start_clock(interval: Duration) {
    let first = LAST.iter().map(|t| t.load(Ordering::Relaxed)).max().unwrap_or(0);
    *clock() = Some(Clock { start: Instant::now(), interval, first });
}

/// The title's settings applied a frame-rate cap of `rate` frames a second
/// (`frame_rate`, field 0x660). The title keeps asking for a 60 Hz device
/// clock whatever its cap, so a cap of 120 or 240 takes effect here: the
/// clock is set again from the interval the title asked for.
pub fn setting_rate(rate: u32) {
    if SETTING_RATE.swap(rate, Ordering::Relaxed) == rate {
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
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval;
    let interval_ns = interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval_ns + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval_ns;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
        interval,
    )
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
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (one run: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    let even = origin && even_pacing() && limit >= clock_interval();
    if even {
        // Even pacing (`CLANCY_PACING=even`, `CLANCY_EVEN_PACING=1`): a frame begins one
        // interval after the last one began, or at once if it is late, but never sooner. On the grid a late frame is
        // followed by one begun at once to catch up (presents 14 ms apart after 45 ms ones at a
        // 33 ms cap), which frame generation shows as a judder.
        let begun = *LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        wait = begun.map_or(Duration::ZERO, |b| (b + clock_interval()).saturating_duration_since(now));
    } else if limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        wait = Duration::ZERO;
    }
    // Adaptive pacing (`CLANCY_PACING=adaptive`): a blocking flip wait that ends in time is
    // held up to one of the pacer's intervals after the last one ended. Only the title's
    // thread waits here: nothing of the present, of frame generation's pacer or of the overlay
    // is recorded or moved to another thread, it is only begun later.
    let mut paced = (kind == FLIP && limit >= interval && wait <= limit && mode() == Mode::Adaptive)
        .then(|| PACER.try_lock().ok())
        .flatten();
    if let Some(slot) = paced.as_mut() {
        if !slot.as_ref().is_some_and(|(made_for, _)| *made_for == interval) {
            **slot = Some((interval, framepace::Pacer::default()));
        }
        if let Some((_, pacer)) = slot.as_mut() {
            let title_us = interval.as_micros().min(u128::from(u32::MAX)) as u32;
            wait = held_wait(wait, pacer.arrived(Instant::now(), title_us), limit);
        }
    }
    crate::framewaits::slept(wait.min(limit).as_micros() as u64);
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        std::thread::sleep(wait);
        if let Some(Some((_, pacer))) = paced.as_deref_mut() {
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
        assert_eq!(mode_of(None, None), Mode::EvenWithFsr);
        assert_eq!(mode_of(None, Some("1")), Mode::Even);
        assert_eq!(mode_of(None, Some(" 1 ")), Mode::Even);
        assert_eq!(mode_of(None, Some("0")), Mode::Off);
        assert_eq!(mode_of(None, Some("2")), Mode::EvenWithFsr);
        assert_eq!(mode_of(Some("adaptive"), None), Mode::Adaptive);
        // The launcher's even pacing switch does not undo a pacing chosen by name.
        assert_eq!(mode_of(Some("adaptive"), Some("1")), Mode::Adaptive);
        assert_eq!(mode_of(Some("off"), Some("1")), Mode::Off);
        assert_eq!(mode_of(Some("even"), Some("0")), Mode::Even);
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

    /// The title's flips under the clock (ticks of `TITLE_US`, a missed tick taken at once, as
    /// [`wait`] does), with or without the adaptive pacer. The title makes each frame on one
    /// thread (`make`, begun when the frame before was taken) and submits it on another (`own`),
    /// which then waits for the flip. Returns the times between flips, in microseconds.
    fn flips(paced: bool, frames: usize, make: impl Fn(usize) -> u64, own: u64) -> Vec<u64> {
        const TITLE_US: u64 = 16_667;
        let start = Instant::now();
        let at = |us: u64| start + Duration::from_micros(us);
        let mut pacer = framepace::Pacer::default();
        let (mut took, mut went, mut last) = (0u64, 0u64, 0u64);
        let limit = Duration::from_millis(100);
        let mut gaps = Vec::with_capacity(frames);
        for i in 0..frames {
            let handed = took + make(i);
            took = went.max(handed);
            let came = took + own;
            let mut tick = (came / TITLE_US + 1).max(last + 1);
            let mut wait = Duration::from_micros(tick * TITLE_US - came);
            if tick > last + 1 {
                tick -= 1;
                wait = Duration::ZERO;
            }
            if paced {
                wait = held_wait(wait, pacer.arrived(at(came), TITLE_US as u32), limit);
            }
            let goes = came + wait.as_micros() as u64;
            if paced {
                pacer.released(at(goes));
            }
            last = tick;
            gaps.push(goes - went);
            went = goes;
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
}
