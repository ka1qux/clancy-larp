//! The tail's bookkeeping: one bit for each unit of 16 bytes, set while the
//! unit is free (as in the title's own bitmap), over the part of the tail
//! opened so far. The tail is opened 4 MiB at a time, when no run asked for
//! fits in what is open, so a search stays short while little is used. A
//! run is looked for from where the last one ended, then from the start.
//! Units come back as the title frees them: a block in parts, or several
//! blocks as one; a unit freed twice is counted once.

/// The bytes of a unit.
pub(crate) const UNIT: usize = 16;

/// The bytes the tail is opened by at a time.
pub(crate) const STEP: usize = 4 << 20;

/// The units of a step.
const STEP_UNITS: usize = STEP / UNIT;

/// The units one word of the bitmap holds.
const WORD: usize = 64;

/// Blocks given from the tail: where it lies, how much of it is open and
/// which of its units are free.
#[derive(Debug)]
pub(crate) struct Overflow {
    /// The tail's first byte.
    start: usize,
    /// The tail's units.
    room: usize,
    /// The units opened so far (from the tail's start).
    opened: usize,
    /// One bit a unit opened, set while the unit is free.
    free: Vec<u64>,
    /// Where the next search starts.
    next: usize,
    /// The units given and not taken back.
    used: usize,
    /// The most units in use at once.
    most: usize,
    /// The blocks given.
    given: u64,
}

impl Overflow {
    /// A tail of `bytes` from `start`, none of it open yet.
    pub(crate) fn new(start: usize, bytes: usize) -> Self {
        Self { start, room: bytes / UNIT, opened: 0, free: Vec::new(), next: 0, used: 0, most: 0, given: 0 }
    }

    /// The tail's first byte and its bytes.
    pub(crate) fn span(&self) -> (usize, usize) {
        (self.start, self.room * UNIT)
    }

    /// The address of a run of `units` free units, now taken, the tail
    /// opened a step at a time while none is found; none for no units, more
    /// than the tail holds, or a tail spent.
    pub(crate) fn give(&mut self, units: usize) -> Option<usize> {
        if units == 0 || units > self.room {
            return None;
        }
        let first = loop {
            if let Some(first) = self.find(units) {
                break first;
            }
            if !self.open() {
                return None;
            }
        };
        self.take(first, units);
        Some(self.start + first * UNIT)
    }

    /// Takes back `units` from `at` (those past the open part left out):
    /// false where `at` is not in the open part.
    pub(crate) fn take_back(&mut self, at: usize, units: usize) -> bool {
        let Some(offset) = at.checked_sub(self.start) else {
            return false;
        };
        let first = offset / UNIT;
        if first >= self.opened {
            return false;
        }
        for unit in first..first.saturating_add(units).min(self.opened) {
            if !self.is_free(unit) {
                self.used -= 1;
                self.free[unit / WORD] |= 1 << (unit % WORD);
            }
        }
        true
    }

    /// The bytes open, those in use and the most in use at once, and the
    /// blocks given.
    pub(crate) fn counts(&self) -> (usize, usize, usize, u64) {
        (self.opened * UNIT, self.used * UNIT, self.most * UNIT, self.given)
    }

    /// Opens the next step of the tail, its units free: false where the
    /// tail is all open.
    fn open(&mut self) -> bool {
        let end = self.opened.saturating_add(STEP_UNITS).min(self.room);
        if end == self.opened {
            return false;
        }
        self.free.resize(end.div_ceil(WORD), 0);
        for unit in self.opened..end {
            self.free[unit / WORD] |= 1 << (unit % WORD);
        }
        self.opened = end;
        true
    }

    fn is_free(&self, unit: usize) -> bool {
        self.free[unit / WORD] >> (unit % WORD) & 1 != 0
    }

    /// Marks `units` from `first` taken, and the next search to start after
    /// them.
    fn take(&mut self, first: usize, units: usize) {
        for unit in first..first + units {
            self.free[unit / WORD] &= !(1 << (unit % WORD));
        }
        self.next = first + units;
        self.used += units;
        self.most = self.most.max(self.used);
        self.given += 1;
    }

    /// The first unit of a run of `units` free units in the open part: from
    /// where the last search ended, else from the start.
    fn find(&self, units: usize) -> Option<usize> {
        let from = self.next.min(self.opened);
        self.run(units, from, self.opened).or_else(|| self.run(units, 0, self.opened))
    }

