//! Priority inheritance for a few of the layer's locks (`CLANCY_LOCK_BOOST`,
//! off by default).
//!
//! A lock of the layer's that a frame waits behind may be held by a thread
//! that runs below the title's workers (a title thread at normal, a layer
//! thread at below normal). With every core busy, the scheduler gives the
//! cores to the workers and the holder waits for one with the lock in its
//! hand, while the threads behind the lock wait for it in turn. On a weak
//! processor (four cores) that happens far more often.
//!
//! With the switch on, a thread that finds such a lock taken raises its
//! holder to the title's top worker level ([`set_level`]; never higher,
//! never one that runs there or above already), and the holder puts its own
//! priority back as it lets go. Each holder notes itself as it takes the lock
//! ([`taken`]); the raise and the putting back are done under the holder's
//! own small lock, so a raise never lands after the holder let go
//! ([`contended`], [`letting_go`]). Off, a lock pays one relaxed load.
//!
//! A thread's handle for this is opened once, when it first takes such a
//! lock, and kept for the life of the process: closed, it could be given to
//! another thread that a late raise would then reach.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU8, AtomicU64, Ordering};

/// The switch.
const SWITCH: &str = "CLANCY_LOCK_BOOST";

/// Read once: 0 unread, 1 off, 2 on.
static ON: AtomicU8 = AtomicU8::new(0);

/// Whether holders are raised ([`SWITCH`], read at the first ask).
#[inline]
pub fn on() -> bool {
    match ON.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => read_switch(),
    }
}

#[cold]
fn read_switch() -> bool {
    let on = cfg!(windows) && crate::switch::on(SWITCH);
    if ON.compare_exchange(0, if on { 2 } else { 1 }, Ordering::Relaxed, Ordering::Relaxed).is_ok() && on {
        tracing::info!(
            "lock boost: a thread that finds one of the layer's frame locks taken raises its holder to the title's \
             top worker level until it lets go ({SWITCH})"
        );
    }
    ON.load(Ordering::Relaxed) == 2
}

/// `THREAD_PRIORITY_ABOVE_NORMAL`, the level until told ([`set_level`]).
const ABOVE_NORMAL: i32 = 1;

/// The level a holder is raised to.
static LEVEL: AtomicI32 = AtomicI32::new(ABOVE_NORMAL);

/// The title's top worker level (a relative thread priority, under time
/// critical): what a holder is raised to.
pub fn set_level(level: i32) {
    LEVEL.store(level.clamp(0, 2), Ordering::Relaxed);
}

