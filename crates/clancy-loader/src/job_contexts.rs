//! A batch of the title's frame jobs that finds no batch context free waits
//! for one (build 1.0.2.1).
//!
//! Each batch of a parallel loop of the title's frame task graph takes one
//! context from a pool made once at boot (title+0x8F65B0, the take): it pops
//! the pool's free list, a 64-bit head at pool+0x20 changed with `lock
//! cmpxchg`, whose low 17 bits are the first free context's index and read
//! 0x1FFFE when none is free. Then the take jumps to an `int3`
//! (title+0x8F67E7) and the game ends. The last job of a batch gives its
//! context back. With the job workers short of processor time (six cores,
//! a game or a video call next to it, Wine), batches are begun faster than
//! the ones in flight finish, and the pool runs dry for a few milliseconds.
//!
//! At that `int3`, and only there with the registers the take leaves on its
//! way from the empty test (the empty index in `eax`, `rsi` as the take set
//! it before the test: the take's other jump to the same `int3`, for a
//! context with no storage, has `rsi` 0), the thread waits 1 ms at a time,
//! for at most 5 s, until the head shows a free context, and goes on at the
//! take's own reload of the pool and its head (title+0x8F6607). The title's
//! `lock cmpxchg` then decides which thread gets it, so two threads that
//! waited at once cannot both have it. No context in 5 s: the `int3` goes on
//! as before and the game ends there. The code is compared byte for byte
//! before the wait is turned on, and again before each wait.
//!
//! `CLANCY_JOB_CONTEXT_WAIT=0` (read by the caller) leaves the `int3`.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{EXCEPTION_BREAKPOINT, GetLastError, SetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS;

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The image's pointer to the pool, and in the pool the free list's head.
pub(crate) const POOL: usize = 0x99A_AD38;
pub(crate) const FREE_HEAD: usize = 0x20;
/// The head's index bits, and the index there when no context is free.
const FREE_INDEX: u64 = 0x1_FFFF;
pub(crate) const FREE_NONE: u64 = 0x1_FFFE;

/// The take's reload of the pool and its head, its test of the head and the
/// jump to the `int3` when it reads empty: `mov rcx, [rip+POOL]; mov rax,
/// [rcx+20h]; cmp eax, 1FFFEh; je STOP`.
pub(crate) const RELOAD: usize = 0x8F_6607;
pub(crate) const RELOAD_CODE: [u8; 22] = [
    0x48, 0x8B, 0x0D, 0x2A, 0x47, 0x0B, 0x09, 0x48, 0x8B, 0x41, 0x20, 0x3D, 0xFE, 0xFF, 0x01, 0x00, 0x0F, 0x84, 0xCA, 0x01, 0x00, 0x00,
];
/// The `int3`.
pub(crate) const STOP: usize = 0x8F_67E7;
/// `rsi` from the take's `movabs rsi, 0FFFFFFFF00000000h` (title+0x8F65D6)
/// until the context is taken.
pub(crate) const EMPTY_RSI: u64 = 0xFFFF_FFFF_0000_0000;

/// The longest wait; then the game ends where it did.
const WAIT_MOST: Duration = Duration::from_secs(5);

/// The image the wait is on for, 0 for none.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Waits that found a context, the longest of them (us), and those that
/// did not.
static WAITED: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);
static GAVE_UP: AtomicU64 = AtomicU64::new(0);

/// Turns the wait on for the image at `base` whose BLAKE3 is `blake3_hex`,
/// once its code is the code read. Call before the title runs.
pub fn wait_for_job_contexts(blake3_hex: &str, base: usize) -> Result<(), String> {
    if blake3_hex != RETAIL_BUILD {
        return Err("none for this build".into());
    }
    let read = |at: usize, buf: &mut [u8]| read_code(at, buf);
    if !code_is_the_builds(base, read) {
        return Err(format!("the code at title+{RELOAD:#x} or title+{STOP:#x} is not the code read"));
    }
    BASE.store(base, Relaxed);
    Ok(())
}

