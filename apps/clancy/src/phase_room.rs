//! A push onto the title's full ring of render-phase jobs waits for room
//! (`CLANCY_PHASE_QUEUE_WAIT`, build 1.0.2.1). The ring is described in
//! `clancy_game::hooks::PhaseOrder`.
//!
//! The render thread pushes a frame's parallel render-phase jobs, and at a
//! batch's end one null for each recording thread, onto a ring of 128
//! entries; the recording threads take them. Where it pushes (the job, the
//! batch's nulls, and the nulls of the threads' shutdown) it takes the
//! ring's lock, reads the count and, at 128 (`cmp eax, 80h; je`), lets the
//! lock go and goes on without the entry. A job left out is waited for
//! forever by the render thread, a null left out leaves a recording thread
//! that never ends its turn, and 30 s later the title's watchdog ends the
//! game. We run more recording threads than the title (each of them takes
//! a null), so a batch's end pushes more.
//!
//! At each of the three reads of the count (`mov eax, [count]`, six bytes)
//! a call of ours reads it, under the same lock, and gives the title the
//! count it compares:
//!
//! - `count`: [`room`] only notes the most entries seen at a push, said in
//!   the log at 96, 112 and 120, and says when the ring is full (the title
//!   then leaves the entry out, as it always did);
//! - unset, or `1` (on by default since 2.0): while the ring is full the lock is let go, the start events the
//!   render phase order holds back are set (with the order on, the threads
//!   start only at a batch's end, and could not make room before it), the
//!   thread yields (after 64 turns it sleeps 1 ms) and takes the lock again;
//!   it returns with room and the lock held, and the title pushes as it does
//!   when the ring was not full. After 10 s with no room the title's own way
//!   is taken (the game would hang there either way);
//! - `0`: nothing is placed.
//!
//! The entries and their order are the title's: nothing changes in the
//! picture.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_PHASE_QUEUE_WAIT";

/// The ring's length (the title's `cmp eax, 80h`).
const SLOTS: u32 = 128;
/// The counts the log says when a push first sees them.
const MARKS: [u32; 3] = [96, 112, 120];
/// The longest a push waits for room.
const WAIT_MOST: Duration = Duration::from_secs(10);

/// A read of the count after the ring's lock was taken: `mov eax,
/// [rip+count]`, then `cmp eax, 80h` and the `je` to the title's "full".
struct Read {
    at: usize,
    bytes: [u8; 6],
    /// The ring's lock is in `rdi` there, else in `rbx`.
    lock_in_rdi: bool,
    /// The call of the lock just before it.
    lock_call: [u8; 5],
    /// Where the lock is put in `rcx` for that call (`mov rcx, rdi|rbx`).
    lock_set: usize,
}

/// `frame_run_render_phases`: a batch's nulls (one a thread) and a phase's
/// job; the recording threads' shutdown (title+0x43C30F0): a null a thread.
const READS: [Read; 3] = [
    Read { at: 0x43C_3B46, bytes: [0x8B, 0x05, 0x04, 0x83, 0x87, 0x05], lock_in_rdi: false, lock_call: [0xE8, 0xFA, 0x7A, 0xAD, 0x00], lock_set: 0x43C_3B3E },
    Read { at: 0x43C_3C7C, bytes: [0x8B, 0x05, 0xCE, 0x81, 0x87, 0x05], lock_in_rdi: false, lock_call: [0xE8, 0xC4, 0x79, 0xAD, 0x00], lock_set: 0x43C_3C74 },
    Read { at: 0x43C_3155, bytes: [0x8B, 0x05, 0xF5, 0x8C, 0x87, 0x05], lock_in_rdi: true, lock_call: [0xE8, 0xEB, 0x84, 0xAD, 0x00], lock_set: 0x43C_3143 },
];
/// What follows each read: `cmp eax, 80h; je`.
const FULL_TEST: [u8; 7] = [0x3D, 0x80, 0x00, 0x00, 0x00, 0x0F, 0x84];

/// What [`SWITCH`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Nothing placed.
    Off,
    /// The count noted and a full ring said; the title's own way.
    Count,
    /// A push waits for room.
    Wait,
}

