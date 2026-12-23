//! A line in the log for a frame that took far longer than the frames before it (1.9): when a
//! player says the game stutters, the log says when, how long, and what the card's memory and
//! frame generation were at that moment, and how long the title's threads stood at pipelines
//! being made in it, with the pipelines made meanwhile (1.11), how busy the processors were with
//! this process and with every program, the page faults and the storage requests ([`Moment`]).
//! `CLANCY_HITCH_MS` is how long a frame must take to be told (65 ms unless set; 0: none told).

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// The frames before one that its own time is set against.
const BEFORE: usize = 30;
/// At least this many of them, or nothing is told (the first frames, after a line was logged).
const FEWEST: usize = 10;
/// Lines told at most this often (a burst of long frames is one line, with a count).
const APART_MS: u64 = 1000;

fn threshold_ms() -> u32 {
    static MS: OnceLock<u32> = OnceLock::new();
    *MS.get_or_init(|| std::env::var("CLANCY_HITCH_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(65))
}

/// The median of the frames before (in microseconds) where `gap` is a hitch at `threshold_ms`:
/// as long as the threshold at least, and over twice that median (a loading screen, or a game
/// that is slow throughout, is not a hitch). Until 2.0.1 the median had to be under half the
/// threshold, so a game at under 31 fps had none told: one player's had several frames over
/// 100 ms in most stretches of 5 s, at a median of 36 ms.
pub(crate) fn hitch(gap: u32, before: &[u32], threshold_ms: u32) -> Option<u32> {
    if threshold_ms == 0 || gap < threshold_ms * 1000 || before.len() < FEWEST {
        return None;
    }
    let mut sorted = before.to_vec();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    (u64::from(median) * 2 < u64::from(gap)).then_some(median)
}

/// The pipelines' part of a frame: the title's threads' time at pipelines being made, for the
/// waits that ended in it (a wait is counted whole in the frame it ends in; us, summed over
/// threads), and the pipelines created meanwhile, by any thread.
pub(crate) fn pipelines_part(waited_us: u64, made: u64) -> String {
    if waited_us == 0 && made == 0 {
        return "no pipeline waited for or made in it".to_owned();
    }
    format!("the title's threads stood {:.0} ms at pipelines being made in it, {made} made meanwhile", waited_us as f64 / 1e3)
}

/// The counts at a present that a long frame's line takes the change of.
#[derive(Clone, Copy, Default)]
struct Moment {
    /// Processor time of this process, and of every program (idle left out), us over all
    /// processors.
    ours_us: u64,
    all_us: u64,
    faults: u64,
    /// Storage requests ended, and the bytes they asked of files (from the disk or kept in memory).
    storage: [u64; 2],
}

impl Moment {
    /// Three questions to the system, a few microseconds in all (`the_moments_cost`).
    fn now() -> Moment {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes};
        let us = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) / 10;
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut own = [zero; 4];
        let [created, exited, kernel, user] = &mut own;
        // SAFETY: our own process and four valid out pointers. Zeroes stand where it fails.
        unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
        let mut every = [zero; 3];
        let [idle, every_kernel, every_user] = &mut every;
        // SAFETY: three valid out pointers.
        unsafe { GetSystemTimes(idle, every_kernel, every_user) };
        let mut memory =
            PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        // SAFETY: our own process and a structure of the size it names.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.cb) };
        Moment {
            ours_us: us(own[2]) + us(own[3]),
            // The system's kernel time counts the idle time too.
            all_us: (us(every[1]) + us(every[2])).saturating_sub(us(every[0])),
            faults: u64::from(memory.PageFaultCount),
            storage: crate::streamwait::storage_ended(),
        }
    }

    /// What happened from `before` to this moment, `gap` microseconds later, with the storage
    /// requests `waiting` for a worker now. The times move by the system's tick (16 ms at most),
    /// so the busy processors are rough on a frame of some tens of milliseconds. `processors` are
    /// the PC's, not only those the process may run on: other programs run on all of them.
    fn part(&self, before: &Moment, gap: u32, processors: usize, waiting: u64) -> String {
        let busy = |now: u64, then: u64| (now.saturating_sub(then) as f64 / f64::from(gap.max(1))).min(processors as f64);
        format!(
            "of {processors} processors about {:.1} busy with this process and {:.1} with every program; {} page faults; \
             {} storage requests done ({:.1} MB asked of files), {waiting} waiting",
            busy(self.ours_us, before.ours_us),
            busy(self.all_us, before.all_us),
            // The system's count is of 32 bits.
            (self.faults as u32).wrapping_sub(before.faults as u32),
            self.storage[0].saturating_sub(before.storage[0]),
            self.storage[1].saturating_sub(before.storage[1]) as f64 / f64::from(1 << 20),
        )
    }
}

