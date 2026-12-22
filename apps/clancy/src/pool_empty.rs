//! A take from one of the title's element pools that finds it empty comes
//! back with nothing instead of stopping the game, build 1.0.2.1 only
//! (`CLANCY_POOL_EMPTY_GUARD`, on unless `0`).
//!
//! The take (`+0xC32580`, `(kind, source, key, flag, extra) -> element or
//! 0`) pops the pool's free list without a lock and makes an element in the
//! slot. When the list is empty (its head `0x1FFFE`) or the pool's storage
//! was never made, it reaches `int3` at `+0xC32642` and the process ends
//! (`0x80000003`). Its other way out, taken when the key asked for is not
//! known, answers 0 (`+0xC3263B`), and every caller already tests for that:
//! the four calls (`+0x665418`, `+0x6655F4`, `+0x1BD8CCD`, `+0x549D228`)
//! test the answer before they use it, and the one that hands it on
//! (`+0x1BD8C90`) has one caller (`+0x1BD8C2A`), which tests it too. So the
//! stop becomes a jump to that answer; the `xor edi, edi` after the stop is
//! reached by nothing else and becomes the jump's second byte and a trap.
//! A take whose storage was never made has popped an element by then; it is
//! not given back, as the pool has no storage to use it with anyway.
//!
//! The take is also wrapped to count the empty answers that met a full or
//! unbacked pool, told at the 1st, 2nd, 4th... time with the pool's counts.
//! An empty answer for a key the title's lookup (`+0xBF810`, which takes no
//! lock and holds nothing) does not know is the title's own and is not
//! counted, even with the pool full: the lookup is asked again, only for an
//! empty answer from a full pool. Only a run that would have ended there
//! sees any of it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_POOL_EMPTY_GUARD";

/// The take: `push r15; push r14; push rsi; push rdi; push rbp; push rbx`.
const TAKE: usize = 0xC3_2580;
const TAKE_ENTRY: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// From the empty answer on: `xor edi, edi; jmp end` (`+0xC3263B`), the
/// stop (`+0xC32642`) and the `xor edi, edi` behind it.
const ANSWER: usize = 0xC3_263B;
const STOP: usize = 0xC3_2642;
const ANSWER_OLD: [u8; 10] = [0x31, 0xFF, 0xE9, 0xA6, 0x00, 0x00, 0x00, 0xCC, 0x31, 0xFF];
/// The stop is `jmp short` back to the empty answer.
const ANSWER_NEW: [u8; 10] = [0x31, 0xFF, 0xE9, 0xA6, 0x00, 0x00, 0x00, 0xEB, 0xF7, 0xCC];
/// The two branches to the stop, as read: the list is empty (`cmp eax,
/// 1FFFEh; je`), the storage is none (`test rdi, rdi; je`).
const EMPTY_TEST_AT: usize = 0xC3_25DE;
const EMPTY_TEST: [u8; 7] = [0x3D, 0xFE, 0xFF, 0x01, 0x00, 0x74, 0x5D];
const NO_STORAGE_TEST_AT: usize = 0xC3_261C;
const NO_STORAGE_TEST: [u8; 5] = [0x48, 0x85, 0xFF, 0x74, 0x21];
/// The global that points at the pool, and in the pool its storage, its
/// element count, the elements in use and the free list's head; the head's
/// low 32 bits when nothing is free.
const POOL: usize = 0xA9E_C960;
const STORAGE_AT: usize = 0x0;
const COUNT_AT: usize = 0xC;
const IN_USE_AT: usize = 0x10;
const HEAD_AT: usize = 0x20;
const EMPTY: u32 = 0x1_FFFE;
/// The take's lookup of its key before the pool: `lea rdx, [rsp+24h]; xor
/// r8d, r8d; mov ebx, r9d; xor edi, edi; mov dword [rdx], 3FFFFFh; call
/// lookup` (`(key, &slot, 0) -> entry or 0`), then `test rax, rax`.
const LOOKUP_CALL_AT: usize = 0xC3_25A1;
const LOOKUP_CALL: [u8; 27] = [
    0x48, 0x8D, 0x54, 0x24, 0x24, 0x45, 0x31, 0xC0, 0x44, 0x89, 0xCB, 0x31, 0xFF, 0xC7, 0x02, 0xFF, 0xFF, 0x3F, 0x00, 0xE8, 0x57, 0xD2,
    0x48, 0xFF, 0x48, 0x85, 0xC0,
];
const LOOKUP: usize = 0xB_F810;
/// `mov rcx, [rip+...]` at `+0xC325C2`, which loads the pool from [`POOL`].
const POOL_LOAD_AT: usize = 0xC3_25C2;
const POOL_LOAD: [u8; 7] = [0x48, 0x8B, 0x0D, 0x97, 0xA3, 0xDB, 0x09];

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static EMPTY_TAKES: AtomicU64 = AtomicU64::new(0);