/// Unset (or a word not listed): wait, the default since 2.0.
fn mode(word: Option<&str>) -> Mode {
    match word {
        Some(w) if ["0", "off", "false", "no"].iter().any(|o| o.eq_ignore_ascii_case(w)) => Mode::Off,
        Some(w) if w.eq_ignore_ascii_case("count") => Mode::Count,
        _ => Mode::Wait,
    }
}

/// The ring's count and the title's lock and unlock.
struct Ring {
    count: usize,
    lock: extern "system" fn(usize) -> usize,
    unlock: extern "system" fn(usize) -> usize,
}

static RING: OnceLock<Ring> = OnceLock::new();
static WAIT: AtomicBool = AtomicBool::new(false);
/// The most entries seen at a push, the pushes that found the ring full and
/// waited (and their microseconds in all), and those that did not get room.
static PEAK: AtomicU32 = AtomicU32::new(0);
static FULL: AtomicU64 = AtomicU64::new(0);
static FULL_US: AtomicU64 = AtomicU64::new(0);
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// The marks a push that saw `now` after the most seen `was` crossed.
fn crossed(was: u32, now: u32) -> impl Iterator<Item = u32> {
    MARKS.into_iter().filter(move |&m| was < m && now >= m)
}

/// Whether to say the `n`th full ring: the first four, then at powers of two.
fn said(n: u64) -> bool {
    n <= 4 || n.is_power_of_two()
}

/// The count of the ring once there is room for a push, or [`SLOTS`] when
/// `most` went by without: `count` reads it (under the lock), `unlock` and
/// `lock` give the lock back and take it again, `pause` waits a turn (the
/// turn's number given).
fn room_within(
    mut count: impl FnMut() -> u32,
    mut unlock: impl FnMut(),
    mut lock: impl FnMut(),
    mut pause: impl FnMut(u32),
    most: Duration,
) -> u32 {
    let began = Instant::now();
    let mut turn = 0;
    loop {
        let now = count();
        if now < SLOTS || began.elapsed() >= most {
            return now;
        }
        unlock();
        pause(turn);
        lock();
        turn += 1;
    }
}

/// Called at a read of the count, with the ring's lock (held): the count the
/// title compares. See the module's notes.
extern "system" fn room(lock: usize) -> u32 {
    let Some(r) = RING.get() else { return 0 };
    // SAFETY: the title's count, a u32 under the lock the caller holds.
    let count = || unsafe { (r.count as *const u32).read_volatile() };
    let now = count();
    let was = PEAK.fetch_max(now, Ordering::Relaxed);
    for mark in crossed(was, now) {
        tracing::info!("render phases: the game's job ring held {mark} or more of its {SLOTS} entries at a push ({now})");
    }
    if now < SLOTS {
        return now;
    }
    if !WAIT.load(Ordering::Relaxed) {
        let n = LEFT_OUT.fetch_add(1, Ordering::Relaxed) + 1;
        if said(n) {
            tracing::warn!(
                "render phases: the game's job ring was full ({SLOTS}) at a push and the game leaves the entry out ({n} times \
                 so far): its render thread may then wait for it until the watchdog ends the game. {SWITCH} unset or 1 waits for room"
            );
        }
        return now;
    }
    let began = Instant::now();
    let after = room_within(
        count,
        || {
            (r.unlock)(lock);
            crate::phase_order::phases_run();
        },
        || {
            (r.lock)(lock);
        },
        |turn| {
            if turn < 64 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        },
        WAIT_MOST,
    );
    let us = began.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    if after >= SLOTS {
        LEFT_OUT.fetch_add(1, Ordering::Relaxed);
        tracing::error!(
            "render phases: the game's job ring stayed full for {:.1} s; the entry is left out, as the game does ({SWITCH})",
            us as f64 / 1e6
        );
        return after;
    }
    let n = FULL.fetch_add(1, Ordering::Relaxed) + 1;
    let all = FULL_US.fetch_add(us, Ordering::Relaxed) + us;
    if said(n) {
        tracing::warn!(
            "render phases: the game's job ring was full ({SLOTS}); the push waited {:.2} ms for room instead of leaving the \
             entry out ({n} times so far, {:.1} ms in all; {SWITCH})",
            us as f64 / 1000.0,
            all as f64 / 1000.0
        );
    }
    after
}