/// Calls to the driver since the last present that took [`SLOW_US`] or more, of those timed
/// ([`DriverCall`]: most of those that make memory, submissions, memory priorities; not every
/// one): what, how many, us. Each is counted whole in the frame it ends in.
static SLOW: Mutex<Vec<(String, u32, u64)>> = Mutex::new(Vec::new());
/// A quicker call is not noted: it takes no lock and no text.
const SLOW_US: u64 = 1_000;
/// Threads' time waiting for the card to finish submissions, us, since the start. Not the
/// relay's: waiting for the card is what that thread does, and who waits behind it is counted.
static CARD_WAIT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// This thread is in a [`DriverCall`].
    static IN_CALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Times one call to the driver (`what`), from here to its drop. One made inside another on the
/// same thread (a creation and its try again) is the outer one's time, counted once.
pub(crate) struct DriverCall<'a> {
    what: &'a str,
    /// `None` inside another.
    began: Option<Instant>,
}

impl<'a> DriverCall<'a> {
    pub(crate) fn of(what: &'a str) -> Self {
        Self { what, began: (!IN_CALL.replace(true)).then(Instant::now) }
    }
}

impl Drop for DriverCall<'_> {
    fn drop(&mut self) {
        let Some(began) = self.began else { return };
        IN_CALL.set(false);
        let us = began.elapsed().as_micros() as u64;
        if us >= SLOW_US && threshold_ms() != 0 {
            add_slow(&mut SLOW.lock().unwrap_or_else(|e| e.into_inner()), self.what, us);
        }
    }
}

fn add_slow(slow: &mut Vec<(String, u32, u64)>, what: &str, us: u64) {
    match slow.iter_mut().find(|s| s.0 == what) {
        Some(s) => (s.1, s.2) = (s.1 + 1, s.2 + us),
        None => slow.push((what.to_owned(), 1, us)),
    }
}

/// A thread waited `us` for the card to finish submissions.
pub(crate) fn waited_for_card(us: u64) {
    CARD_WAIT.fetch_add(us, Relaxed);
}

/// The driver's part of a frame: the slow calls to it, the longest first, summed over
/// threads, and the threads' wait for the card (us).
fn driver_part(mut slow: Vec<(String, u32, u64)>, card_us: u64) -> String {
    slow.sort_by_key(|s| std::cmp::Reverse(s.2));
    let made = if slow.is_empty() {
        "no slow call to the driver among those timed".to_owned()
    } else {
        let all: u64 = slow.iter().map(|s| s.2).sum();
        let each: Vec<String> = slow.iter().take(5).map(|(what, n, us)| format!("{what} {:.0} ms in {n}", *us as f64 / 1e3)).collect();
        format!("slow calls to the driver {:.0} ms over the threads ({})", all as f64 / 1e3, each.join(", "))
    };
    format!("{made}; threads waited {:.0} ms for the card", card_us as f64 / 1e3)
}

/// The counts at the last present.
static MOMENT: Mutex<Option<Moment>> = Mutex::new(None);

/// Title threads' time at pipelines being made (us) and pipelines made, at the last present.
static PIPES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Called with the time between presents just measured (the last of `times`, in microseconds).
pub(crate) fn presented(times: &[u32]) {
    if threshold_ms() == 0 {
        return;
    }
    let moment = Moment::now();
    let before_moment = MOMENT.lock().unwrap_or_else(|e| e.into_inner()).replace(moment);
    let (waited, made) = crate::pipeline::waited_and_made();
    let pipes = (waited.saturating_sub(PIPES[0].swap(waited, Relaxed)), made.saturating_sub(PIPES[1].swap(made, Relaxed)));
    // Taken at every present: a long frame's line has its own alone.
    let slow = std::mem::take(&mut *SLOW.lock().unwrap_or_else(|e| e.into_inner()));
    static CARD: AtomicU64 = AtomicU64::new(0);
    let card = CARD_WAIT.load(Relaxed);
    let card = card.saturating_sub(CARD.swap(card, Relaxed));
    let Some((&gap, rest)) = times.split_last() else { return };
    let before = &rest[rest.len().saturating_sub(BEFORE)..];
    let Some(median) = hitch(gap, before, threshold_ms()) else { return };
    static START: OnceLock<Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + APART_MS;
    let last = LAST.load(Relaxed);
    if last != 0 && now - last < APART_MS {
        HELD.fetch_add(1, Relaxed);
        return;
    }
    LAST.store(now, Relaxed);
    let held = HELD.swap(0, Relaxed);
    let memory = crate::cardmem::figures().map_or_else(|| "unknown".to_owned(), |f| format!("{} of {} MB", f.used >> 20, f.budget >> 20));
    // XeSS generates in its own swap chain, not by the layer's switch.
    let generated = crate::dlssfg::generated_each().max(crate::xefg::generated_each());
    let rest = before_moment.map_or_else(String::new, |then| {
        // SAFETY: no arguments but the constant for every group.
        let every = unsafe {
            use windows_sys::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount};
            GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)
        };
        let processors = (every as usize).max(clancy_core::processors::usable());
        format!("{}; ", moment.part(&then, gap, processors, crate::streamwait::storage_waiting_now()))
    });
    tracing::warn!(
        "hitch: a frame of {:.0} ms where the {} before ran at {:.1} ms (median); the card's memory {memory}; frame \
         generation {}; {}; {}; {rest}frame {}{}",
        f64::from(gap) / 1e3,
        before.len(),
        f64::from(median) / 1e3,
        if generated == 0 { "off".to_owned() } else { format!("{generated} generated to each") },
        pipelines_part(pipes.0, pipes.1),
        driver_part(slow, card),
        crate::frame::current(),
        if held > 0 { format!(" ({held} more since the last such line, not told)") } else { String::new() },
    );
}

