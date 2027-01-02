//! A limit of frames a second is waited for before a tick reads its input, not when its picture is done (`docs/PC_RENDER.md`, "Pace").
//!
//! A picture that waits for its turn ([`super::pace`]) was made of what the player did before that wait, and the pictures behind it wait in turn. So where
//! the limit holds them, ticks begin later by what the pictures wait: a frame's length after one another, and only a little is left for the turn itself
//! ([`spare`]), which makes up for a tick or a drawing that takes longer than the one before. Nothing waits here where the card or the processor is the
//! limit, for then pictures do not wait for their turn.
//!
//! Where our own reckoning for the card or Intel's latency library holds the ticks ([`super::reflex`]) this rests: only one of them may. Neither Reflex nor
//! Streamline is told of the limit here. `CLANCY_NATIVE_LIMIT_BEFORE_INPUT=0`: all of it is waited for at the turn.
//! (Origin: NOTICE.md.)
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const SWITCH: &str = "CLANCY_NATIVE_LIMIT_BEFORE_INPUT";
static ON: LazyLock<bool> = LazyLock::new(|| super::stays_on(SWITCH));

/// So many turns are looked at before the ticks are moved, and so many passed over after that: their ticks had begun before it.
const ROUND: usize = 6;
const PASS: usize = 4;
/// The shortest wait for a turn is near enough to what is spared by this.
const NEAR: Duration = Duration::from_micros(250);
/// A game that rests (`idle.rs`) is not held here: its frames are longer than this.
const RESTS: Duration = Duration::from_millis(50);

/// What is left of the wait for a turn with frames `every` long.
pub(super) fn spare(every: Duration) -> Duration {
    (every / 8).clamp(Duration::from_millis(2), Duration::from_millis(4))
}

/// When ticks begin under a limit.
pub(super) struct Beat {
    every: Duration,
    /// What the last pictures waited for their turn, how many were seen, and how many are still passed over.
    waits: [Duration; ROUND],
    seen: usize,
    pass: usize,
    /// The limit holds the pictures, and ticks keep a beat.
    holds: bool,
    last: Option<Instant>,
}

impl Beat {
    pub(super) const fn new(every: Duration) -> Beat {
        Beat { every, waits: [Duration::ZERO; ROUND], seen: 0, pass: 0, holds: false, last: None }
    }

    /// A picture waits `left` for its turn, with frames `every` long.
    pub(super) fn turn(&mut self, every: Duration, left: Duration) {
        if every != self.every {
            *self = Beat::new(every);
        }
        if self.pass > 0 {
            self.pass -= 1;
            return;
        }
        self.waits[self.seen % ROUND] = left;
        // (It only counts whether there were enough, and where the next one goes.)
        self.seen = if self.seen + 1 == 2 * ROUND { ROUND } else { self.seen + 1 };
    }

    /// How much later, or sooner, than a frame after the one before the next tick is to begin: half of what is waited too long at a time, and all of what is
    /// too short.
    fn moved(&mut self) -> (Duration, Duration) {
        let none = (Duration::ZERO, Duration::ZERO);
        if self.seen < ROUND {
            return none;
        }
        if self.waits.iter().filter(|w| !w.is_zero()).count() <= ROUND / 2 {
            self.holds = false;
            return none;
        }
        let (least, spare) = (self.waits.iter().min().copied().unwrap_or_default(), spare(self.every));
        let moved = if least > spare + NEAR {
            self.holds = true;
            ((least - spare) / 2, Duration::ZERO)
        } else if self.holds && least + NEAR < spare {
            (Duration::ZERO, spare - least)
        } else {
            return none;
        };
        (self.seen, self.pass) = (0, PASS);
        moved
    }

    /// A tick could begin `now`: until when it waits.
    pub(super) fn tick(&mut self, now: Instant) -> Option<Instant> {
        let Some(last) = self.last else {
            self.last = Some(now);
            return None;
        };
        let (later, sooner) = self.moved();
        if !self.holds {
            self.last = Some(now);
            return None;
        }
        let at = last + (self.every + later).saturating_sub(sooner);
        if at <= now {
            // One that is late leaves the beat to those behind it; by more than a frame, and there is a new one.
            self.last = Some(if now - at < self.every { at } else { now });
            return None;
        }
        let at = at.min(now + self.every);
        self.last = Some(at);
        Some(at)
    }

