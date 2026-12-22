//! What the card's memory pressure sent to the PC's memory goes back to the
//! card once the pressure has passed (`CLANCY_MEM_RECOVER`).
//!
//! A host copy of title memory (`crate::shadow`) is made in the card's
//! memory only while the card has room by the layer's budget
//! (`crate::cardmem::may_place`), and in the PC's memory otherwise; a copy
//! stays where it was made for as long as the title uses it. A run that
//! passed four fifths of the budget once (a load, native 4K, another program
//! on the card, a budget the system lowered for a while) kept every copy made
//! then in the PC's memory to its end: the card reads them over the bus each
//! frame, and with the PC's memory full the system pages them, so the frame
//! waits for the disk, and it still does once the memory is back.
//!
//! Here, once the card's use has stayed at or under [`CALM`] of its budget
//! for [`CALM_FOR`], the copies made in the PC's memory for want of room are
//! let go a few at a time ([`Recover`]: at most [`PER_FRAME`] bytes a frame,
//! as a budget a large copy may overdraw and the next frames pay back), each
//! only while the card has room for it by the same rule that placed it, and
//! only where nothing but the table holds it (no list not yet reset, no view
//! slot, no submission comparing it): the same condition under which an idle
//! window is let go (`crate::shadow::let_go_idle`). The next read of that
//! memory makes the copy again, now on the card, and copies title memory
//! into it before the submission that reads it runs: nothing is read late
//! and nothing of the picture changes. A use back over [`HOLD`] of the
//! budget stops it at once, and the calm is waited for again.
//!
//! `CLANCY_MEM_RECOVER=0` (or `off`) leaves every copy where it was made, as
//! before, and has `may_place` go by an AMD driver's budget of 0 as by any
//! other.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::cardmem::Figures;

/// `CLANCY_MEM_RECOVER`: on unless `0` or another word for off. Read once.
pub(crate) fn on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = clancy_core::switch::on_by_default("CLANCY_MEM_RECOVER");
        if !on {
            tracing::info!(
                "card memory: copies placed in the PC's memory for want of room stay there (CLANCY_MEM_RECOVER=0)"
            );
        }
        on
    });
    *ON
}

/// The share of the budget, in thousandths, the use must stay at or under
/// for the calm to count.
pub(crate) const CALM: u64 = 700;
/// The share of the budget, in thousandths, past which a recovery under way
/// stops and the calm is waited for again.
pub(crate) const HOLD: u64 = 750;
/// How long the use must stay calm before copies go back.
pub(crate) const CALM_FOR_MS: u64 = 5_000;
/// The bytes of copies let go a frame (made again on the card at their next
/// read, each copying its bytes then).
pub(crate) const PER_FRAME: u64 = 32 << 20;

/// The use as thousandths of the budget; a budget of 0 is past any line.
fn milli(f: Figures) -> u64 {
    if f.budget == 0 {
        return u64::MAX;
    }
    (u128::from(f.used) * 1000 / u128::from(f.budget)).min(u128::from(u64::MAX)) as u64
}

/// The recovery's state, stepped once a frame ([`Recover::step`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Recover {
    /// When the use last went to [`CALM`] or under, while it has stayed there.
    calm_since: Option<u64>,
    /// Copies are going back.
    active: bool,
    /// The bytes still to let go this frame; below 0 while a large copy's
    /// overdraft is paid back.
    left: i64,
}

impl Recover {
    /// The frame at `now_ms`, with the card's `figures` (`None`: the system
    /// gave none, or an AMD driver's budget of 0): the bytes of copies that
    /// may be let go this frame (0 for none).
    pub(crate) fn step(&mut self, now_ms: u64, figures: Option<Figures>) -> u64 {
        let Some(f) = figures else {
            *self = Recover::default();
            return 0;
        };
        let use_milli = milli(f);
        if self.active {
            if use_milli > HOLD {
                *self = Recover::default();
                return 0;
            }
        } else if use_milli <= CALM {
            let since = *self.calm_since.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) < CALM_FOR_MS {
                return 0;
            }
            self.active = true;
            self.left = 0;
        } else {
            self.calm_since = None;
            return 0;
        }
        self.left = self.left.saturating_add(PER_FRAME as i64).min(PER_FRAME as i64);
        self.left.max(0) as u64
    }

    /// `bytes` of copies were let go this frame.
    pub(crate) fn spent(&mut self, bytes: u64) {
        self.left = self.left.saturating_sub(i64::try_from(bytes).unwrap_or(i64::MAX));
    }

    /// Whether copies are going back.
    pub(crate) fn active(&self) -> bool {
        self.active
    }
}

