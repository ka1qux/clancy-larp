//! A thread that puts an entry into one of the title's queues and waits for
//! the thread ahead of it gives up its core while it waits
//! (`CLANCY_QUEUE_PUT_YIELD`, on by default since 2.0, `0` off; build 1.0.2.1).
//!
//! The title's put (title+0x2425D0, `(queue, entry)`) takes a place with one
//! counter (`queue+0x12`), writes the entry there (which may run the entry's
//! own code, and the code of the one it replaces), and then opens the places
//! in order with a second counter (`queue+0x14`): a thread waits until the
//! place before its own is open, with `lock cmpxchg` again and again and no
//! pause. When the thread ahead loses its core between the two, every
//! thread that puts after it spins at the same priority on the cores there
//! are, and the one they wait for does not run: the frame stops for a third
//! of a second or more. Our raised priority of the recording threads makes
//! it likelier that the one ahead is the lower.
//!
//! With the switch, that wait (`mov eax, edi; lock cmpxchg [rsi+14h], dx;
//! jne`, ten bytes) is a call of ours that does the same exchange, spinning
//! with a pause at first, then yielding the core, then sleeping 1 ms a turn,
//! so that the thread ahead gets a core. The places, the order and the
//! entries are the title's; a put that does not wait is as fast as before.

use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_QUEUE_PUT_YIELD";

/// The put's entry (`push r14; push rsi; push rdi; push rbp; push rbx; sub
/// rsp, 20h`), compared to know the function.
const PUT: usize = 0x24_25D0;
const PUT_ENTRY: [u8; 10] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20];
/// The wait for the place before: `mov eax, edi; lock cmpxchg [rsi+14h],
/// dx; jne` back to its start; the put's epilogue follows.
const WAIT: usize = 0x24_26C3;
const WAIT_BYTES: [u8; 10] = [0x89, 0xF8, 0x66, 0xF0, 0x0F, 0xB1, 0x56, 0x14, 0x75, 0xF6];
const EPILOGUE: [u8; 11] = [0x48, 0x83, 0xC4, 0x20, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5E, 0xC3];
/// In the put, before the wait: its test of a full queue (`movzx eax, word
/// [rsi+10h]; cmp ax, dx; jne +1; int3`).
const FULL_TEST: usize = 0x24_26B9;
const FULL_TEST_BYTES: [u8; 10] = [0x0F, 0xB7, 0x46, 0x10, 0x66, 0x39, 0xD0, 0x75, 0x01, 0xCC];

/// Turns spun with a pause, then turns yielded, before a turn sleeps.
const SPINS: u32 = 64;
const YIELDS: u32 = 16;

/// Waits that slept, and the longest wait of those (us).
static SLEPT: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);

/// What a waiting turn does.
#[derive(Debug, PartialEq, Eq)]
enum Pause {
    Spin,
    Yield,
    Sleep,
}

fn pause_for(turn: u32) -> Pause {
    if turn < SPINS {
        Pause::Spin
    } else if turn < SPINS + YIELDS {
        Pause::Yield
    } else {
        Pause::Sleep
    }
}

/// Opens the place after `mine` (`next`) once `mine` is open: `open` tries
/// the exchange, `pause` waits a turn. The turns taken.
fn in_turn(mut open: impl FnMut() -> bool, mut pause: impl FnMut(Pause)) -> u32 {
    let mut turn = 0;
    while !open() {
        pause(pause_for(turn));
        turn = turn.saturating_add(1);
    }
    turn
}

/// In place of the put's wait: `counter` is the queue's second counter,
/// `mine` the place before this thread's and `next` its own.
extern "system" fn open_in_turn(counter: usize, mine: u32, next: u32) {
    // SAFETY: the queue's 16-bit counter the title's `lock cmpxchg` changes (aligned: the
    // title's own `cmpxchg word` there is atomic only so).
    let counter = unsafe { &*(counter as *const AtomicU16) };
    let (mine, next) = (mine as u16, next as u16);
    let began = Instant::now();
    let turns = in_turn(
        || counter.compare_exchange(mine, next, Ordering::SeqCst, Ordering::SeqCst).is_ok(),
        |p| match p {
            Pause::Spin => std::hint::spin_loop(),
            Pause::Yield => std::thread::yield_now(),
            Pause::Sleep => std::thread::sleep(Duration::from_millis(1)),
        },
    );
    if turns > SPINS + YIELDS {
        let us = began.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        let n = SLEPT.fetch_add(1, Ordering::Relaxed) + 1;
        let longest = LONGEST_US.fetch_max(us, Ordering::Relaxed).max(us);
        if n.is_power_of_two() {
            tracing::info!(
                "queue put: a thread putting an entry into a queue of the game waited {:.2} ms for the one ahead of it and \
                 slept meanwhile ({n} such waits so far, the longest {:.2} ms; said at the 1st, 2nd, 4th... time; {SWITCH})",
                us as f64 / 1000.0,
                longest as f64 / 1000.0
            );
        }
    }
}

/// The code called in place of the wait: [`open_in_turn`] with the counter,
/// `di` and `dx`, then `eax` as the title's wait leaves it (`edi`). The put
/// returns right after, so no other register it may change is needed.
fn stub() -> Vec<u8> {
    let mut s = vec![
        0x44, 0x0F, 0xB7, 0xC2, // movzx r8d, dx
        0x0F, 0xB7, 0xD7, // movzx edx, di
        0x48, 0x8D, 0x4E, 0x14, // lea rcx, [rsi+14h]
        0x48, 0x83, 0xEC, 0x28, // sub rsp, 28h
        0x48, 0xB8, // mov rax, open_in_turn
    ];
    s.extend_from_slice(&(open_in_turn as *const () as u64).to_le_bytes());
    s.extend_from_slice(&[
        0xFF, 0xD0, // call rax
        0x48, 0x83, 0xC4, 0x28, // add rsp, 28h
        0x89, 0xF8, // mov eax, edi
        0xC3, // ret
    ]);
    s
}

