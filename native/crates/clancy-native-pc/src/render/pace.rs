//! When the engine's frames begin and its pictures may be shown (`docs/PC_RENDER.md`, "Pace").
//!
//! The engine tells its device how long a frame is to be and then waits for events: the beginning of the next frame, which it only looks at and
//! goes on without, and the turn of the screen's picture, for which it does wait before each present. That holds it to its rate. Here one clock
//! stands for all of them. It ticks once in the length of a frame, counted from its start, so that being late once does not add up; and an event
//! happens once a tick, so no two waits for the same one end on one tick.
//!
//! Where a limit holds the pictures most of that wait comes before the tick that makes them ([`super::before_input`]).
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What a wait of the engine's is for: that one counts its frames.
const FRAME: u32 = 0;
/// The place of the turn of the screen's picture, which is waited for before each present.
const TURN: usize = 2;
/// The engine begins its frame although the wait's time was up.
const BEGINS_ANYWAY: u32 = 2;
/// The shortest frame the engine asks for.
const SIXTIETH: Duration = Duration::from_micros(16_667);
/// Windows wakes a thread somewhat late: the end of a wait is not slept.
const AWAKE: Duration = Duration::from_micros(1500);
/// While more than this is left of a wait, it is looked every so often whether the player is back ([`super::idle`]).
const LONG: Duration = Duration::from_millis(40);
const LOOK: Duration = Duration::from_millis(8);

/// How long a frame is now, in microseconds, as our clock has it (0: it has not said).
static NOW: AtomicU64 = AtomicU64::new(0);

/// The length of a frame at the limit that holds now.
pub(super) fn now() -> Duration {
    match NOW.load(Relaxed) {
        0 => SIXTIETH,
        us => Duration::from_micros(us),
    }
}

/// How long a frame is when the engine asks for `asked` and is to make at most `cap` of them a second: what the limit in its settings says, if that
/// is known. What it asks for does not follow that limit: it is whole refreshes of a screen of 60, and the engine asks before it takes over new
/// settings, so for the limit it had before (30 stayed 30 when the player chose 60, and 30 after "unlimited" was not held). For anything else, a
/// film say, it never asked for another length in the logs of 1,488 starts.
fn length(asked: Duration, cap: Option<u32>) -> Duration {
    cap.filter(|&c| c > 0).map_or(asked, |c| Duration::from_secs(1) / c)
}

struct Clock {
    asked: Duration,
    /// The length of a frame now, since when, and the tick that was then.
    every: Duration,
    since: Instant,
    first: u64,
    /// The tick the last wait for each event ended on.
    last: [u64; 3],
}

impl Clock {
    /// Frames are `every` long from `now` on.
    fn set(&mut self, every: Duration, now: Instant) {
        // (Ticks only count up.)
        let first = self.last.into_iter().max().unwrap_or(0);
        NOW.store(every.as_micros() as u64, Relaxed);
        (self.every, self.since, self.first) = (every, now, first);
    }

    /// The tick a wait for `event` that begins `now` and lasts `limit` at the most is to end on, and how long that takes. (Longer than `limit`: its
    /// time is up first.)
    fn next(&self, event: usize, limit: Duration, now: Instant) -> (u64, Duration) {
        let (gone, every) = (now.saturating_duration_since(self.since).as_nanos(), self.every.as_nanos().max(1));
        let last = self.last[event];
        let tick = (self.first + (gone / every) as u64 + 1).max(last + 1);
        let left = Duration::from_nanos((u128::from(tick - self.first) * every).saturating_sub(gone) as u64);
        // What has happened since the last wait for it ended is not waited for again: a frame that took longer than a tick goes on at once. (Not
        // for a wait that only looks.)
        if limit >= left && tick > last + 1 { (tick - 1, Duration::ZERO) } else { (tick, left) }
    }
}

/// See the module.
pub(super) struct Pace {
    clock: Mutex<Clock>,
    /// The most frames a second there are to be.
    cap: fn() -> Option<u32>,
    /// Is told that a frame begins, with the length it should have, and says its number.
    begins: fn(Duration) -> u64,
    /// Waits that ended with their event, of them at once, and with their time; microseconds slept.
    counts: [AtomicU64; 4],
}

