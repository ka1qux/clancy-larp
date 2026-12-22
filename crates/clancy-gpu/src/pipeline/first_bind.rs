//! The first `SetPipelineState` of each host pipeline, one thread at a time.
//!
//! The title records its lists on several threads, and a new pipeline can be bound for the first
//! time on two of them at once (or on one of them while a worker uses a mesh pipeline once ahead
//! of its first draw, `make::warm_mesh`). D3D12 allows that, but NVIDIA's driver has been seen to
//! fault on it: two threads at the same instruction of `nvwgf2umx.dll` on the same driver object,
//! reading `0x444` through a null pointer, or a fast fail (0xC0000409) a moment later. The driver
//! seems to finish part of a pipeline at its first bind without guarding that against a second
//! thread. So the first bind of a pipeline is made under a lock; the threads that bind the same
//! pipeline meanwhile wait, and every later bind costs one acquire load. The locks are striped by
//! the pipeline's address, so first binds of different pipelines mostly still run side by side.
//! `CLANCY_PSO_FIRST_BIND_LOCK=0` turns it off.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Whether a first bind of a host pipeline has returned ([`FirstBind::run`]).
#[derive(Default)]
pub(crate) struct FirstBind(AtomicBool);

/// The lock stripes: a power of two.
const STRIPES: usize = 64;

static LOCKS: [Mutex<()>; STRIPES] = [const { Mutex::new(()) }; STRIPES];

/// `CLANCY_PSO_FIRST_BIND_LOCK`, read once.
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("CLANCY_PSO_FIRST_BIND_LOCK").ok().as_deref());
        if !on {
            tracing::info!("pipelines: first binds are not made one at a time (CLANCY_PSO_FIRST_BIND_LOCK=0)");
        }
        on
    })
}

/// On unless the value is `0`, `off`, `false` or `no` (any case, the spaces around it left out).
fn asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|off| v.trim().eq_ignore_ascii_case(off)))
}

/// The stripe of the pipeline at `key`. Its low bits are alignment, so the address is mixed first.
fn stripe(key: usize) -> usize {
    let mixed = (key as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> 58) as usize & (STRIPES - 1)
}

impl FirstBind {
    /// Runs `bind` for the pipeline at `key` (its host object's address): under its stripe's lock
    /// until a first bind of it has returned, then with no lock.
    pub(crate) fn run<R>(&self, key: usize, bind: impl FnOnce() -> R) -> R {
        // (Acquire: what the first bind did comes before this one.)
        if self.0.load(Ordering::Acquire) || !enabled() {
            return bind();
        }
        self.run_locked(key, bind)
    }

    #[cold]
    #[inline(never)]
    fn run_locked<R>(&self, key: usize, bind: impl FnOnce() -> R) -> R {
        // (`SetPipelineState` returns nothing and does not call back into the layer: a poisoned
        // stripe guards nothing left half done.)
        let _held = LOCKS[stripe(key)].lock().unwrap_or_else(|e| e.into_inner());
        let out = bind();
        self.0.store(true, Ordering::Release);
        out
    }

    #[cfg(test)]
    fn done(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_is_on_unless_said_off() {
        for on in [None, Some(""), Some("1"), Some("on"), Some(" yes ")] {
            assert!(asked(on), "{on:?}");
        }
        for off in [Some("0"), Some(" off\r"), Some("FALSE"), Some("No")] {
            assert!(!asked(off), "{off:?}");
        }
    }

    #[test]
    fn aligned_addresses_spread_over_the_stripes() {
        let used: std::collections::HashSet<usize> = (0..256usize).map(|i| stripe(0x1_2340_0000 + i * 0x100)).collect();
        assert!(used.iter().all(|&s| s < STRIPES));
        assert!(used.len() > STRIPES / 2, "{} stripes used", used.len());
    }

    /// Eight threads binding one new pipeline at once: never two first binds together; once one
    /// has returned, a bind takes no lock (here while this thread holds the stripe).
    #[test]
    fn first_binds_of_one_pipeline_never_overlap_and_later_ones_take_no_lock() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let first = FirstBind::default();
        let inside = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let key = 0x7ff0_1234_5670;
        let bind = || {
            let now = inside.fetch_add(1, SeqCst) + 1;
            most.fetch_max(now, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(2));
            inside.fetch_sub(1, SeqCst);
        };
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    first.run(key, bind);
                });
            }
        });
        assert!(first.done());
        assert_eq!(most.load(SeqCst), 1, "first binds overlapped");
        let _held = LOCKS[stripe(key)].lock().unwrap();
        assert_eq!(first.run(key, || 7), 7);
    }
}
