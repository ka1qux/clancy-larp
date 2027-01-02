//! How much is left in the controllers' batteries, for the card that warns of it. Who reads a pad says it: SDL's thread ([`crate::sdl`]) and our own
//! PlayStation reader ([`crate::playstation`]). One on a cable, or that does not say, is not there.

use std::cell::Cell;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::playstation::Sony;

/// Each pad says it once in so long.
const AGAIN: Duration = Duration::from_secs(10);
/// And is gone when it said nothing for so long.
const GONE: Duration = Duration::from_secs(35);

/// Pads on their batteries: who, percent, and when it was said.
static LEFT: Mutex<Vec<(u64, u8, Instant)>> = Mutex::new(Vec::new());

fn kept(all: &mut Vec<(u64, u8, Instant)>, pad: u64, left: Option<u8>, now: Instant) {
    all.retain(|&(who, _, at)| who != pad && now.duration_since(at) < GONE);
    if let Some(left) = left {
        all.push((pad, left, now));
    }
}

/// What is left in `pad`'s battery, in percent. `None`: it is on a cable, or does not know.
pub(crate) fn note(pad: u64, left: Option<u8>) {
    kept(&mut LEFT.lock().unwrap_or_else(PoisonError::into_inner), pad, left, Instant::now());
}

/// The same for a PlayStation pad, out of each of its reports: these come hundreds of times a second, and one in ten seconds is heard.
pub(crate) fn note_report(id: u64, pad: Sony, report: &[u8], bluetooth: bool) {
    thread_local!(static LAST: Cell<Option<(Option<u8>, Instant)>> = const { Cell::new(None) });
    let Some(left) = of_report(pad, report, bluetooth) else { return };
    let now = Instant::now();
    // (Each pad has a thread of its own.)
    if LAST.get().is_none_or(|(was, at)| was != left || now.duration_since(at) >= AGAIN) {
        LAST.set(Some((left, now)));
        note(1 << 32 | id, left);
    }
}

/// The least that is left in a pad that runs on its battery.
pub fn lowest() -> Option<u8> {
    let now = Instant::now();
    LEFT.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|p| now.duration_since(p.2) < GONE).map(|p| p.1).min()
}

/// What SDL says: its `SDL_PowerState` (1: on the battery) and percent (-1: not known).
pub(crate) fn of_sdl(state: i32, percent: i32) -> Option<u8> {
    (state == 1).then(|| u8::try_from(percent).ok().filter(|&n| n <= 100)).flatten()
}

/// What a report says, `None` for one that says nothing of it. In it: percent, or `None` for a pad on a cable. (The places as in Linux'
/// `hid-playstation`: a DualSense counts in tenths and says whether it charges; a DualShock 4 counts to eight and says whether a cable is in.)
fn of_report(pad: Sony, report: &[u8], bluetooth: bool) -> Option<Option<u8>> {
    let at = match (pad, report.first()?, bluetooth) {
        (Sony::DualSense, 0x01, false) => 53,
        (Sony::DualSense, 0x31, true) => 54,
        (Sony::DualShock4, 0x01, false) => 30,
        (Sony::DualShock4, 0x11, _) => 32,
        _ => return None,
    };
    let status = *report.get(at)?;
    let (level, other) = (u32::from(status & 0xF), status >> 4);
    Some(match pad {
        Sony::DualSense => (other == 0).then(|| (level * 10 + 5).min(100) as u8),
        Sony::DualShock4 => (other & 1 == 0).then(|| (level * 100 / 8).min(100) as u8),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_on_its_battery_says_how_much_and_one_on_a_cable_does_not() {
        let report = |id: u8, at: usize, status: u8| {
            let mut report = [0; 78];
            (report[0], report[at]) = (id, status);
            report
        };
        let sense = |status| of_report(Sony::DualSense, &report(0x31, 54, status), true);
        assert_eq!([0x00, 0x01, 0x05, 0x0A].map(sense), [Some(Some(5)), Some(Some(15)), Some(Some(55)), Some(Some(100))]);
        assert_eq!([0x11, 0x2A, 0xB3].map(sense), [Some(None); 3]);
        assert_eq!(of_report(Sony::DualSense, &report(0x01, 53, 0x02), false), Some(Some(25)));
        let shock = |status| of_report(Sony::DualShock4, &report(0x11, 32, status), true);
        assert_eq!([0x00, 0x01, 0x08, 0x12].map(shock), [Some(Some(0)), Some(Some(12)), Some(Some(100)), Some(None)]);
        // The short reports say nothing.
        assert_eq!([of_report(Sony::DualSense, &[1; 10], true), of_report(Sony::DualShock4, &[1; 10], false), of_report(Sony::DualSense, &[], true)], [None; 3]);
        assert_eq!([(1, 10), (1, -1), (0, 50), (2, 100), (3, 20), (-1, -1)].map(|(state, percent)| of_sdl(state, percent)), [Some(10), None, None, None, None, None]);
    }

    #[test]
    fn one_that_falls_silent_or_gets_a_cable_is_not_there_any_more() {
        let (mut all, now) = (Vec::new(), Instant::now());
        kept(&mut all, 1, Some(40), now);
        kept(&mut all, 2, Some(10), now);
        kept(&mut all, 1, Some(35), now + AGAIN);
        assert_eq!(all.iter().map(|p| (p.0, p.1)).collect::<Vec<_>>(), [(2, 10), (1, 35)]);
        kept(&mut all, 1, None, now + AGAIN * 2);
        assert_eq!(all.len(), 1);
        kept(&mut all, 3, Some(90), now + GONE);
        assert_eq!(all.iter().map(|p| p.0).collect::<Vec<_>>(), [3]);
    }
}