/// The code called at a read: [`room`] with the lock, its answer in `eax`.
/// Every register the title still needs there is kept: the read follows a
/// call of the lock, after which the title's code holds nothing in a
/// register a call may change.
fn stub(lock_in_rdi: bool) -> Vec<u8> {
    // sub rsp, 28h (the call to the stub left rsp 8 off 16)
    let mut s = vec![0x48, 0x83, 0xEC, 0x28];
    // mov rcx, rdi | mov rcx, rbx
    s.extend_from_slice(if lock_in_rdi { &[0x48, 0x89, 0xF9] } else { &[0x48, 0x89, 0xD9] });
    // mov rax, room; call rax
    s.extend_from_slice(&[0x48, 0xB8]);
    s.extend_from_slice(&(room as *const () as u64).to_le_bytes());
    s.extend_from_slice(&[0xFF, 0xD0]);
    // add rsp, 28h; ret
    s.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28, 0xC3]);
    s
}

/// Whether the code at a read is the build's. The call of the lock before
/// it may already go to a hook of ours (the render phase order moves the one
/// at a batch's end): any `call rel32` there is taken.
fn is_the_builds(r: &Read, found: &[u8], set: &[u8]) -> bool {
    let set_ok = set == if r.lock_in_rdi { [0x48, 0x89, 0xF9] } else { [0x48, 0x89, 0xD9] };
    let call_ok = found[..5] == r.lock_call || found[0] == 0xE8;
    set_ok && call_ok && found[5..11] == r.bytes && found[11..] == FULL_TEST
}

/// Compares the three reads, then changes them: the number changed.
///
/// # Safety
/// `base` is build 1.0.2.1's image (its hash) and no title code runs yet.
unsafe fn place(base: usize, q: &clancy_game::hooks::PhaseOrder, wait: bool) -> Result<usize, String> {
    for r in &READS {
        // SAFETY: code of the retail image, mapped at `base`; read only.
        let found = unsafe { std::slice::from_raw_parts((base + r.at - 5) as *const u8, 5 + 6 + FULL_TEST.len()) };
        // SAFETY: as above: the lock put in `rcx` for the call, in the register the stub reads.
        let set = unsafe { std::slice::from_raw_parts((base + r.lock_set) as *const u8, 3) };
        if !is_the_builds(r, found, set) {
            return Err(format!("the code at title+{:#x} is {found:02x?}, not the code read", r.at));
        }
    }
    // SAFETY: the title's lock and unlock of this exact image, `fn(lock)`.
    let (lock, unlock) = unsafe { (std::mem::transmute::<usize, _>(base + q.lock), std::mem::transmute::<usize, _>(base + q.unlock)) };
    if RING.set(Ring { count: base + q.count_at, lock, unlock }).is_err() {
        return Err("placed once already".into());
    }
    WAIT.store(wait, Ordering::Relaxed);
    let mut placed = 0;
    for r in &READS {
        // SAFETY: six bytes of this exact image's code, one whole instruction entered only at
        // its first byte, compared before anything is written; no title code runs yet. A read
        // left as it was is the title's own: each of the three stands alone.
        match unsafe { clancy_loader::call_stub(base + r.at, &r.bytes, &stub(r.lock_in_rdi)) } {
            Ok(()) => placed += 1,
            Err(e) => tracing::warn!("render phases: the read at title+{:#x} not changed: {e}", r.at),
        }
    }
    Ok(placed)
}