/// Fills `buf` from `at` if that much is readable there.
fn read_code(at: usize, buf: &mut [u8]) -> bool {
    if at == 0 || !crate::crash::readable(at, buf.len()) {
        return false;
    }
    // SAFETY: `buf.len()` bytes at `at` are committed readable memory.
    unsafe { std::ptr::copy_nonoverlapping(at as *const u8, buf.as_mut_ptr(), buf.len()) };
    true
}

/// Whether the take's reload and its `int3` in the image at `base` are as
/// read. No allocation: it runs in the exception handler too.
fn code_is_the_builds(base: usize, read: impl Fn(usize, &mut [u8]) -> bool) -> bool {
    let (mut reload, mut stop) = ([0u8; RELOAD_CODE.len()], [0u8; 1]);
    let (Some(r), Some(s)) = (base.checked_add(RELOAD), base.checked_add(STOP)) else {
        return false;
    };
    read(r, &mut reload) && reload == RELOAD_CODE && read(s, &mut stop) && stop == [0xCC]
}

/// What a breakpoint is to the wait.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Not the take's empty pool: left to the handlers after.
    Other,
    /// The take's empty pool, a context came back: go on at the reload.
    Resume(usize),
    /// The take's empty pool, no context in time (or the pool cannot be
    /// read): the game ends there.
    Ends,
}

/// What a breakpoint (`flags` its record's; at `address`, `rip` the
/// context's) with `rax` and `rsi` is, in the image at `base`; `head` reads
/// the pool's head (`None` when it cannot), `pause` waits a little, the
/// wait lasting at most `most`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn at_stop(
    base: usize,
    flags: u32,
    address: usize,
    rip: usize,
    rax: u64,
    rsi: u64,
    read: impl Fn(usize, &mut [u8]) -> bool,
    mut head: impl FnMut() -> Option<u64>,
    mut pause: impl FnMut(),
    most: Duration,
) -> Stop {
    // Windows reports the `int3` itself, some others the byte after it.
    let at_stop = |pc: usize| matches!(pc.checked_sub(base), Some(rva) if rva == STOP || rva == STOP + 1);
    // The take compares all of `eax`; the head's upper half is a tag.
    if base == 0 || flags != 0 || !at_stop(address) || !at_stop(rip) || rax as u32 != FREE_NONE as u32 || rsi != EMPTY_RSI {
        return Stop::Other;
    }
    if !code_is_the_builds(base, read) {
        return Stop::Other;
    }
    let began = Instant::now();
    loop {
        match head() {
            Some(h) if h & FREE_INDEX != FREE_NONE => return Stop::Resume(base + RELOAD),
            Some(_) if began.elapsed() < most => pause(),
            _ => return Stop::Ends,
        }
    }
}

/// The pool's head in the image at `base`, if the pool is there.
fn pool_head(base: usize) -> Option<u64> {
    let mut word = [0u8; 8];
    if !read_code(base + POOL, &mut word) {
        return None;
    }
    let pool = usize::from_le_bytes(word);
    let at = pool.checked_add(FREE_HEAD)?;
    if pool == 0 || at % 8 != 0 || !crate::crash::readable(at, 8) {
        return None;
    }
    // SAFETY: an aligned readable u64, which the title changes only with
    // `lock cmpxchg`: read whole.
    Some(unsafe { (*(at as *const AtomicU64)).load(std::sync::atomic::Ordering::Acquire) })
}