type Take = extern "system" fn(u32, usize, *const usize, usize, u32) -> usize;
type Lookup = extern "system" fn(usize, *mut u32, usize) -> usize;

/// The pool's header as the take reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    storage: usize,
    count: u32,
    in_use: u32,
    head: u32,
}

/// Why the pool answered nothing, if the pool is the reason.
fn why(h: Header) -> Option<String> {
    if h.storage == 0 {
        Some(format!("its storage for {} elements was never made", h.count))
    } else if h.head == EMPTY {
        Some(format!("every element is taken ({} in use of {})", h.in_use, h.count))
    } else {
        None
    }
}

/// The pool's header now, `None` before the title made the pool.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base`.
unsafe fn header(base: usize) -> Option<Header> {
    // SAFETY: the title's global, and the pool it points at, laid out as
    // the take reads it; read as the take does, without its lock (it has none).
    unsafe {
        let pool = ((base + POOL) as *const usize).read_volatile();
        if pool == 0 {
            return None;
        }
        let u32_at = |at: usize| ((pool + at) as *const u32).read_volatile();
        Some(Header {
            storage: ((pool + STORAGE_AT) as *const usize).read_volatile(),
            count: u32_at(COUNT_AT),
            in_use: u32_at(IN_USE_AT),
            head: u32_at(HEAD_AT),
        })
    }
}

extern "system" fn take(kind: u32, source: usize, key: *const usize, flag: usize, extra: u32) -> usize {
    // SAFETY: the function as it was, stored before the hook could be reached.
    let original: Take = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    let got = original(kind, source, key, flag, extra);
    // The title's own empty answer for an unknown key: `key` null or naming none.
    // SAFETY: the take itself read `*key` when `key` is a pointer of the title's.
    if got != 0 || key.is_null() || unsafe { key.read() } == 0 {
        return got;
    }
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the retail image, at the base stored before the hook was placed.
    let Some(reason) = unsafe { header(base) }.and_then(why) else {
        return got;
    };
    // The title's lookup, as the take calls it: a key it does not know is the
    // take's own empty answer, whatever the pool.
    // SAFETY: the title's function (its call compared at install), which
    // reads its tables and writes only `slot`; `key` was read by the take.
    let known = unsafe {
        let lookup: Lookup = std::mem::transmute(base + LOOKUP);
        let mut slot = 0x3F_FFFFu32;
        lookup(key.read(), &mut slot, 0) != 0
    };
    if known {
        let n = EMPTY_TAKES.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::warn!(
                "pool empty: a take from the game's pool (title+{POOL:#x}) came back with nothing in place of stopping the game at title+{STOP:#x}: {reason}; {n} so far ({SWITCH})"
            );
        }
    }
    got
}

/// Whether the guard is asked for: unset or anything but `0` / `off`.
fn wanted(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// What was placed.
#[derive(Debug, PartialEq, Eq)]
enum Placed {
    Nothing(String),
    StopOnly(String),
    StopAndCount,
}

/// Compares every site, then turns the stop, then wraps the take; any byte
/// that differs places nothing, and a wrap that fails keeps the turned stop
/// (it stands alone) without the count.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
unsafe fn place(base: usize) -> Placed {
    for (rva, bytes) in [
        (TAKE, &TAKE_ENTRY[..]),
        (ANSWER, &ANSWER_OLD[..]),
        (EMPTY_TEST_AT, &EMPTY_TEST[..]),
        (NO_STORAGE_TEST_AT, &NO_STORAGE_TEST[..]),
        (POOL_LOAD_AT, &POOL_LOAD[..]),
        (LOOKUP_CALL_AT, &LOOKUP_CALL[..]),
    ] {
        // SAFETY: the mapped image, by contract.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } != bytes {
            return Placed::Nothing(format!("title+{rva:#x} is not the code read"));
        }
    }
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: whole instructions compared above; the trap is reached only by
    // the two branches read, and the `xor` after it by nothing.
    if let Err(e) = unsafe { clancy_loader::patch(base + ANSWER, &ANSWER_OLD, &ANSWER_NEW) } {
        return Placed::Nothing(format!("the stop at title+{STOP:#x} not turned: {e}"));
    }
    // SAFETY: the take's entry, whole instructions with no RIP-relative
    // operand, compared above; `take` has its signature; no title code runs.
    match unsafe { clancy_loader::detour(base + TAKE, &TAKE_ENTRY, &[], take as *const () as usize, &ORIGINAL) } {
        Ok(()) => Placed::StopAndCount,
        Err(e) => Placed::StopOnly(format!("the take at title+{TAKE:#x} not wrapped: {e}")),
    }
}

