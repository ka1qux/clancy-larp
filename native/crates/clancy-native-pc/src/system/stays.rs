//! How much of the memory that came back to the pool of what is streamed stays ([`super::streamed`]; `docs/PC_SYSTEM.md`, "Streamed resources").
//!
//! A page that comes from Windows is not there yet: whoever touches it first waits until it is, and is cleared. One that goes back is taken from every core
//! that knows it. So memory that goes and comes again all the time costs twice, and some of that on threads a frame waits for.
//!
//! The pool kept 256 MiB of what came back. On a PC with more than 20 GiB it keeps [`MUCH`], while there is enough left; on any other, and as soon as little
//! is left, it is what it was. `CLANCY_NATIVE_POOL_KEPT=<MiB>`: so many, on any PC, while there is enough left.
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const MIB: usize = 1 << 20;
const GIB: u64 = 1 << 30;

/// A PC with more than this has much memory. (One of 16 GiB shares it with a card that is full.)
const ROOMY: u64 = 20 * GIB;
/// What the pool keeps, and what it keeps where there is much.
pub(super) const LITTLE: usize = 256 * MIB;
const MUCH: usize = 1536 * MIB;
/// More than this nobody gets by asking.
const MOST: usize = 4096 * MIB;
/// So much Windows can still promise, or little is left. (At the end of that the game stops, however much is free.)
const PROMISED: u64 = 6 * GIB;

/// What the pool keeps now.
static POOL: AtomicUsize = AtomicUsize::new(LITTLE);

fn much(asked: Option<&str>, total: u64) -> usize {
    let by_itself = if total > ROOMY { MUCH } else { LITTLE };
    asked.and_then(|v| v.trim().parse::<usize>().ok()).map(|mib| mib.saturating_mul(MIB)).filter(|&bytes| bytes <= MOST).unwrap_or(by_itself)
}

/// Little is left, and Windows soon begins to take from everybody.
fn short([total, free, promised]: [u64; 3]) -> bool {
    free < (total / 8).clamp(2 * GIB, 6 * GIB) || promised < PROMISED
}

fn keeps(much: usize, pc: [u64; 3]) -> usize {
    if short(pc) { much.min(LITTLE) } else { much }
}

/// How many bytes of what came back the pool may keep.
pub(super) fn pool() -> usize {
    POOL.load(Relaxed)
}

/// All the PC's memory, what is free of it, and what Windows can still promise.
fn of_the_pc() -> Option<[u64; 3]> {
    // SAFETY: a plain question with a structure that says how large it is.
    unsafe {
        let mut all: MEMORYSTATUSEX = std::mem::zeroed();
        all.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut all) != 0).then_some([all.ullTotalPhys, all.ullAvailPhys, all.ullAvailPageFile])
    }
}

/// A frame begins: once a second it is looked how much there is.
pub(super) fn frame() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    static ASKED: OnceLock<usize> = OnceLock::new();
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
        return;
    }
    *last = Some(Instant::now());
    let Some(pc) = of_the_pc() else { return };
    let much = *ASKED.get_or_init(|| {
        let much = much(std::env::var("CLANCY_NATIVE_POOL_KEPT").ok().as_deref(), pc[0]);
        tracing::info!("system: up to {} MiB of what was streamed stay for the next (CLANCY_NATIVE_POOL_KEPT)", much / MIB);
        much
    });
    POOL.store(keeps(much, pc), Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn much_stays_where_there_is_much() {
        assert_eq!([8, 16, 20, 24, 64].map(|gib| much(None, gib * GIB) / MIB), [256, 256, 256, 1536, 1536]);
        assert_eq!([Some("0"), Some(" 700 "), Some("4096"), Some("4097"), Some("x"), Some("")].map(|v| much(v, 16 * GIB) / MIB), [0, 700, 4096, 256, 256, 256]);
    }

    #[test]
    fn no_more_than_before_stays_where_little_is_left() {
        let keeps = |much: usize, total: u64, free: u64, promised: u64| keeps(much * MIB, [total, free, promised].map(|gib| gib * GIB)) / MIB;
        assert_eq!([keeps(1536, 32, 5, 20), keeps(1536, 32, 3, 20), keeps(1536, 32, 5, 5), keeps(1536, 64, 5, 50)], [1536, 256, 256, 256]);
        assert_eq!([keeps(100, 32, 3, 20), keeps(256, 16, 1, 20), keeps(256, 16, 8, 20)], [100, 256, 256]);
    }
}