impl Pace {
    pub(super) fn new(cap: fn() -> Option<u32>, begins: fn(Duration) -> u64) -> Pace {
        let clock = Clock { asked: SIXTIETH, every: SIXTIETH, since: Instant::now(), first: 0, last: [0; 3] };
        Pace { clock: Mutex::new(clock), cap, begins, counts: Default::default() }
    }

    fn clock(&self) -> std::sync::MutexGuard<'_, Clock> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The engine wants frames of so many microseconds (0: as it likes).
    pub(super) fn set(&self, microseconds: u32) {
        let asked = if microseconds == 0 { SIXTIETH } else { Duration::from_micros(microseconds.into()) };
        let every = length(asked, (self.cap)());
        {
            let mut c = self.clock();
            c.asked = asked;
            c.set(every, Instant::now());
        }
        tracing::info!("PC renderer: the engine wants a frame every {microseconds} microseconds; it gets one every {every:?}");
    }

    /// Waits for an event, `milliseconds` at the most. Whether it came, and the number of the frame that begins with it.
    pub(super) fn wait(&self, event: u32, milliseconds: u32, how: u32) -> (bool, Option<u64>) {
        let place = (event as usize).min(TURN);
        let limit = Duration::from_millis(milliseconds.into());
        let (tick, left, every) = {
            let mut c = self.clock();
            let now = Instant::now();
            // (The player may have changed it.)
            let every = length(c.asked, (self.cap)());
            if every != c.every {
                c.set(every, now);
            }
            let (tick, left) = c.next(place, limit, now);
            (tick, left, every)
        };
        let came = left <= limit;
        let slept = left.min(limit);
        sleep(slept);
        if came {
            let mut c = self.clock();
            c.last[place] = c.last[place].max(tick);
            drop(c);
            if place == TURN && limit >= every {
                super::before_input::turn(every, left);
            }
        }
        let [with, at_once, without, time] = &self.counts;
        if came { with } else { without }.fetch_add(1, Relaxed);
        at_once.fetch_add((came && left.is_zero()).into(), Relaxed);
        time.fetch_add(slept.as_micros() as u64, Relaxed);
        let begins = event == FRAME && (came || how & BEGINS_ANYWAY != 0);
        (came, begins.then(|| (self.begins)(every)))
    }

    pub(super) fn line(&self) -> String {
        let (asked, every) = {
            let c = self.clock();
            (c.asked, c.every)
        };
        let [with, at_once, without, time] = self.counts.each_ref().map(|c| c.load(Relaxed));
        format!("pace: a frame every {every:?} (the engine asks for {asked:?}); {with} waits for an event, {at_once} of them over at once, {without} that only looked; slept {} ms in all; {}", time / 1000, super::before_input::line())
    }
}