/// Turns the pool take's stop into its empty answer, in the image at `base`,
/// if it is build 1.0.2.1 and `CLANCY_POOL_EMPTY_GUARD` is not `0`. Call
/// before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if ONCE.set(()).is_err() || !wanted(std::env::var(SWITCH).ok().as_deref()) {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::info!("pool empty: none for this build ({SWITCH}); a take from an empty pool still stops the game");
        return;
    }
    // SAFETY: the retail image (its hash), mapped at `base`; no title code runs yet.
    match unsafe { place(base) } {
        Placed::StopAndCount => tracing::info!(
            "pool empty: a take from the game's element pool that finds it empty answers nothing in place of stopping at title+{STOP:#x} ({SWITCH})"
        ),
        Placed::StopOnly(why) => tracing::warn!("pool empty: the stop at title+{STOP:#x} is turned, but {why}; empty takes are not counted"),
        Placed::Nothing(why) => tracing::warn!("pool empty: {why}; nothing placed, a take from an empty pool still stops the game"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_on_unless_zero() {
        assert!(wanted(None));
        assert!(wanted(Some("1")));
        assert!(!wanted(Some("0")));
        assert!(!wanted(Some(" OFF ")));
    }

    #[test]
    fn the_turned_stop_jumps_back_to_the_empty_answer() {
        let all: Vec<_> = iced_x86::Decoder::with_ip(64, &ANSWER_NEW, ANSWER as u64, 0).into_iter().collect();
        let at: Vec<u64> = all.iter().map(|i| i.ip()).collect();
        assert_eq!(at, [ANSWER as u64, ANSWER as u64 + 2, STOP as u64, STOP as u64 + 2]);
        assert_eq!(all[2].near_branch_target(), ANSWER as u64);
        // The answer's jump is the title's, unchanged: to the epilogue that returns RDI.
        assert_eq!(all[1].near_branch_target(), all[1].ip() + 5 + 0xA6);
        assert_eq!(ANSWER_OLD[..7], ANSWER_NEW[..7]);
        // Both tests branch to the stop.
        assert_eq!(EMPTY_TEST_AT + 7 + EMPTY_TEST[6] as usize, STOP);
        assert_eq!(NO_STORAGE_TEST_AT + 5 + NO_STORAGE_TEST[4] as usize, STOP);
        assert_eq!(u32::from_le_bytes(EMPTY_TEST[1..5].try_into().unwrap()), EMPTY);
        let d = i32::from_le_bytes(POOL_LOAD[3..7].try_into().unwrap());
        assert_eq!((POOL_LOAD_AT + 7).wrapping_add_signed(d as isize), POOL);
        let d = i32::from_le_bytes(LOOKUP_CALL[20..24].try_into().unwrap());
        assert_eq!((LOOKUP_CALL_AT + 24).wrapping_add_signed(d as isize), LOOKUP);
    }

    #[test]
    fn only_a_full_or_unbacked_pool_is_the_reason() {
        let h = Header { storage: 0x1000, count: 64, in_use: 64, head: EMPTY };
        assert_eq!(why(h).as_deref(), Some("every element is taken (64 in use of 64)"));
        assert_eq!(why(Header { storage: 0, ..h }).as_deref(), Some("its storage for 64 elements was never made"));
        assert_eq!(why(Header { head: 5, ..h }), None);
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds_and_the_turned_take_answers_nothing() {
        let base = crate::title_exe::mapped();
        // SAFETY: the copy, which no other test changes at these sites.
        unsafe {
            for (rva, bytes) in [
                (TAKE, &TAKE_ENTRY[..]),
                (ANSWER, &ANSWER_OLD[..]),
                (EMPTY_TEST_AT, &EMPTY_TEST[..]),
                (NO_STORAGE_TEST_AT, &NO_STORAGE_TEST[..]),
                (POOL_LOAD_AT, &POOL_LOAD[..]),
                (LOOKUP_CALL_AT, &LOOKUP_CALL[..]),
            ] {
                assert_eq!(std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()), bytes, "{rva:#x}");
            }
            clancy_loader::patch(base + ANSWER, &ANSWER_OLD, &ANSWER_NEW).expect("turned");
            // The title's own code from the empty list's test on, entered
            // with RAX the head of a pool that has nothing free and the
            // take's frame (its six registers, then its 0x28 bytes) built as
            // its entry builds it, so that its epilogue returns here.
            let mut pool = [0u64; 8];
            pool[HEAD_AT / 8] = u64::from(EMPTY);
            let got: u64;
            std::arch::asm!(
                "call 2f",
                "jmp 3f",
                "2:",
                "push r15", "push r14", "push rsi", "push rdi", "push rbp", "push rbx",
                "sub rsp, 0x28",
                "mov rax, [rcx + 0x20]",
                "jmp {at}",
                "3:",
                at = in(reg) base + EMPTY_TEST_AT,
                in("rcx") pool.as_ptr(),
                out("rax") got,
            );
            assert_eq!(got, 0);
        }
    }
}
