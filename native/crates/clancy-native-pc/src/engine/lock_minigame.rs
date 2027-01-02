//! The minigame of a car's lock, and the others like it, stay open while the button that opened them is still down, build 1.0.2.1 only
//! (`CLANCY_LOCK_MINIGAME`, on unless `0` or `off`).
//!
//! The title ends such a minigame while a button is down that the player would leave it with, and asks for that from its first step on. The button that opens
//! it is one of those: pressed a little before the screen comes, as on a PC where the screen is there sooner, it closes the screen in the next frame. Here a
//! press counts as leaving only if it did not begin as the screen opened.
//!
//! (Origin: native/NOTICE.md.)
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SWITCH: &str = "CLANCY_LOCK_MINIGAME";

/// The minigame's step, `(its part, whose, its state, u8) -> the next state, or why it ends`, and the four calls of it.
const STEP: usize = 0x36F_1AD0;
const STEPS: [(usize, [u8; 5]); 4] = [
    (0x36F_45A4, [0xE8, 0x27, 0xD5, 0xFF, 0xFF]),
    (0x36F_4DF9, [0xE8, 0xD2, 0xCC, 0xFF, 0xFF]),
    (0x36F_5772, [0xE8, 0x59, 0xC3, 0xFF, 0xFF]),
    (0x36F_5FFC, [0xE8, 0xCF, 0xBA, 0xFF, 0xFF]),
];
/// Whether the player does something else, `(whose, *mut u8, *mut u8)`, and the step's call of it.
const LEAVES: usize = 0x255_A410;
const ASKED: (usize, [u8; 5]) = (0x36F_1B04, [0xE8, 0x07, 0x89, 0xE6, 0xFE]);
const fn leads(call: (usize, [u8; 5])) -> usize {
    let (at, b) = call;
    (at + 5).wrapping_add_signed(i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as isize)
}
const _: () = assert!(leads(STEPS[0]) == STEP && leads(STEPS[1]) == STEP && leads(STEPS[2]) == STEP && leads(STEPS[3]) == STEP);
const _: () = assert!(leads(ASKED) == LEAVES);

/// A press that begins this soon after the screen came is the one that opened it, or a second try at that.
const OPENING: Duration = Duration::from_millis(500);
/// A step this long after the last one is of a new screen.
const GONE: Duration = Duration::from_millis(300);

static BASE: AtomicUsize = AtomicUsize::new(0);
static OPEN: Mutex<Option<Open>> = Mutex::new(None);

/// The screen that is open.
struct Open {
    /// Its part and its state.
    of: (usize, u32),
    since: Instant,
    seen: Instant,
    down: bool,
    /// The press that is on began as the screen opened.
    opening: bool,
}

impl Open {
    fn new(of: (usize, u32), now: Instant) -> Self {
        Self { of, since: now, seen: now, down: false, opening: false }
    }

    fn is(&self, of: (usize, u32), now: Instant) -> bool {
        self.of == of && now.duration_since(self.seen) < GONE
    }

    /// Whether the player leaves, where the title finds a button `down`.
    fn leaves(&mut self, down: bool, now: Instant) -> bool {
        if down && !self.down {
            self.opening = now.duration_since(self.since) < OPENING;
        }
        self.down = down;
        down && !self.opening
    }
}

fn open() -> std::sync::MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

extern "system" fn step(part: usize, whose: usize, state: u32, goes_on: u8) -> u32 {
    let now = Instant::now();
    {
        let mut open = open();
        match open.as_mut().filter(|open| open.is((part, state), now)) {
            Some(open) => open.seen = now,
            None => *open = Some(Open::new((part, state), now)),
        }
    }
    // SAFETY: the title's function whose calls lead here, with its own arguments.
    unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize, u32, u8) -> u32>(BASE.load(Acquire) + STEP)(part, whose, state, goes_on) }
}

extern "system" fn leaves(whose: usize, one: *mut u8, other: *mut u8) {
    // SAFETY: as above; both answers are bytes of the step's own.
    unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, *mut u8, *mut u8)>(BASE.load(Acquire) + LEAVES)(whose, one, other);
        let down = one.read() != 0 || other.read() != 0;
        if open().as_mut().is_some_and(|open| !open.leaves(down, Instant::now())) {
            one.write(0);
            other.write(0);
        }
    }
}

/// Puts it in place in the image at `base`, if it is the build above. Called before the title runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) || ONCE.set(()).is_err() {
        return;
    }
    if !super::stays_on(SWITCH) {
        return tracing::info!("lock minigame: left as the game has it ({SWITCH})");
    }
    BASE.store(base, Release);
    let steps = STEPS.iter().map(|call| (call, step as *const () as usize));
    // (The question last: without the steps before it nothing is changed by it.)
    let all = steps.chain([(&ASKED, leaves as *const () as usize)]);
    // SAFETY: the retail image mapped at `base`, of which nothing runs yet; each call is compared, and what stands in has the signature of what it calls.
    match all.into_iter().try_for_each(|(call, ours)| unsafe { clancy_native_loader::call_site(base + call.0, &call.1, ours) }) {
        Ok(()) => tracing::info!("lock minigame: the button that opens it does not close it ({SWITCH})"),
        Err(e) => tracing::warn!("lock minigame: left as it is ({SWITCH}): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_press_that_began_after_the_screen_opened_leaves_it() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // The press that opened it is held, let go, and then there is another.
        let mut open = Open::new((1, 4), start);
        assert!(!open.leaves(true, at(0)) && !open.leaves(true, at(900)) && !open.leaves(false, at(950)));
        assert!(open.leaves(true, at(1000)));
        // A second try while the screen opens is none either.
        let mut open = Open::new((1, 4), start);
        assert!(!open.leaves(false, at(0)) && !open.leaves(true, at(200)) && !open.leaves(false, at(250)) && open.leaves(true, at(800)));
        // Another state, another part, or a while without a step: a new screen.
        assert!(open.is((1, 4), at(100)) && !open.is((1, 5), at(100)) && !open.is((2, 4), at(100)) && !open.is((1, 4), at(400)));
    }

    /// The five calls of the player's own copy lead to ours. With `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn the_titles_calls_come_here() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        install(crate::title::BUILD, base);
        for (at, was) in STEPS.into_iter().chain([ASKED]) {
            // SAFETY: bytes of the program laid out.
            let now = unsafe { ((base + at) as *const [u8; 5]).read() };
            assert!(now[0] == 0xE8 && now != was, "{at:#x}");
        }
    }
}