/// Of a frame's budget `left`, whether a copy of `bytes` may still be let go
/// with `spent` already let go: the first of the frame always (a copy larger
/// than the frame's budget overdraws it), the others while they fit.
pub(crate) fn takes(left: u64, spent: u64, bytes: u64) -> bool {
    left > 0 && (spent == 0 || spent.saturating_add(bytes) <= left)
}

static RECOVER: Mutex<Recover> = Mutex::new(Recover { calm_since: None, active: false, left: 0 });
/// The title's frame last stepped.
static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// Since the last line: copies let go (buffers, windows) and their bytes;
/// copies made in the PC's memory for want of room; and, in all, copies
/// let go.
pub(crate) static COUNT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
pub(crate) const BACK_BUFFERS: usize = 0;
pub(crate) const BACK_WINDOWS: usize = 1;
pub(crate) const BACK_BYTES: usize = 2;
pub(crate) const AWAY: usize = 3;
pub(crate) const AWAY_BYTES: usize = 4;
pub(crate) const BACK_ALL: usize = 5;

/// Once a frame, before a submission starts, on the thread that submits
/// (`crate::host`): steps the recovery and lets go of the copies it allows.
pub(crate) fn tick() {
    if !on() {
        return;
    }
    let frame = crate::frame::current();
    let last = FRAME.load(Relaxed);
    if last == frame || FRAME.compare_exchange(last, frame, Relaxed, Relaxed).is_err() {
        return;
    }
    let Ok(mut r) = RECOVER.try_lock() else { return };
    let was = r.active();
    let left = r.step(crate::host::now_ms(), crate::cardmem::recover_figures());
    if r.active() != was {
        let f = crate::cardmem::recover_figures();
        let (used, budget) = f.map_or((0, 0), |f| (f.used >> 20, f.budget >> 20));
        if r.active() {
            tracing::info!(
                "card memory: the use stayed at or under {}% of the budget for {} s ({used} of {budget} MB): copies \
                 placed in the PC's memory for want of room go back to the card, {} MB a frame at most \
                 (CLANCY_MEM_RECOVER)",
                CALM / 10,
                CALM_FOR_MS / 1000,
                PER_FRAME >> 20
            );
        } else {
            tracing::info!(
                "card memory: the use is back over {}% of the budget ({used} of {budget} MB): copies stay where they \
                 are until it is calm again (CLANCY_MEM_RECOVER)",
                HOLD / 10
            );
        }
    }
    if left == 0 {
        return;
    }
    let spent = crate::shadow::recover(left);
    r.spent(spent);
}