/// Places the calls in the image at `base` as [`SWITCH`] asks. Call before
/// the title runs, and before `crate::phase_order::install`.
pub fn install(blake3_hex: &str, base: usize) {
    let mode = mode(clancy_core::switch::word(SWITCH, &["0", "off", "false", "no", "count", "1", "on", "true", "yes"]));
    if mode == Mode::Off {
        tracing::info!("render phases: a push onto the game's full job ring leaves the entry out, as the game does ({SWITCH}=0)");
        return;
    }
    let Some(q) = (blake3_hex == RETAIL_BUILD).then(|| clancy_game::hooks::hooks(blake3_hex).and_then(|h| h.phase_order)).flatten() else {
        tracing::info!("render phases: none for this build ({SWITCH})");
        return;
    };
    // SAFETY: the image of the retail build (its hash) at `base`; no title code runs yet.
    let placed = match unsafe { place(base, &q, mode == Mode::Wait) } {
        Ok(placed) => placed,
        Err(e) => {
            tracing::warn!("render phases: {e}; nothing placed ({SWITCH})");
            return;
        }
    };
    match mode {
        Mode::Wait => tracing::info!(
            "render phases: a push onto the game's full job ring ({SLOTS} entries) waits for room ({placed} of {} places; {SWITCH})",
            READS.len()
        ),
        _ => tracing::info!(
            "render phases: the game's job ring is counted at its pushes ({placed} of {} places; {SWITCH}=count; unset or 1 waits for room)",
            READS.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_as_count_wait_or_off() {
        assert_eq!(mode(None), Mode::Wait, "on by default since 2.0");
        assert_eq!(mode(Some("count")), Mode::Count);
        assert_eq!(mode(Some("COUNT")), Mode::Count);
        assert_eq!(mode(Some("1")), Mode::Wait);
        assert_eq!(mode(Some("on")), Mode::Wait);
        assert_eq!(mode(Some("0")), Mode::Off);
        assert_eq!(mode(Some("OFF")), Mode::Off);
    }

    #[test]
    fn the_reads_are_of_the_rings_count_behind_its_lock() {
        let q = clancy_game::hooks::hooks(RETAIL_BUILD).and_then(|h| h.phase_order).expect("the build's entry");
        for r in &READS {
            let rel = i32::from_le_bytes(r.bytes[2..].try_into().unwrap()) as isize;
            assert_eq!((r.at + 6).wrapping_add_signed(rel), q.count_at, "{:#x}", r.at);
            let rel = i32::from_le_bytes(r.lock_call[1..].try_into().unwrap()) as isize;
            assert_eq!(r.at.wrapping_add_signed(rel), q.lock, "{:#x}", r.at);
        }
        // The batch's nulls are the read after the batch end's lock the order hooks.
        assert_eq!(q.flush_lock.rva + 5, READS[0].at);
        assert_eq!(q.flush_lock.bytes, READS[0].lock_call);
    }

    #[test]
    fn the_stub_passes_the_lock_and_returns_the_count() {
        let s = stub(false);
        assert!(s.len() <= 48, "{}", s.len());
        assert_eq!(&s[..7], &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xD9]);
        assert_eq!(u64::from_le_bytes(s[9..17].try_into().unwrap()), room as *const () as u64);
        assert_eq!(&s[17..], &[0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x28, 0xC3]);
        assert_eq!(&stub(true)[4..7], &[0x48, 0x89, 0xF9]);
    }

    #[test]
    fn the_marks_are_said_once_each() {
        assert_eq!(crossed(0, 90).count(), 0);
        assert_eq!(crossed(90, 113).collect::<Vec<_>>(), vec![96, 112]);
        assert_eq!(crossed(113, 128).collect::<Vec<_>>(), vec![120]);
        assert_eq!(crossed(128, 128).count(), 0);
        assert!((1..=4).all(said) && said(8) && !said(5) && !said(9));
    }

    #[test]
    fn a_full_ring_is_let_go_until_a_thread_takes_an_entry() {
        use std::cell::Cell;
        let queued = Cell::new(SLOTS);
        let held = Cell::new(true);
        let pauses = Cell::new(Vec::new());
        let after = room_within(
            || {
                assert!(held.get(), "the count is read under the lock");
                queued.get()
            },
            || held.set(false),
            || held.set(true),
            |turn| {
                assert!(!held.get(), "a pause is without the lock");
                let mut p = pauses.take();
                p.push(turn);
                pauses.set(p);
                // A recording thread takes one on the third turn.
                if turn == 2 {
                    queued.set(SLOTS - 1);
                }
            },
            Duration::from_secs(60),
        );
        assert_eq!(after, SLOTS - 1);
        assert!(held.get());
        assert_eq!(pauses.take(), vec![0, 1, 2]);
        // Room at once: no pause, the lock never let go.
        assert_eq!(room_within(|| 5, || panic!("let go"), || panic!("taken"), |_| panic!("paused"), Duration::ZERO), 5);
    }

    #[test]
    fn a_ring_that_stays_full_is_left_to_the_title_in_time() {
        let mut turns = 0;
        let after = room_within(
            || SLOTS,
            || {},
            || {},
            |_| {
                turns += 1;
                std::thread::sleep(Duration::from_millis(2));
            },
            Duration::from_millis(20),
        );
        assert_eq!(after, SLOTS);
        assert!((5..=11).contains(&turns), "{turns}");
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds() {
        let base = crate::title_exe::mapped();
        // SAFETY: bytes of the copy.
        let at = |rva: usize, len: usize| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
        for r in &READS {
            assert_eq!(at(r.at - 5, 5), r.lock_call, "{:#x}", r.at);
            assert_eq!(at(r.at, 6), r.bytes, "{:#x}", r.at);
            assert_eq!(at(r.at + 6, FULL_TEST.len()), FULL_TEST, "{:#x}", r.at);
            // The lock is set in the register named before the lock's call.
            let set = at(r.lock_set, 3);
            assert_eq!(set, if r.lock_in_rdi { [0x48, 0x89, 0xF9] } else { [0x48, 0x89, 0xD9] }, "{:#x}", r.at);
        }
    }

    #[test]
    fn a_lock_call_another_hook_moved_is_taken_and_other_code_is_not() {
        let r = &READS[0];
        let mut found = [r.lock_call.to_vec(), r.bytes.to_vec(), FULL_TEST.to_vec()].concat();
        let set = [0x48, 0x89, 0xD9];
        assert!(is_the_builds(r, &found, &set));
        // The order's hook in place of the lock: another `call rel32`.
        found[1..5].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        assert!(is_the_builds(r, &found, &set));
        // Anything else is refused: not a call, the read, the test, the lock's register.
        found[0] = 0xE9;
        assert!(!is_the_builds(r, &found, &set));
        found[0] = 0xE8;
        found[7] ^= 1;
        assert!(!is_the_builds(r, &found, &set));
        found[7] ^= 1;
        found[12] ^= 1;
        assert!(!is_the_builds(r, &found, &set));
        found[12] ^= 1;
        assert!(!is_the_builds(r, &found, &[0x48, 0x89, 0xF9]));
    }

    extern "system" fn hook(_: usize) -> usize {
        0
    }

    /// In the order of a start: the ring's reads, then the render phase
    /// order's six calls, all placed in the game's code; and the reads are
    /// still taken where the order's call came first.
    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_reads_and_the_phase_order_go_in_together() {
        let q = clancy_game::hooks::hooks(RETAIL_BUILD).and_then(|h| h.phase_order).expect("the build's entry");
        let base = crate::title_exe::mapped();
        // SAFETY: the copy, no code of it running.
        assert_eq!(unsafe { place(base, &q, false) }, Ok(READS.len()));
        for c in [&q.flush_lock, &q.flush_unlocks[0], &q.flush_unlocks[1], &q.start_wake, &q.pop_lock, &q.exec_call] {
            // SAFETY: as above; the hook is never called.
            unsafe { clancy_loader::call_site(base + c.rva, &c.bytes, hook as *const () as usize) }
                .unwrap_or_else(|e| panic!("title+{:#x}: {e}", c.rva));
        }
        // The other way round, in a second copy: the order's call first.
        let other = crate::title_exe::mapped();
        // SAFETY: as above.
        unsafe { clancy_loader::call_site(other + q.flush_lock.rva, &q.flush_lock.bytes, hook as *const () as usize) }.unwrap();
        for r in &READS {
            // SAFETY: bytes of the copy.
            let found = unsafe { std::slice::from_raw_parts((other + r.at - 5) as *const u8, 5 + 6 + FULL_TEST.len()) };
            // SAFETY: as above.
            let set = unsafe { std::slice::from_raw_parts((other + r.lock_set) as *const u8, 3) };
            assert!(is_the_builds(r, found, set), "{:#x}", r.at);
        }
    }
}