    /// The first run of `need` free units from `from` that ends by `to`,
    /// a stretch of used or of free units at a time: the zeros or the ones
    /// at the bottom of what is left of a word, so a search costs one step
    /// a stretch, not one a unit. (Units past the open part are never free:
    /// a free stretch ends by `to`.)
    fn run(&self, need: usize, from: usize, to: usize) -> Option<usize> {
        let (mut start, mut unit) = (from, from);
        while unit < to {
            let shift = unit % WORD;
            let rest = self.free[unit / WORD] >> shift;
            let left = WORD - shift;
            if rest & 1 == 0 {
                unit += (rest.trailing_zeros() as usize).min(left);
                start = unit;
            } else {
                unit += (rest.trailing_ones() as usize).min(left);
                if unit - start >= need {
                    return Some(start);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: usize = 0x4000_0000;

    #[test]
    fn nothing_is_open_until_a_block_is_asked_for_then_a_step_at_a_time() {
        let mut o = Overflow::new(AT, 3 * STEP);
        assert_eq!(o.counts(), (0, 0, 0, 0));
        assert_eq!(o.give(4), Some(AT));
        assert_eq!(o.counts(), (STEP, 64, 64, 1));
        // The rest of the first step, then a block that needs the second.
        assert_eq!(o.give(STEP_UNITS - 4), Some(AT + 64));
        assert_eq!(o.give(1), Some(AT + STEP));
        assert_eq!(o.counts().0, 2 * STEP);
        assert_eq!(o.span(), (AT, 3 * STEP));
    }

    #[test]
    fn a_spent_tail_gives_nothing_and_a_block_past_its_size_is_refused() {
        let mut o = Overflow::new(AT, STEP);
        assert_eq!(o.give(0), None);
        assert_eq!(o.give(STEP_UNITS + 1), None);
        assert_eq!(o.give(STEP_UNITS), Some(AT));
        assert_eq!(o.give(1), None, "all of it in use");
        assert!(o.take_back(AT + 16 * 10, 2));
        assert_eq!(o.give(3), None, "two units free, not three");
        assert_eq!(o.give(2), Some(AT + 16 * 10));
    }

    #[test]
    fn units_come_back_in_parts_and_once() {
        let mut o = Overflow::new(AT, STEP);
        let a = o.give(100).unwrap();
        let b = o.give(100).unwrap();
        assert_eq!(b, a + 100 * UNIT);
        assert!(o.take_back(a, 40));
        assert!(o.take_back(a + 40 * UNIT, 60));
        assert_eq!(o.counts().1, 100 * UNIT);
        // Freed twice: counted once.
        assert!(o.take_back(a, 100));
        assert_eq!(o.counts().1, 100 * UNIT);
        // Both at once, as one block.
        assert!(o.take_back(a, 200));
        assert_eq!(o.counts().1, 0);
        assert_eq!(o.counts().2, 200 * UNIT, "the most stays");
    }

    #[test]
    fn a_block_outside_the_open_part_is_not_the_tails() {
        let mut o = Overflow::new(AT, 2 * STEP);
        assert!(!o.take_back(AT, 1), "nothing open yet");
        o.give(1).unwrap();
        assert!(!o.take_back(AT - 16, 1), "before the tail");
        assert!(!o.take_back(AT + STEP, 1), "past the open part");
        // A block reaching past the open part: its open units only.
        assert!(o.take_back(AT, STEP_UNITS + 10));
        assert_eq!(o.counts().1, 0);
    }

    #[test]
    fn the_search_goes_on_from_the_last_block_then_from_the_start() {
        let mut o = Overflow::new(AT, STEP);
        let blocks: Vec<usize> = (0..4).map(|_| o.give(64).unwrap()).collect();
        assert_eq!(blocks, [AT, AT + 1024, AT + 2048, AT + 3072]);
        assert!(o.take_back(blocks[0], 64));
        // Room after the last block first, not the hole at the start.
        assert_eq!(o.give(64), Some(AT + 4096));
        // With the rest taken, the hole at the start.
        let rest = STEP_UNITS - 5 * 64;
        assert_eq!(o.give(rest), Some(AT + 5 * 1024));
        assert_eq!(o.give(64), Some(AT));
        assert_eq!(o.give(1), None);
    }

    #[test]
    fn runs_cross_words_and_skip_words_in_use() {
        let mut o = Overflow::new(AT, STEP);
        // Units 0..=62 used, 63 free, 64..=127 used: a hole of one.
        o.give(128).unwrap();
        assert!(o.take_back(AT + 63 * UNIT, 1));
        assert!(o.take_back(AT + 100 * UNIT, 10));
        o.next = 0;
        assert_eq!(o.give(1), Some(AT + 63 * UNIT));
        o.next = 0;
        assert_eq!(o.give(10), Some(AT + 100 * UNIT));
        // A run of 70 starting inside a word and ending in the next.
        let mut o = Overflow::new(AT, STEP);
        o.give(200).unwrap();
        assert!(o.take_back(AT + 30 * UNIT, 70));
        o.next = 0;
        assert_eq!(o.give(70), Some(AT + 30 * UNIT));
        o.next = 0;
        assert_eq!(o.give(1), Some(AT + 200 * UNIT));
    }

    /// The worst search: a 32 MiB tail all open, every other unit free, a
    /// run of two asked for that is nowhere. Bounded loosely (a debug
    /// build); printed with `--nocapture`.
    #[test]
    fn a_search_through_a_fragmented_tail_is_short() {
        let room = (32 << 20) / UNIT;
        let mut o = Overflow::new(AT, 32 << 20);
        assert_eq!(o.give(room), Some(AT));
        for unit in (0..room).step_by(2) {
            assert!(o.take_back(AT + unit * UNIT, 1));
        }
        let began = std::time::Instant::now();
        assert_eq!(o.give(2), None);
        let took = began.elapsed();
        println!("constant heap tail: a search of {room} units, every other free, {} us", took.as_micros());
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
        // And a run of one is the first free unit.
        assert_eq!(o.give(1), Some(AT));
    }

    #[test]
    fn a_run_at_the_very_end_of_the_tail_is_found() {
        // A tail that is not a whole number of words.
        let mut o = Overflow::new(AT, 100 * UNIT);
        assert_eq!(o.give(99), Some(AT));
        assert_eq!(o.give(1), Some(AT + 99 * UNIT));
        assert_eq!(o.give(1), None);
        assert!(o.take_back(AT + 90 * UNIT, 10));
        assert_eq!(o.give(10), Some(AT + 90 * UNIT));
    }
}
