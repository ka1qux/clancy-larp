//! `CLANCY_TITLE_FAST_SCAN`: a function of the title's (`+0x4DA9EC0`, with
//! the graphics context) first calls a function of its own over the context
//! and then sweeps 2,248 slots of eight bytes in it (`+0xDB40` to
//! `+0x12180`, two loops one after the other): for each slot that is not
//! zero it calls `+0x4DA9F50` with the context and the slot's value, then
//! zeroes the slot. Nearly all slots are zero, and the loops read them one
//! by one. Here the same sweep reads them 128 bytes at a time with AVX2,
//! and looks at the slots one by one only in a block that holds something:
//! the same calls, with the same values, in the same order, each slot read
//! when the sweep comes to it (after the calls before it, as the title's
//! loop reads it) and zeroed after its call.
//!
//! Only on a processor with AVX2 (the title's loop stays on one without).
//! On by default; `CLANCY_TITLE_FAST_SCAN=0` leaves the title's loops;
//! `CLANCY_AB` can turn it on and off by phases.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub(super) const SWITCH: &str = "CLANCY_TITLE_FAST_SCAN";

/// The function, all of it as read in build 1.0.2.1's executable.
pub(super) const AT: usize = 0x4DA_9EC0;
const FUNCTION: [u8; 129] = [
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0xE8, 0x42, 0x0B, 0x0E, 0x00, 0xBF, 0x40, 0xDB, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66,
    0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x14, 0x3E, 0x48, 0x85, 0xD2, 0x75, 0x0F, 0x48, 0x83, 0xC7, 0x08, 0x48,
    0x81, 0xFF, 0x00, 0xE8, 0x00, 0x00, 0x75, 0xEA, 0xEB, 0x12, 0x48, 0x89, 0xF1, 0xE8, 0x50, 0x00, 0x00, 0x00, 0x48, 0xC7, 0x04, 0x3E, 0x00,
    0x00, 0x00, 0x00, 0xEB, 0xDF, 0xBF, 0x00, 0xE8, 0x00, 0x00, 0x90, 0x48, 0x8B, 0x14, 0x3E, 0x48, 0x85, 0xD2, 0x75, 0x0F, 0x48, 0x83, 0xC7,
    0x08, 0x48, 0x81, 0xFF, 0x80, 0x21, 0x01, 0x00, 0x75, 0xEA, 0xEB, 0x12, 0x48, 0x89, 0xF1, 0xE8, 0x20, 0x00, 0x00, 0x00, 0x48, 0xC7, 0x04,
    0x3E, 0x00, 0x00, 0x00, 0x00, 0xEB, 0xDF, 0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xC3,
];
/// Its entry, moved by the detour: `push rsi; push rdi; sub rsp, 28h`.
const ENTRY: usize = 6;
/// What it calls first, and for each slot (the targets of its calls).
const FIRST_CALL: usize = 0x4E8_AA10;
const EACH_CALL: usize = 0x4DA_9F50;
/// The slots, in bytes from the context.
pub(super) const SLOTS: std::ops::Range<usize> = 0xDB40..0x1_2180;

type First = extern "win64" fn(usize);
pub(super) type Each = extern "win64" fn(usize, u64);

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The phase bit when it turns on and off by phases, else `u32::MAX`.
static PHASE: AtomicU32 = AtomicU32::new(u32::MAX);

/// The title's sweep, slot by slot.
///
/// # Safety
/// `context + SLOTS` is readable and writable and `each` may be called with
/// the context and a slot's value.
#[cfg(test)]
pub(super) unsafe fn sweep_slot_by_slot(context: usize, each: Each) {
    for at in SLOTS.step_by(8) {
        let slot = (context + at) as *mut u64;
        // SAFETY: by contract.
        unsafe {
            let value = slot.read_volatile();
            if value != 0 {
                each(context, value);
                slot.write_volatile(0);
            }
        }
    }
}

/// The slots of `first..end` one by one: each that holds something called and zeroed.
///
/// # Safety
/// As [`sweep`].
#[inline(always)]
unsafe fn one_by_one(context: usize, first: usize, end: usize, each: Each) {
    for at in (first..end).step_by(8) {
        let slot = (context + at) as *mut u64;
        // SAFETY: by the caller's contract.
        unsafe {
            let value = slot.read_volatile();
            if value != 0 {
                each(context, value);
                slot.write_volatile(0);
            }
        }
    }
}

/// The same sweep, 128 bytes at a time while 128 are left, then 32.
///
/// # Safety
/// As [`sweep_slot_by_slot`], on a processor with AVX2.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn sweep(context: usize, each: Each) {
    use std::arch::x86_64::{__m256i, _mm256_loadu_si256, _mm256_or_si256, _mm256_testz_si256};
    const WIDE: usize = 128;
    const NARROW: usize = 32;
    let mut at = SLOTS.start;
    // SAFETY: inside `context + SLOTS`, by contract; unaligned loads.
    unsafe {
        while at + WIDE <= SLOTS.end {
            let p = (context + at) as *const __m256i;
            let any = _mm256_or_si256(
                _mm256_or_si256(_mm256_loadu_si256(p), _mm256_loadu_si256(p.add(1))),
                _mm256_or_si256(_mm256_loadu_si256(p.add(2)), _mm256_loadu_si256(p.add(3))),
            );
            if _mm256_testz_si256(any, any) == 0 {
                one_by_one(context, at, at + WIDE, each);
            }
            at += WIDE;
        }
        while at + NARROW <= SLOTS.end {
            let v = _mm256_loadu_si256((context + at) as *const __m256i);
            if _mm256_testz_si256(v, v) == 0 {
                one_by_one(context, at, at + NARROW, each);
            }
            at += NARROW;
        }
        one_by_one(context, at, SLOTS.end, each);
    }
}

