//! What a number that a script uses once a frame is at the frame rate of now.
//!
//! The game runs its scripts once a frame, and they were made at thirty of them a second: "after ten turns" is a third of a second there. At thirty
//! frames a second each of these rules gives the script's own number.

/// A frame of the console, in seconds.
const CONSOLES: f64 = 1.0 / 30.0;
/// So near to the console's time the script's own number stands.
const SAME: f64 = 0.01;
/// How many frames are remembered: the longest wait (500 turns, 16.7 s) at up to 490 frames a second.
const FRAMES: usize = 8192;

/// How a number follows the length of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rule {
    /// What a count of turns is compared with (`>=`, `>`): as many of the last frames as took that time together. One long frame is one long frame of
    /// the wait, and not its end.
    Count,
    /// The same where the script asks for `==`: it moves only when it is off by more than an eighth, or the count could step over it.
    Mark,
    /// Added or taken off at each turn.
    Step,
    /// The part of the way to where something is going that each turn covers.
    Share,
    /// What each turn multiplies by.
    Power,
}

impl Rule {
    /// Whether the rule can do something with `constant`.
    #[cfg(test)]
    pub(super) fn admits(self, constant: f32) -> bool {
        match self {
            Rule::Count | Rule::Mark => (1.0..=500.0).contains(&constant) && constant.fract() == 0.0,
            Rule::Step => constant.is_finite() && constant != 0.0,
            Rule::Share => constant > 0.0 && constant < 1.0,
            Rule::Power => constant.is_finite() && constant > 0.0,
        }
    }

    /// The 32 bits the script has itself.
    pub(super) fn plain(self, constant: f32) -> u32 {
        match self {
            Rule::Count | Rule::Mark => constant as u32,
            Rule::Step | Rule::Share | Rule::Power => constant.to_bits(),
        }
    }

    /// The 32 bits for this frame; `before`: those of the last one.
    pub(super) fn bits(self, constant: f32, before: u32, clock: &Clock) -> u32 {
        let own = f64::from(constant);
        let count = || {
            let frames = clock.frames(own * CONSOLES);
            if (f64::from(frames) - own).abs() <= own * SAME { constant as u32 } else { frames }
        };
        let frames = clock.step / CONSOLES;
        let value = match self {
            Rule::Count => return count(),
            Rule::Mark => {
                let now = count();
                return if now.abs_diff(before) > before / 8 { now } else { before };
            }
            _ if (frames - 1.0).abs() <= SAME => own,
            Rule::Step => own * frames,
            Rule::Share => 1.0 - (1.0 - own).powf(frames),
            Rule::Power => own.powf(frames),
        };
        (value as f32).to_bits()
    }
}

/// How long the last frames took.
pub(super) struct Clock {
    /// When each of them ended, in seconds: a ring, with the newest at `head`.
    ends: Vec<f64>,
    head: usize,
    step: f64,
}

impl Clock {
    /// Before the first frame, as if there had been thirty a second all along.
    pub(super) fn new() -> Self {
        let ends = (0..FRAMES).map(|i| (i as f64 - (FRAMES - 1) as f64) * CONSOLES).collect();
        Self { ends, head: FRAMES - 1, step: CONSOLES }
    }

    /// A frame of `step` seconds. (The game keeps it between 1/3000 and 1/15; what is no such number is passed over.)
    pub(super) fn add(&mut self, step: f32) {
        if !(step > 0.0 && step < 1.0) {
            return;
        }
        self.step = f64::from(step);
        let end = self.ends[self.head] + self.step;
        self.head = (self.head + 1) % FRAMES;
        self.ends[self.head] = end;
    }

    /// How long the last `count` frames took.
    fn time(&self, count: usize) -> f64 {
        self.ends[self.head] - self.ends[(self.head + FRAMES - count) % FRAMES]
    }

    /// How many of the last frames come nearest to `seconds`: one at the least.
    fn frames(&self, seconds: f64) -> u32 {
        let enough = seconds - self.step / 2.0;
        let (mut low, mut high) = (1, FRAMES - 1);
        while low < high {
            let middle = (low + high) / 2;
            if self.time(middle) >= enough { high = middle } else { low = middle + 1 }
        }
        low as u32
    }
}

#[cfg(test)]
mod tests {
    use super::super::table::SLOTS;
    use super::*;

    fn after(rate: f64, frames: usize) -> Clock {
        let mut clock = Clock::new();
        (0..frames).for_each(|_| clock.add((1.0 / rate) as f32));
        clock
    }

    #[test]
    fn at_thirty_frames_a_second_every_number_is_the_scripts_own() {
        // (A limit of thirty is kept a little late.)
        for rate in [30.0, 29.95] {
            for frames in [0, 1, 7, 600, 20_000] {
                let clock = after(rate, frames);
                for slot in SLOTS {
                    let plain = slot.rule.plain(slot.constant);
                    assert_eq!(slot.rule.bits(slot.constant, plain, &clock), plain, "{slot:?} at {rate} after {frames}");
                }
            }
        }
    }

    #[test]
    fn a_wait_is_as_long_at_every_rate() {
        for (rate, ten, hundred) in [(15.0, 5, 50), (30.0, 10, 100), (60.0, 20, 200), (120.0, 40, 400), (240.0, 80, 800)] {
            let clock = after(rate, 9000);
            assert_eq!([10.0, 100.0].map(|own| Rule::Count.bits(own, 0, &clock)), [ten, hundred], "{rate}");
        }
    }

    #[test]
    fn a_long_frame_does_not_end_a_wait() {
        let mut clock = after(120.0, 1000);
        clock.add(1.0 / 15.0);
        (0..10).for_each(|_| clock.add(1.0 / 120.0));
        assert_eq!(Rule::Count.bits(10.0, 0, &clock), 33);
        (0..40).for_each(|_| clock.add(1.0 / 120.0));
        assert_eq!(Rule::Count.bits(10.0, 0, &clock), 40);
    }

    #[test]
    fn a_number_a_count_has_to_meet_stands_still_while_the_rate_wavers() {
        let clock = after(120.0, 1000);
        assert_eq!([20, 76, 72, 71].map(|before| Rule::Mark.bits(20.0, before, &clock)), [80, 76, 72, 80]);
    }

    #[test]
    fn a_second_of_steps_comes_to_the_same() {
        for rate in [20.0f64, 60.0, 120.0, 240.0] {
            let clock = after(rate, 10);
            let now = |rule: Rule, own| f64::from(f32::from_bits(rule.bits(own, 0, &clock)));
            let (mut sum, mut left, mut speed) = (0.0f64, 1.0f64, 1.0f64);
            for _ in 0..rate as usize {
                sum += now(Rule::Step, 0.03);
                left *= 1.0 - now(Rule::Share, 0.125);
                speed *= now(Rule::Power, 0.8);
            }
            assert!((sum - 0.9).abs() < 1e-4, "{rate}: {sum}");
            assert!((left / 0.875f64.powi(30) - 1.0).abs() < 1e-3, "{rate}: {left}");
            assert!((speed / 0.8f64.powi(30) - 1.0).abs() < 1e-3, "{rate}: {speed}");
        }
    }

    #[test]
    fn what_is_no_length_of_a_frame_is_passed_over() {
        let mut clock = after(120.0, 1000);
        [0.0, -1.0, f32::NAN, f32::INFINITY, 1.0].into_iter().for_each(|step| clock.add(step));
        assert_eq!(Rule::Count.bits(10.0, 0, &clock), 40);
    }
}
