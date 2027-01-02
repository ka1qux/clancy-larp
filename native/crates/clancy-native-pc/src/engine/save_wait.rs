//! How long a save, a photo or a capture waits for its memory (`CLANCY_SAVE_WAIT=0`: as the title has it), build 1.0.2.1 only.
//!
//! They ask the title's store of large blocks for memory and go on when it is there. The request notes the number of the frame and a hundred more, and once
//! the frames have passed that it is given up: a save has failed then. The memory comes from work that takes time and not frames. At thirty frames a second,
//! for which the title was made, a hundred are 3.3 seconds; at 120 they are 0.8.
//!
//! Both places that read the number of the frame for it get a clock of ours that goes with the frames, but no faster than thirty a second. It is never ahead
//! of them, so nothing waits less than before, and it stands while they do. (Origin: native/NOTICE.md.)
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// `mov eax, [the number of the frame]` where a request is noted, and where it is looked at again. What a call may change is free at both, and the stack
/// stands as a call wants it.
const NOTED: (usize, [u8; 6]) = (0x142_0EEB, [0x8B, 0x05, 0x53, 0xE0, 0x79, 0x09]);
const LOOKED_AT: (usize, [u8; 6]) = (0x259_67E7, [0x8B, 0x05, 0x57, 0x87, 0x62, 0x08]);
/// What follows each: `add eax, ebp; test ebp, ebp`, and `cmp eax, [rsi+4]; jbe`.
const AFTER: [(usize, &[u8]); 2] = [(0x142_0EF1, &[0x01, 0xE8, 0x85, 0xED]), (0x259_67ED, &[0x3B, 0x46, 0x04, 0x76])];

const fn reads((at, b): (usize, [u8; 6])) -> usize {
    (at + 6).wrapping_add_signed(i32::from_le_bytes([b[2], b[3], b[4], b[5]]) as isize)
}
/// The number of the frame (u32).
const FRAME: usize = reads(NOTED);
const _: () = assert!(FRAME == reads(LOOKED_AT));

/// Frames a second.
const RATE: f64 = 30.0;

static FRAME_AT: AtomicUsize = AtomicUsize::new(0);
static CLOCK: Mutex<Clock> = Mutex::new(Clock { last: None, ticks: 0.0 });

struct Clock {
    last: Option<(u32, Instant)>,
    ticks: f64,
}

impl Clock {
    /// What it says at `frame`. It is only asked while something waits: since the last time it has gone on by the frames or by their time at [`RATE`],
    /// whichever is less.
    fn at(&mut self, frame: u32, now: Instant) -> u32 {
        if let Some((last, then)) = self.last {
            let frames = f64::from(frame.wrapping_sub(last));
            self.ticks += frames.min(now.saturating_duration_since(then).as_secs_f64() * RATE);
        }
        self.last = Some((frame, now));
        self.ticks as u32
    }
}

extern "system" fn ticks() -> u32 {
    let mut clock = CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: a number of the program's own, set before this can be called.
    let frame = unsafe { (FRAME_AT.load(Acquire) as *const u32).read_volatile() };
    clock.at(frame, Instant::now())
}

/// Puts both in, or neither.
///
/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    for (at, bytes) in [(NOTED.0, &NOTED.1[..]), (LOOKED_AT.0, &LOOKED_AT.1), AFTER[0], AFTER[1]] {
        // SAFETY: in the mapped program.
        if unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } != bytes {
            return Err(format!("other code at +{at:#x}"));
        }
    }
    FRAME_AT.store(base + FRAME, Release);
    let ours = super::jump_to(ticks as *const () as usize);
    // SAFETY: by contract; the bytes are compared, and ours gives its answer in `eax` as the instruction does. One clock without the other would never do: the
    // first is taken back where the second does not go in.
    unsafe {
        clancy_native_loader::call_stub(base + NOTED.0, &NOTED.1, &ours).map_err(|e| e.to_string())?;
        if let Err(why) = clancy_native_loader::call_stub(base + LOOKED_AT.0, &LOOKED_AT.1, &ours) {
            let now = ((base + NOTED.0) as *const [u8; 6]).read();
            _ = clancy_native_loader::patch(base + NOTED.0, &now, &NOTED.1);
            return Err(why.to_string());
        }
    }
    Ok(())
}

pub(super) fn install(blake3_hex: &str, base: usize) {
    if !super::stays_on("CLANCY_SAVE_WAIT") {
        tracing::info!("saves: they wait for their memory by frames, as the game has it (CLANCY_SAVE_WAIT)");
        return;
    }
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) {
        return;
    }
    // SAFETY: this build's program, mapped at `base`, of which nothing runs yet.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("saves: they wait as long for their memory at every frame rate (CLANCY_SAVE_WAIT)"),
        Err(why) => tracing::warn!("saves: left as the game has them: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Seconds until a request is given up at `rate` frames a second.
    fn waits(rate: f64) -> f64 {
        let (mut clock, start) = (Clock { last: None, ticks: 0.0 }, Instant::now());
        // (Something else has waited long ago.)
        clock.at(5, start);
        let time = |frame: u32| start + Duration::from_secs_f64(1000.0 + f64::from(frame) / rate);
        let until = clock.at(1_000_000, time(0)) + 100;
        let frame = (1..).find(|&frame| clock.at(1_000_000 + frame, time(frame)) > until).unwrap();
        f64::from(frame) / rate
    }

    #[test]
    fn a_save_waits_as_long_at_every_frame_rate() {
        for rate in [30.0, 60.0, 120.0, 240.0] {
            assert!((3.3..3.5).contains(&waits(rate)), "{rate}: {}", waits(rate));
        }
        // Slower than the console it waits its hundred frames, as before.
        assert!((6.6..6.9).contains(&waits(15.0)));
    }

    #[test]
    fn the_clock_stands_while_the_frames_do() {
        let (mut clock, start) = (Clock { last: None, ticks: 0.0 }, Instant::now());
        let was = clock.at(7, start);
        assert_eq!(clock.at(7, start + Duration::from_secs(60)), was);
        // The number goes round.
        clock.at(u32::MAX, start + Duration::from_secs(60));
        assert!(clock.at(1, start + Duration::from_secs(120)) <= was + 3 + 2);
    }

    /// With the player's own copy at `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn both_places_ask_our_clock() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        // SAFETY: a program laid out for the test, of which nothing runs.
        unsafe {
            place(base).unwrap();
            for at in [NOTED.0, LOOKED_AT.0] {
                assert_eq!((((base + at) as *const u8).read(), ((base + at + 5) as *const u8).read()), (0xE8, 0x90));
            }
            assert!(place(base).is_err(), "never twice");
        }
    }
}