    /// [`Beat::tick`], if the ticks are to be held here at all. What was seen while they were not says nothing.
    fn until(&mut self, here: bool, now: Instant) -> Option<Instant> {
        if here && self.every <= RESTS {
            return self.tick(now);
        }
        *self = Beat::new(self.every);
        None
    }
}

static BEAT: Mutex<Beat> = Mutex::new(Beat::new(Duration::ZERO));
/// Ticks that were held, and their microseconds in all.
static HELD: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn beat() -> MutexGuard<'static, Beat> {
    BEAT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A picture waits `left` for its turn by the clock of the limit.
pub(super) fn turn(every: Duration, left: Duration) {
    if *ON {
        beat().turn(every, left);
    }
}

/// Before a tick reads its input: waits for what its picture would wait for otherwise, and says how long. `elsewhere`: somebody else holds the ticks for the
/// limit, and two of them would be in each other's way.
pub(super) fn waits(elsewhere: bool) -> Duration {
    if !*ON {
        return Duration::ZERO;
    }
    let now = Instant::now();
    // (Nobody waits for the lock while this sleeps.)
    let until = beat().until(!elsewhere, now);
    let Some(until) = until else { return Duration::ZERO };
    super::pace::sleep(until.saturating_duration_since(Instant::now()));
    let took = now.elapsed();
    HELD[0].fetch_add(1, Relaxed);
    HELD[1].fetch_add(took.as_micros() as u64, Relaxed);
    took
}

/// For the log's line about the pace.
pub(super) fn line() -> String {
    let [ticks, us] = HELD.each_ref().map(|n| n.load(Relaxed));
    format!("{ticks} ticks held before their input, {} ms in all", us / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_beat_begins_anew_where_it_should() {
        let start = Instant::now();
        let holds = || {
            let mut b = Beat { last: Some(start), ..Beat::new(20 * MS) };
            (0..ROUND).for_each(|_| b.turn(20 * MS, 12 * MS));
            b
        };
        // Half of what is over the 2.5 ms that are spared.
        let mut b = holds();
        assert_eq!(b.tick(start + 10 * MS), Some(start + Duration::from_micros(24_750)));
        // Pictures whose ticks had begun do not count, and the beat goes on by frames.
        (0..PASS).for_each(|_| b.turn(20 * MS, 12 * MS));
        assert_eq!((b.seen, b.tick(start + 30 * MS)), (0, Some(start + Duration::from_micros(44_750))));
        // No tick is held for longer than a frame, and one of long ago is no beat.
        assert_eq!(holds().tick(start), Some(start + 20 * MS));
        let mut b = holds();
        assert_eq!((b.tick(start + 500 * MS), b.last), (None, Some(start + 500 * MS)));
        // Another limit, and pictures that come too late for their turn.
        let mut b = holds();
        b.turn(10 * MS, 5 * MS);
        assert_eq!((b.every, b.seen, b.holds, b.tick(start + MS)), (10 * MS, 1, false, None));
        let mut b = holds();
        b.tick(start);
        (0..PASS + ROUND).for_each(|_| b.turn(20 * MS, Duration::ZERO));
        assert_eq!((b.tick(start + 25 * MS), b.holds), (None, false));
        // Somebody else holds them: none waits, and nothing of before counts.
        let mut b = holds();
        assert_eq!((b.until(false, start + 10 * MS), b.seen, b.last), (None, 0, None));
        assert!(holds().until(true, start + 10 * MS).is_some());
        // A game that rests.
        let mut b = Beat { last: Some(start), ..Beat::new(200 * MS) };
        (0..ROUND).for_each(|_| b.turn(200 * MS, 150 * MS));
        assert_eq!(b.until(true, start + 10 * MS), None);
    }

    #[test]
    fn who_is_held_elsewhere_does_not_wait_here() {
        assert_eq!(waits(true), Duration::ZERO);
    }
}