/// The minute's line of the recovery (with the memory line), if anything
/// moved; the counts are since the last call.
pub(crate) fn line() -> Option<String> {
    let c: [u64; 6] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    if c.iter().all(|&n| n == 0) {
        return None;
    }
    let (now, bytes) = crate::shadow::away_alive();
    Some(format!(
        "card memory recovery: {} copies made in the PC's memory for want of room ({} MB); {} let go to be made \
         again on the card ({} buffers, {} windows, {} MB); {} such copies alive now ({} MB)",
        c[AWAY],
        c[AWAY_BYTES] >> 20,
        c[BACK_ALL],
        c[BACK_BUFFERS],
        c[BACK_WINDOWS],
        c[BACK_BYTES] >> 20,
        now,
        bytes >> 20
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn at(used: u64) -> Option<Figures> {
        Some(Figures { budget: 10 * GB, system: 10 * GB, used })
    }

    #[test]
    fn copies_go_back_only_after_the_use_stays_calm_long_enough() {
        let mut r = Recover::default();
        // Past four fifths: nothing, however long.
        for t in (0..60_000).step_by(16) {
            assert_eq!(r.step(t, at(9 * GB)), 0);
        }
        // Calm, but not long enough yet.
        let calm = 60_000;
        assert_eq!(r.step(calm, at(6 * GB)), 0);
        assert_eq!(r.step(calm + CALM_FOR_MS - 1, at(6 * GB)), 0);
        assert!(!r.active());
        // Long enough: a frame's worth.
        assert_eq!(r.step(calm + CALM_FOR_MS, at(6 * GB)), PER_FRAME);
        assert!(r.active());
    }

    #[test]
    fn a_use_over_the_calm_line_starts_the_wait_again() {
        let mut r = Recover::default();
        assert_eq!(r.step(0, at(6 * GB)), 0);
        assert_eq!(r.step(4_000, at(6 * GB)), 0);
        // Between the calm line and the hold line, before the recovery began:
        // the wait starts again.
        assert_eq!(r.step(4_500, at(7 * GB + GB / 5)), 0);
        assert_eq!(r.step(5_000, at(6 * GB)), 0);
        assert_eq!(r.step(9_999, at(6 * GB)), 0);
        assert_eq!(r.step(10_000, at(6 * GB)), PER_FRAME);
    }

    #[test]
    fn under_way_it_goes_on_to_the_hold_line_and_stops_past_it() {
        let mut r = Recover::default();
        r.step(0, at(6 * GB));
        assert_eq!(r.step(CALM_FOR_MS, at(6 * GB)), PER_FRAME);
        // The copies made on the card raise the use: under the hold line it
        // goes on.
        assert_eq!(r.step(CALM_FOR_MS + 16, at(7 * GB + GB / 5)), PER_FRAME);
        // Past it: stopped, and the calm is waited for again.
        assert_eq!(r.step(CALM_FOR_MS + 32, at(7 * GB + 3 * GB / 5)), 0);
        assert!(!r.active());
        assert_eq!(r.step(CALM_FOR_MS + 48, at(6 * GB)), 0);
        assert_eq!(r.step(2 * CALM_FOR_MS + 47, at(6 * GB)), 0);
        assert_eq!(r.step(2 * CALM_FOR_MS + 48, at(6 * GB)), PER_FRAME);
    }

    #[test]
    fn no_figures_or_a_zero_budget_hold_everything_where_it_is() {
        let mut r = Recover::default();
        r.step(0, at(GB));
        assert_eq!(r.step(CALM_FOR_MS, at(GB)), PER_FRAME);
        assert_eq!(r.step(CALM_FOR_MS + 16, None), 0);
        assert!(!r.active());
        let zero = Some(Figures { budget: 0, system: 0, used: GB });
        for t in 0..20 {
            assert_eq!(r.step(t * 1_000, zero), 0);
        }
    }

    #[test]
    fn a_large_copy_overdraws_the_frame_and_the_next_frames_pay_it_back() {
        let mut r = Recover::default();
        r.step(0, at(GB));
        let left = r.step(CALM_FOR_MS, at(GB));
        // The first copy of a frame goes whatever its size; the next only while
        // they fit.
        assert!(takes(left, 0, 3 * PER_FRAME));
        assert!(!takes(left, 3 * PER_FRAME, 1));
        assert!(takes(left, 0, PER_FRAME / 2));
        assert!(takes(left, PER_FRAME / 2, PER_FRAME / 2));
        assert!(!takes(left, PER_FRAME / 2, PER_FRAME / 2 + 1));
        r.spent(3 * PER_FRAME);
        // Two frames pay the overdraft back: nothing goes in them.
        assert_eq!(r.step(CALM_FOR_MS + 16, at(GB)), 0);
        assert_eq!(r.step(CALM_FOR_MS + 32, at(GB)), 0);
        assert!(!takes(0, 0, 1));
        assert_eq!(r.step(CALM_FOR_MS + 48, at(GB)), PER_FRAME);
    }
}