#[cfg(test)]
mod tests {
    use super::{DriverCall, Moment, add_slow, hitch, driver_part, pipelines_part};

    #[test]
    fn a_hitch_says_its_pipeline_waits() {
        assert_eq!(pipelines_part(0, 0), "no pipeline waited for or made in it");
        assert_eq!(
            pipelines_part(1_204_600, 37),
            "the title's threads stood 1205 ms at pipelines being made in it, 37 made meanwhile"
        );
        assert_eq!(pipelines_part(0, 3), "the title's threads stood 0 ms at pipelines being made in it, 3 made meanwhile");
    }

    #[test]
    fn a_hitch_says_what_the_driver_took() {
        let mut slow = Vec::new();
        for (what, us) in [("a card buffer", 4_000), ("a host texture", 30_000), ("a card buffer", 5_000)] {
            add_slow(&mut slow, what, us);
        }
        assert_eq!(
            driver_part(slow, 12_300),
            "slow calls to the driver 39 ms over the threads (a host texture 30 ms in 1, a card buffer 9 ms in 2); threads \
             waited 12 ms for the card"
        );
        assert_eq!(driver_part(Vec::new(), 0), "no slow call to the driver among those timed; threads waited 0 ms for the card");
    }

    /// (Not by [`SLOW`]: another test's present empties it.)
    #[test]
    fn a_driver_call_inside_another_is_not_timed_again() {
        for _ in 0..2 {
            let outer = DriverCall::of("outer");
            assert!(outer.began.is_some());
            for _ in 0..2 {
                assert!(DriverCall::of("inner").began.is_none());
            }
        }
        assert!(DriverCall::of("alone").began.is_some(), "timed again once the outer one ended");
    }

    #[test]
    fn only_a_long_frame_among_quick_ones_is_a_hitch() {
        let smooth = [16_700u32; 30];
        assert_eq!(hitch(90_000, &smooth, 65), Some(16_700));
        assert_eq!(hitch(50_000, &smooth, 65), None, "under the threshold");
        assert_eq!(hitch(90_000, &smooth[..5], 65), None, "too few frames before it");
        assert_eq!(hitch(90_000, &[50_000u32; 30], 65), None, "slow throughout: not a hitch");
        assert_eq!(hitch(130_000, &[36_000u32; 30], 65), Some(36_000), "a freeze in a game at 28 fps");
        assert_eq!(hitch(u32::MAX, &[u32::MAX; 30], 65), None);
        assert_eq!(hitch(900_000, &smooth, 0), None, "0: off");
    }

    #[test]
    fn a_hitch_says_what_the_pc_did_in_it() {
        let then = Moment { ours_us: 1_000_000, all_us: 5_000_000, faults: u64::from(u32::MAX) - 1, storage: [10, 0] };
        let now = Moment { ours_us: 1_600_000, all_us: 5_950_000, faults: 298, storage: [30, 3 << 20] };
        assert_eq!(
            now.part(&then, 100_000, 12, 7),
            "of 12 processors about 6.0 busy with this process and 9.5 with every program; 300 page faults; 20 storage \
             requests done (3.0 MB asked of files), 7 waiting"
        );
        // No more than there are, whatever the system's tick adds; a count that went back is none.
        assert!(now.part(&then, 1_000, 12, 0).starts_with("of 12 processors about 12.0 busy with this process and 12.0"));
        assert!(then.part(&now, 100_000, 12, 0).starts_with("of 12 processors about 0.0 busy with this process and 0.0"));
    }

    /// What a present pays for the counts. By hand: `cargo test --release -p clancy-gpu --lib the_moments_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn the_moments_cost() {
        let began = std::time::Instant::now();
        for _ in 0..2000 {
            std::hint::black_box(Moment::now());
        }
        println!("{:.2} us each", began.elapsed().as_secs_f64() * 1e6 / 2000.0);
    }
}