/// For the vectored handler: the take's `int3` on an empty pool waits for a
/// context and goes on at the take's reload (`true`: continue execution).
/// See the module's notes.
///
/// # Safety
/// `info` comes from the system, for an exception being dispatched on this
/// thread, with its record and context non-null.
pub(crate) unsafe fn waited_for_a_context(info: *mut EXCEPTION_POINTERS) -> bool {
    let base = BASE.load(Relaxed);
    // SAFETY: the caller checked both pointers.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    if base == 0 || record.ExceptionCode != EXCEPTION_BREAKPOINT {
        return false;
    }
    // The probes and the sleeps may change this thread's last error, which
    // the title's code around the take must not see change.
    // SAFETY: reads this thread's last error only.
    let last = unsafe { GetLastError() };
    let began = Instant::now();
    let stop = at_stop(
        base,
        record.ExceptionFlags,
        record.ExceptionAddress as usize,
        context.Rip as usize,
        context.Rax,
        context.Rsi,
        read_code,
        || pool_head(base),
        || std::thread::sleep(Duration::from_millis(1)),
        WAIT_MOST,
    );
    let took = began.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    // SAFETY: writes this thread's last error only, as it was.
    unsafe { SetLastError(last) };
    match stop {
        Stop::Other => false,
        Stop::Resume(at) => {
            context.Rip = at as u64;
            let n = WAITED.fetch_add(1, Relaxed) + 1;
            let longest = LONGEST_US.fetch_max(took, Relaxed).max(took);
            if n.is_power_of_two() {
                tracing::warn!(
                    "job contexts: a batch of the game's frame jobs found every batch context taken (the game would end at \
                     title+{STOP:#x}); it waited {:.1} ms for one to come back and goes on ({n} times so far, the longest \
                     {:.1} ms; said at the 1st, 2nd, 4th... time; CLANCY_JOB_CONTEXT_WAIT=0 ends the game there instead)",
                    took as f64 / 1000.0,
                    longest as f64 / 1000.0
                );
            }
            true
        }
        Stop::Ends => {
            if GAVE_UP.fetch_add(1, Relaxed) == 0 {
                tracing::error!(
                    "job contexts: a batch of the game's frame jobs found every batch context taken and none came back in \
                     {:.1} s: the game ends at title+{STOP:#x} as it did before",
                    took as f64 / 1_000_000.0
                );
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE_AT: usize = 0x7ff6_1000_0000;

    /// The build's code at the reload and the stop, with `patch` over it.
    fn code(patch: Option<(usize, u8)>) -> impl Fn(usize, &mut [u8]) -> bool {
        let mut reload = RELOAD_CODE.to_vec();
        let mut stop = vec![0xCCu8];
        if let Some((at, byte)) = patch {
            if at == STOP {
                stop[0] = byte;
            } else {
                reload[at - RELOAD] = byte;
            }
        }
        move |at: usize, buf: &mut [u8]| {
            let (start, bytes) = if at == BASE_AT + RELOAD { (at, &reload) } else { (BASE_AT + STOP, &stop) };
            if at != start || buf.len() != bytes.len() {
                return false;
            }
            buf.copy_from_slice(bytes);
            true
        }
    }

    #[test]
    fn the_reload_reads_the_pools_head_and_jumps_to_the_stop() {
        let rel = |at: usize| i32::from_le_bytes(RELOAD_CODE[at..at + 4].try_into().unwrap()) as isize;
        assert_eq!((RELOAD + 7).wrapping_add_signed(rel(3)), POOL);
        assert_eq!(RELOAD_CODE[10] as usize, FREE_HEAD);
        assert_eq!(rel(12) as u64, FREE_NONE);
        assert_eq!((RELOAD + RELOAD_CODE.len()).wrapping_add_signed(rel(18)), STOP);
    }

    fn stop_with(rip: usize, rax: u64, rsi: u64, heads: &[Option<u64>], read: impl Fn(usize, &mut [u8]) -> bool) -> (Stop, usize) {
        let mut at = 0;
        let mut pauses = 0;
        let stop = at_stop(
            BASE_AT,
            0,
            BASE_AT + STOP,
            rip,
            rax,
            rsi,
            read,
            || {
                at += 1;
                heads.get(at - 1).copied().flatten()
            },
            || pauses += 1,
            Duration::from_secs(60),
        );
        (stop, pauses)
    }

    #[test]
    fn the_empty_take_waits_until_a_context_is_free_and_reloads() {
        let rip = BASE_AT + STOP;
        let empty = Some(FREE_NONE | 0x0003_0000_0000);
        // Free at once, after two looks, and with the int3 reported past itself.
        assert_eq!(stop_with(rip, FREE_NONE, EMPTY_RSI, &[Some(5)], code(None)), (Stop::Resume(BASE_AT + RELOAD), 0));
        assert_eq!(stop_with(rip, FREE_NONE | 0xAB << 40, EMPTY_RSI, &[empty, empty, Some(2)], code(None)), (Stop::Resume(BASE_AT + RELOAD), 2));
        assert_eq!(stop_with(rip + 1, FREE_NONE, EMPTY_RSI, &[Some(0)], code(None)).0, Stop::Resume(BASE_AT + RELOAD));
        // A pool that cannot be read: the game ends there.
        assert_eq!(stop_with(rip, FREE_NONE, EMPTY_RSI, &[None], code(None)), (Stop::Ends, 0));
    }

    #[test]
    fn a_wait_ends_when_its_time_is_up() {
        let mut pauses = 0;
        let stop = at_stop(
            BASE_AT,
            0,
            BASE_AT + STOP,
            BASE_AT + STOP,
            FREE_NONE,
            EMPTY_RSI,
            code(None),
            || Some(FREE_NONE),
            || {
                pauses += 1;
                std::thread::sleep(Duration::from_millis(2));
            },
            Duration::from_millis(20),
        );
        assert_eq!(stop, Stop::Ends);
        assert!((5..=11).contains(&pauses), "{pauses}");
    }

    #[test]
    fn any_other_breakpoint_is_left_alone() {
        let rip = BASE_AT + STOP;
        let free = [Some(1)];
        // The no-storage jump (rsi 0), another eax, another place.
        assert_eq!(stop_with(rip, FREE_NONE, 0, &free, code(None)).0, Stop::Other);
        assert_eq!(stop_with(rip, FREE_NONE | 0x2_0000, EMPTY_RSI, &free, code(None)).0, Stop::Other);
        assert_eq!(stop_with(rip, 5, EMPTY_RSI, &free, code(None)).0, Stop::Other);
        assert_eq!(stop_with(rip + 2, FREE_NONE, EMPTY_RSI, &free, code(None)).0, Stop::Other);
        assert_eq!(stop_with(rip - 1, FREE_NONE, EMPTY_RSI, &free, code(None)).0, Stop::Other);
        // A continuing exception, an address elsewhere, no image.
        let other = |flags: u32, address: usize, base: usize| {
            at_stop(base, flags, address, rip, FREE_NONE, EMPTY_RSI, code(None), || Some(1), || {}, Duration::ZERO)
        };
        assert_eq!(other(1, rip, BASE_AT), Stop::Other);
        assert_eq!(other(0, rip + 7, BASE_AT), Stop::Other);
        assert_eq!(other(0, rip, 0), Stop::Other);
        // Code that is not the build's, byte by byte, or cannot be read.
        for at in (RELOAD..RELOAD + RELOAD_CODE.len()).chain([STOP]) {
            let byte = if at == STOP { 0x90 } else { RELOAD_CODE[at - RELOAD] ^ 0xFF };
            assert_eq!(stop_with(rip, FREE_NONE, EMPTY_RSI, &free, code(Some((at, byte)))).0, Stop::Other, "{at:#x}");
        }
        assert_eq!(stop_with(rip, FREE_NONE, EMPTY_RSI, &free, |_: usize, _: &mut [u8]| false).0, Stop::Other);
    }

    #[test]
    fn the_wait_is_turned_on_only_for_the_build_with_its_code() {
        let mut image = vec![0u8; STOP + 1];
        let base = image.as_mut_ptr() as usize;
        assert!(wait_for_job_contexts("another build", base).is_err());
        assert!(wait_for_job_contexts(RETAIL_BUILD, base).is_err());
        image[RELOAD..RELOAD + RELOAD_CODE.len()].copy_from_slice(&RELOAD_CODE);
        assert!(wait_for_job_contexts(RETAIL_BUILD, base).is_err());
        image[STOP] = 0xCC;
        assert!(wait_for_job_contexts(RETAIL_BUILD, base).is_ok());
        assert_eq!(BASE.swap(0, Relaxed), base);
    }

    #[test]
    fn the_pools_head_is_read_through_the_images_pointer() {
        #[repr(align(8))]
        struct Pool([u64; 8]);
        let mut image = vec![0u8; POOL + 8];
        let base = image.as_mut_ptr() as usize;
        assert_eq!(pool_head(base), None);
        let mut pool = Pool([0; 8]);
        pool.0[FREE_HEAD / 8] = FREE_NONE | 7 << 32;
        image[POOL..].copy_from_slice(&(pool.0.as_mut_ptr() as usize).to_le_bytes());
        assert_eq!(pool_head(base), Some(FREE_NONE | 7 << 32));
    }
}