/// Raises made, holders found at the level or above, raises put back.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The counts since the start: raises made, holders found at the level or
/// above already, raises put back.
pub fn counts() -> [u64; 3] {
    COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

/// One lock's holder.
pub struct Holder {
    /// The holding thread's handle (0: none noted).
    thread: AtomicIsize,
    /// The thread raised now (its handle; 0: none), and its level before.
    raised: AtomicIsize,
    before: AtomicI32,
    /// Held for a raise and for putting one back.
    turn: Mutex<()>,
}

impl Holder {
    pub const fn new() -> Holder {
        Holder { thread: AtomicIsize::new(0), raised: AtomicIsize::new(0), before: AtomicI32::new(0), turn: Mutex::new(()) }
    }
}

impl Default for Holder {
    fn default() -> Holder {
        Holder::new()
    }
}

thread_local! {
    /// This thread's handle that may read and set its priority (0: not
    /// opened yet; -1: refused).
    static OWN: Cell<isize> = const { Cell::new(0) };
}

/// This thread's handle ([`OWN`]), opened at the first call.
fn own() -> isize {
    let h = OWN.get();
    if h != 0 {
        return h;
    }
    let h = sys::open_own().unwrap_or(-1);
    OWN.set(h);
    h
}

/// The calling thread took the lock of `h`.
#[inline]
pub fn taken(h: &Holder) {
    if on() {
        let me = own();
        if me > 0 {
            h.thread.store(me, Ordering::SeqCst);
        }
    }
}

/// The calling thread lets the lock of `h` go: its level back if raised.
#[inline]
pub fn letting_go(h: &Holder) {
    if h.thread.load(Ordering::Relaxed) == 0 && h.raised.load(Ordering::Relaxed) == 0 {
        return;
    }
    h.thread.store(0, Ordering::SeqCst);
    let me = OWN.get();
    if me <= 0 || h.raised.load(Ordering::SeqCst) != me {
        return;
    }
    let _turn = h.turn.lock().unwrap_or_else(|e| e.into_inner());
    if h.raised.load(Ordering::SeqCst) == me {
        sys::set_own_priority(h.before.load(Ordering::Relaxed));
        h.raised.store(0, Ordering::SeqCst);
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
    }
}

/// The calling thread found the lock of `h` taken: its holder raised to the
/// level if it runs below it. Call before waiting for the lock.
pub fn contended(h: &Holder) {
    if !on() {
        return;
    }
    let holder = h.thread.load(Ordering::SeqCst);
    if holder <= 0 || h.raised.load(Ordering::Relaxed) != 0 {
        return;
    }
    let level = LEVEL.load(Ordering::Relaxed);
    let Some(now) = sys::priority(holder) else { return };
    if now >= level {
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let Ok(_turn) = h.turn.try_lock() else { return };
    if h.raised.load(Ordering::SeqCst) != 0 {
        return;
    }
    h.before.store(now, Ordering::Relaxed);
    h.raised.store(holder, Ordering::SeqCst);
    // Still held by the same thread after the mark: it will look at the
    // mark when it lets go, and wait for this turn to end. Let go already:
    // no raise.
    if h.thread.load(Ordering::SeqCst) != holder {
        h.raised.store(0, Ordering::SeqCst);
        return;
    }
    if sys::set_priority(holder, level) {
        if (COUNTS[0].fetch_add(1, Ordering::Relaxed) + 1).is_multiple_of(4096) {
            let [raised, at_level, put_back] = counts();
            tracing::info!(raised, at_level, put_back, level, "lock boost: holders raised since the start ({SWITCH})");
        }
    } else {
        h.raised.store(0, Ordering::SeqCst);
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetCurrentThreadId, GetThreadPriority, OpenThread, SetThreadPriority,
        THREAD_QUERY_INFORMATION, THREAD_SET_INFORMATION,
    };

    pub(super) fn open_own() -> Option<isize> {
        // SAFETY: plain calls for this thread; the handle is never closed.
        let h = unsafe { OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION, 0, GetCurrentThreadId()) };
        (!h.is_null()).then_some(h as isize)
    }

    /// `THREAD_PRIORITY_ERROR_RETURN`.
    const THREAD_PRIORITY_ERROR_RETURN: i32 = 0x7FFF_FFFF;

    pub(super) fn priority(thread: isize) -> Option<i32> {
        // SAFETY: a handle opened by its thread with the right to read it, never closed.
        let p = unsafe { GetThreadPriority(thread as _) };
        (p != THREAD_PRIORITY_ERROR_RETURN).then_some(p)
    }

    pub(super) fn set_priority(thread: isize, level: i32) -> bool {
        // SAFETY: as above, with the right to set it; a documented level.
        unsafe { SetThreadPriority(thread as _, level) != 0 }
    }

    pub(super) fn set_own_priority(level: i32) {
        // SAFETY: this thread's pseudo handle and the level it had.
        unsafe { SetThreadPriority(GetCurrentThread(), level) };
    }
}

#[cfg(not(windows))]
mod sys {
    pub(super) fn open_own() -> Option<isize> {
        None
    }
    pub(super) fn priority(_: isize) -> Option<i32> {
        None
    }
    pub(super) fn set_priority(_: isize, _: i32) -> bool {
        false
    }
    pub(super) fn set_own_priority(_: i32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_holder_is_raised_while_it_holds_and_set_back_as_it_lets_go() {
        use std::sync::Arc;
        use std::sync::mpsc::channel;
        ON.store(2, Ordering::Relaxed);
        set_level(1);
        let h = Arc::new(Holder::new());
        let (to_holder, held_wait) = channel::<()>();
        let (to_main, main_wait) = channel::<i32>();
        let holder = {
            let h = Arc::clone(&h);
            std::thread::spawn(move || {
                sys::set_own_priority(-1);
                taken(&h);
                to_main.send(0).unwrap();
                held_wait.recv().unwrap();
                to_main.send(sys::priority(own()).unwrap()).unwrap();
                letting_go(&h);
                to_main.send(sys::priority(own()).unwrap()).unwrap();
            })
        };
        main_wait.recv().unwrap();
        contended(&h);
        to_holder.send(()).unwrap();
        assert_eq!(main_wait.recv().unwrap(), 1, "raised while held");
        assert_eq!(main_wait.recv().unwrap(), -1, "its own level back");
        holder.join().unwrap();
        assert_eq!(h.raised.load(Ordering::SeqCst), 0);
        // Let go: nobody to raise.
        contended(&h);
        assert_eq!(h.raised.load(Ordering::SeqCst), 0);
    }
}