/// (Also the wait before a tick.)
pub(super) fn sleep(time: Duration) {
    if time.is_zero() {
        return;
    }
    let until = Instant::now() + time;
    // (A long wait is one while nobody plays, or for a film: whoever touches something then is not kept waiting.)
    while until.saturating_duration_since(Instant::now()) > LONG {
        std::thread::sleep(LOOK);
        if super::idle::stirs() {
            return;
        }
    }
    let time = until.saturating_duration_since(Instant::now());
    if let Some(most) = time.checked_sub(AWAKE) {
        std::thread::sleep(most);
    }
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::super::before_input::{Beat, spare};
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_frame_is_as_long_as_the_engine_and_the_player_want() {
        let of = |us, cap| length(Duration::from_micros(us), cap).as_micros();
        assert_eq!([None, Some(0), Some(60), Some(240), Some(40), Some(30)].map(|cap| of(16_667, cap)), [16_667, 16_667, 16_666, 4_166, 25_000, 33_333]);
        // Shorter than its shortest is no shorter than the player's.
        assert_eq!((of(8_333, None), of(8_333, Some(60))), (8_333, 16_666));
        // It asks for what the limit before says: 30 and then 60, 40 or none; 20 and then 30; none and then 30.
        assert_eq!([None, Some(60), Some(40), Some(1000), Some(20)].map(|cap| of(33_333, cap)), [33_333, 16_666, 25_000, 1_000, 50_000]);
        assert_eq!((of(50_000, Some(30)), of(16_667, Some(30))), (33_333, 33_333));
    }

    #[test]
    fn an_event_happens_once_a_tick_and_lateness_does_not_add_up() {
        let start = Instant::now();
        let mut c = Clock { asked: SIXTIETH, every: 10 * MS, since: start, first: 0, last: [0; 3] };
        let ever = 1000 * MS;
        assert_eq!(c.next(2, ever, start + 3 * MS), (1, 7 * MS));
        c.last[2] = 1;
        // Woken a little early: the next one is a tick later all the same. Another event has its own.
        assert_eq!(c.next(2, ever, start + 9 * MS), (2, 11 * MS));
        assert_eq!(c.next(0, ever, start + 9 * MS), (1, MS));
        // A little late: the wait is shorter by that.
        assert_eq!(c.next(2, ever, start + 12 * MS), (2, 8 * MS));
        // Late by more than a tick: over at once, on the tick that passed; and then in step again.
        assert_eq!(c.next(2, ever, start + 34 * MS), (3, Duration::ZERO));
        c.last[2] = 3;
        assert_eq!(c.next(2, ever, start + 34 * MS), (4, 6 * MS));
        // One that only looks finds nothing unless the tick is that near.
        assert_eq!(c.next(0, Duration::ZERO, start + 34 * MS), (4, 6 * MS));
        // Frames of another length count on from the last tick.
        c.set(20 * MS, start + 50 * MS);
        assert_eq!(c.next(2, ever, start + 55 * MS), (4, 15 * MS));
        assert_eq!(c.next(0, ever, start + 55 * MS), (3, Duration::ZERO));
    }

    /// The engine under a limit: the tick's thread, the one that draws and a card, each a frame at a time, and pictures that wait for the clock's turn.
    struct Limited {
        start: Instant,
        clock: Clock,
        beat: Beat,
        /// When each of the three is free, in microseconds.
        free: [u64; 3],
        began: Vec<u64>,
        shown: Vec<u64>,
        /// What pictures waited for their turn, and when: those no tick has heard of yet.
        told: Vec<(u64, u64, Duration)>,
    }

    impl Limited {
        fn new() -> Limited {
            let start = Instant::now();
            let clock = Clock { asked: SIXTIETH, every: SIXTIETH, since: start, first: 0, last: [0; 3] };
            Limited { start, clock, beat: Beat::new(Duration::ZERO), free: [0; 3], began: Vec::new(), shown: Vec::new(), told: Vec::new() }
        }

        fn frame(&mut self, [tick, draw, card]: [u64; 3], every: u64, before_input: bool) {
            let (start, us) = (self.start, Duration::from_micros);
            let ready = self.free[0];
            let beat = &mut self.beat;
            self.told.retain(|&(at, every, left)| {
                if at <= ready {
                    beat.turn(us(every), left);
                }
                at > ready
            });
            let until = self.beat.tick(start + us(ready)).filter(|_| before_input);
            let began = until.map_or(ready, |until| (until - start).as_micros() as u64);
            // It hands its frame over once the thread that draws is done with the one before, and the card takes one more than it works on.
            let built = (began + tick).max(self.free[1]);
            let drawn = (built + draw).max(self.free[2]);
            if self.clock.every != us(every) {
                self.clock.set(us(every), start + us(drawn));
            }
            let (turn, left) = self.clock.next(TURN, 1000 * MS, start + us(drawn));
            self.clock.last[TURN] = turn;
            self.told.push((drawn, every, left));
            let shown = drawn + left.as_micros() as u64;
            self.free = [built, shown, shown.max(self.free[2]) + card];
            self.began.push(began);
            self.shown.push(shown);
        }

        fn apart(&self) -> Vec<u64> {
            self.shown.windows(2).map(|w| w[1] - w[0]).collect()
        }

        /// From the input to the picture's turn, and from one of those to the next: on average, over the last `n`.
        fn lately(&self, n: usize) -> (u64, u64) {
            let from = self.shown.len() - n;
            let age = (from..self.shown.len()).map(|i| self.shown[i] - self.began[i]).sum::<u64>() / n as u64;
            (age, (self.shown[self.shown.len() - 1] - self.shown[from - 1]) / n as u64)
        }
    }

    #[test]
    fn a_limit_is_waited_for_before_the_input_and_keeps_its_rate() {
        for every in [16_667, 25_000, 33_333] {
            let [old, new] = [false, true].map(|before_input| {
                let mut all = Limited::new();
                (0..600).for_each(|i| all.frame([5_000 + i * 7919 % 800, 4_000 + i * 104_729 % 800, 6_000], every, before_input));
                let apart = all.apart();
                assert!(apart[200..].iter().all(|a| a.abs_diff(every) <= 10), "{every} {before_input}: {:?}", apart[200..].iter().max());
                all.lately(300)
            });
            // The work, what is spared, and what the work differs by.
            assert!(new.0 < 9_000 + 1_600 + spare(Duration::from_micros(every)).as_micros() as u64 + 1_500, "{every}: {old:?} {new:?}");
            assert!(new.0 + every / 3 < old.0, "{every}: {old:?} {new:?}");
        }
    }

    #[test]
    fn where_the_card_or_the_processor_is_the_limit_no_tick_waits() {
        for work in [[9_000, 6_000, 21_000], [21_000, 6_000, 9_000], [6_000, 21_000, 9_000]] {
            let [old, new] = [false, true].map(|before_input| {
                let mut all = Limited::new();
                (0..400).for_each(|_| all.frame(work, 16_667, before_input));
                (all.began, all.shown)
            });
            assert_eq!(old, new, "{work:?}");
        }
        // It gets heavy under a limit that held, and light again: no frame is lost to the beat of before.
        let (mut all, mut free) = (Limited::new(), Limited::new());
        for card in [6_000, 24_000, 6_000, 24_000] {
            for _ in 0..200 {
                all.frame([5_000, 4_000, card], 16_667, true);
                free.frame([5_000, 4_000, card], 16_667, false);
            }
            assert!(all.lately(100).1.abs_diff(free.lately(100).1) <= 20, "{card}: {:?} {:?}", all.lately(100), free.lately(100));
        }
    }

    #[test]
    fn a_long_tick_and_another_limit_cost_no_more_than_themselves() {
        let mut all = Limited::new();
        for i in 0..900 {
            all.frame([if i == 300 { 45_000 } else { 5_000 }, 4_000, 6_000], if i < 600 { 25_000 } else { 16_667 }, true);
        }
        let apart = all.apart();
        assert!(apart[320..590].iter().all(|a| a.abs_diff(25_000) <= 10), "{:?}", &apart[298..312]);
        assert_eq!(apart[299..320].iter().filter(|&&a| a > 27_000).count(), 1, "the long one's own: {:?}", &apart[298..312]);
        assert!(apart[610..].iter().all(|a| a.abs_diff(16_667) <= 10), "{:?}", &apart[598..615]);
    }

    #[test]
    fn a_frame_is_counted_where_it_begins() {
        static BEGAN: AtomicU64 = AtomicU64::new(0);
        let p = Pace::new(|| Some(200), |every| {
            assert_eq!(every, 5 * MS);
            BEGAN.fetch_add(1, Relaxed) + 1
        });
        p.set(16_667);
        // The engine's loop: it looks whether its frame may begin and begins it, and waits for the turn of the picture.
        let began = Instant::now();
        for n in 1..=10 {
            assert_eq!(p.wait(FRAME, 0, BEGINS_ANYWAY).1, Some(n));
            assert_eq!(p.wait(2, u32::MAX, 0), (true, None));
        }
        let took = began.elapsed();
        assert!(took >= 49 * MS && took < 90 * MS, "{took:?}");
        // One that only looks, and does not begin it.
        assert_eq!(p.wait(FRAME, 0, 0), (false, None));
        assert_eq!(BEGAN.load(Relaxed), 10);
        // And one that waits for it.
        assert_eq!(p.wait(FRAME, u32::MAX, 0), (true, Some(11)));
    }
}