/// Places the call unless [`SWITCH`] is off, in the image at `base`.
/// Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !clancy_core::switch::on_by_default(SWITCH) {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::info!("queue put: none for this build ({SWITCH})");
        return;
    }
    for (at, bytes) in [(PUT, &PUT_ENTRY[..]), (FULL_TEST, &FULL_TEST_BYTES[..]), (WAIT + WAIT_BYTES.len(), &EPILOGUE[..])] {
        // SAFETY: code of the retail image (its hash), mapped at `base`; read only.
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) };
        if found != bytes {
            tracing::warn!("queue put: the code at title+{at:#x} is {found:02x?}, not the code read; nothing placed ({SWITCH})");
            return;
        }
    }
    // SAFETY: ten bytes of this exact image's code, whole instructions entered only at their
    // first (the loop's own `jne` and the full test's go there), compared before anything is
    // written; no title code runs yet.
    match unsafe { clancy_loader::call_stub(base + WAIT, &WAIT_BYTES, &stub()) } {
        Ok(()) => tracing::info!("queue put: a thread waiting for its turn to put into a queue of the game yields its core ({SWITCH})"),
        Err(e) => tracing::warn!("queue put: the wait at title+{WAIT:#x} not changed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_spins_then_yields_then_sleeps() {
        assert_eq!(pause_for(0), Pause::Spin);
        assert_eq!(pause_for(SPINS - 1), Pause::Spin);
        assert_eq!(pause_for(SPINS), Pause::Yield);
        assert_eq!(pause_for(SPINS + YIELDS - 1), Pause::Yield);
        assert_eq!(pause_for(SPINS + YIELDS), Pause::Sleep);
        let mut tries = 0;
        let mut pauses = Vec::new();
        assert_eq!(in_turn(|| { tries += 1; tries == 3 }, |p| pauses.push(p)), 2);
        assert_eq!(pauses, [Pause::Spin, Pause::Spin]);
        assert_eq!(in_turn(|| true, |_| panic!("no wait")), 0);
    }

    #[test]
    fn the_places_open_in_order_whatever_threads_put() {
        // Eight threads, each taking places with one counter and opening them
        // with the other through the replacement, as the title's put does.
        let taken = AtomicU16::new(0);
        let open = AtomicU16::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..500 {
                        let mine = taken.fetch_add(1, Ordering::SeqCst);
                        open_in_turn(&open as *const AtomicU16 as usize, u32::from(mine), u32::from(mine.wrapping_add(1)));
                    }
                });
            }
        });
        assert_eq!(open.load(Ordering::SeqCst), 4000);
    }

    #[test]
    fn the_stub_passes_the_counter_and_both_places() {
        let s = stub();
        assert!(s.len() <= 48, "{}", s.len());
        assert_eq!(u64::from_le_bytes(s[17..25].try_into().unwrap()), open_in_turn as *const () as u64);
        assert_eq!(&s[s.len() - 3..], &[0x89, 0xF8, 0xC3]);
        // The loop's jne goes back to the wait's first byte.
        assert_eq!((WAIT + WAIT_BYTES.len()).wrapping_add_signed(isize::from(WAIT_BYTES[9] as i8)), WAIT);
        // The full test jumps over its int3 to the wait.
        assert_eq!(FULL_TEST + FULL_TEST_BYTES.len(), WAIT);
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds() {
        let base = crate::title_exe::mapped();
        // SAFETY: bytes of the copy.
        let at = |rva: usize, len: usize| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
        assert_eq!(at(PUT, PUT_ENTRY.len()), PUT_ENTRY);
        assert_eq!(at(FULL_TEST, FULL_TEST_BYTES.len()), FULL_TEST_BYTES);
        assert_eq!(at(WAIT, WAIT_BYTES.len()), WAIT_BYTES);
        assert_eq!(at(WAIT + WAIT_BYTES.len(), EPILOGUE.len()), EPILOGUE);
        // The put with the replacement, run in the copy on a queue of ours: four
        // places of 0xA8 bytes, entries with nothing to run; each put opens one
        // place, in order, and returns.
        // SAFETY: the copy's code, written before it runs.
        unsafe { clancy_loader::call_stub(base + WAIT, &WAIT_BYTES, &stub()) }.unwrap();
        #[repr(C, align(16))]
        struct Queue {
            places: usize,
            _pad: [u8; 8],
            read: u16,
            taken: u16,
            open: u16,
            len: u16,
        }
        let mut places = vec![0u8; 4 * 0xA8 + 16];
        let mut q = Queue { places: places.as_mut_ptr() as usize, _pad: [0; 8], read: 3, taken: 0, open: 0, len: 4 };
        let entry = [0u64; 4];
        // SAFETY: the copy's put, `(queue, entry)`; an entry of nulls runs no code.
        let put: extern "system" fn(*mut Queue, *const u64) = unsafe { std::mem::transmute(base + PUT) };
        put(&mut q, entry.as_ptr());
        put(&mut q, entry.as_ptr());
        assert_eq!((q.taken, q.open), (2, 2));
    }
}