/// In place of the title's function.
extern "win64" fn swept(context: usize) {
    let phase = PHASE.load(Ordering::Relaxed);
    if phase != u32::MAX && !clancy_gpu::ab_switch_on(phase) {
        // SAFETY: the detour stored the function as it was before the hook
        // could be reached; same signature.
        let original: First = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        return original(context);
    }
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's own functions, called as its code calls them.
    let (first, each): (First, Each) = unsafe { (std::mem::transmute(base + FIRST_CALL), std::mem::transmute(base + EACH_CALL)) };
    first(context);
    // SAFETY: the context the title passed, as its loops address it; placed
    // only with AVX2.
    unsafe { sweep(context, each) };
}

/// Places the sweep.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
pub(super) unsafe fn install(base: usize, phase: Option<u32>) -> Result<(), String> {
    if !std::arch::is_x86_feature_detected!("avx2") {
        return Err("this processor has no AVX2".into());
    }
    // SAFETY: inside the mapped image, by contract.
    if !unsafe { super::holds(base, AT, &FUNCTION) } {
        return Err(format!("title+{AT:#x} is not the code read"));
    }
    BASE.store(base, Ordering::Relaxed);
    PHASE.store(phase.unwrap_or(u32::MAX), Ordering::Relaxed);
    // SAFETY: the function's entry, whole instructions no branch enters
    // (the tests read every branch of the image), no title code runs yet.
    unsafe { clancy_loader::detour(base + AT, &FUNCTION[..ENTRY], &[], swept as *const () as usize, &ORIGINAL) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn the_function_read_calls_and_sweeps_what_is_said() {
        let all: Vec<iced_x86::Instruction> =
            iced_x86::Decoder::with_ip(64, &FUNCTION, AT as u64, 0).into_iter().collect();
        assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), FUNCTION.len());
        let calls: Vec<usize> =
            all.iter().filter(|i| i.mnemonic() == iced_x86::Mnemonic::Call).map(|i| i.near_branch_target() as usize).collect();
        assert_eq!(calls, [FIRST_CALL, EACH_CALL, EACH_CALL]);
        let bounds: Vec<u64> = all.iter().filter(|i| i.op1_kind() == iced_x86::OpKind::Immediate32 || i.op1_kind() == iced_x86::OpKind::Immediate32to64).map(|i| i.immediate(1)).filter(|&v| v != 0).collect();
        assert_eq!(bounds, [0xDB40, 0xE800, 0xE800, 0x1_2180]);
        assert_eq!(all.iter().take_while(|i| i.ip() < AT as u64 + ENTRY as u64).map(|i| i.len()).sum::<usize>(), ENTRY);
        assert_eq!((SLOTS.end - SLOTS.start) / 8, 2248);
    }

    /// What the callback saw, in order; and a slot it fills ahead of the sweep.
    static SEEN: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
    static AHEAD: AtomicUsize = AtomicUsize::new(0);

    extern "win64" fn record(context: usize, value: u64) {
        SEEN.lock().unwrap().push((context, value));
        // A value that names a slot further on fills it, as a call may.
        if value & 0xF000_0000_0000_0000 == 0xA000_0000_0000_0000 {
            let at = (value & 0xF_FFFF) as usize;
            // SAFETY: a slot of the test's context.
            unsafe { ((context + at) as *mut u64).write_volatile(0xB000_0000_0000_0000 | at as u64) };
            AHEAD.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn the_wide_sweep_calls_and_zeroes_as_the_title_s() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..64 {
            let mut a = vec![0x5A5A_5A5A_5A5A_5A5Au64; (SLOTS.end + 64) / 8];
            // Some slots filled: none, a few, runs, the first and the last, every one.
            let slots: Vec<usize> = SLOTS.step_by(8).collect();
            for &at in &slots {
                let fill = match round {
                    0 => false,
                    1 => true,
                    2 => at == SLOTS.start || at == SLOTS.end - 8,
                    _ => next() % [3, 17, 200, 2000][round % 4] == 0,
                };
                let value = if fill { 1 + next() % 1000 } else { 0 };
                a[at / 8] = value;
            }
            // A call that fills a slot further on, in the same block or a later one.
            if round > 3 {
                let i = (next() % (slots.len() as u64 - 40)) as usize;
                let (from, to) = (slots[i], slots[i + 1 + (next() % 30) as usize]);
                a[from / 8] = 0xA000_0000_0000_0000 | to as u64;
            }
            let mut b = a.clone();
            SEEN.lock().unwrap().clear();
            // SAFETY: the test's buffer holds the slots.
            unsafe { sweep_slot_by_slot(a.as_mut_ptr() as usize, record) };
            let title: Vec<u64> = SEEN.lock().unwrap().drain(..).map(|(_, v)| v).collect();
            // SAFETY: as above, with AVX2.
            unsafe { sweep(b.as_mut_ptr() as usize, record) };
            let wide: Vec<(usize, u64)> = SEEN.lock().unwrap().drain(..).collect();
            assert!(wide.iter().all(|&(c, _)| c == b.as_ptr() as usize));
            assert_eq!(wide.into_iter().map(|(_, v)| v).collect::<Vec<_>>(), title, "round {round}");
            assert_eq!(a, b, "round {round}: the slots after");
        }
        assert!(AHEAD.load(Ordering::Relaxed) > 0);
    }
}
