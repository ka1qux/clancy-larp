//! Uploads that found no upload memory, made again ahead of the next submission.
//!
//! With the PC's memory and page files used up, no upload buffer can be made
//! for a while ([`crate::oomretry`] tries each creation once more). The bytes
//! that were to go up then never did: the card went on with older ones, or
//! with none, until the title wrote the same memory again, if it ever did.
//!
//! What was left out is noted here, as where it lies in title memory, not as
//! bytes: title memory is the truth of every byte the CPU writes there, so an
//! upload made later carries what is there then. [`again`] makes them on the
//! submitting thread, before it takes the uploads that go ahead of its lists.
//! Nothing waits for memory: the first that finds none ends the try, and the
//! rest are left for a submission [`REST_MS`] later or more. A submission
//! makes [`MOST`] bytes of them at most.
//!
//! A copy the card may write too ([`Lost::Copy`]'s `once`) is tried at the
//! very next submission alone, which its upload was to go ahead of: later the
//! card's own bytes may be in it. A piece a program may have written since is
//! left as the card has it.
//!
//! `CLANCY_UPLOAD_RETRY` (read once): on unless `0`, `off`, `false` or `no`.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::heapfeed::Event;
use crate::shadow::Shadow;

/// After a try that found no memory, the next is this much later at least.
const REST_MS: u64 = 100;
/// The bytes made again ahead of one submission at most (one upload may pass it).
const MOST: u64 = 64 << 20;
/// A range of the heap goes up in parts of this many bytes at most, which upload arenas hold.
const PART: usize = 4 << 20;
/// A list this long has what it says twice joined ([`TIDY_AT`]).
const TIDY_FROM: usize = 4096;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| clancy_core::switch::on_by_default("CLANCY_UPLOAD_RETRY"))
}

/// Bytes of a piece that did not go up (`crate::pieces`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Unsent {
    pub(crate) address: u64,
    pub(crate) id: u64,
    pub(crate) system: usize,
    pub(crate) len: usize,
    pub(crate) at: u64,
}

enum Lost {
    /// A range of the fed graphics heap.
    Heap(usize, usize, Event),
    /// A taken buffer's or a buffer object's copy, all of it.
    Copy { shadow: Weak<Shadow>, len: u64, once: bool },
    Piece(Unsent),
}

impl Lost {
    fn once(&self) -> bool {
        matches!(self, Lost::Copy { once: true, .. })
    }

    fn bytes(&self) -> u64 {
        match self {
            Lost::Heap(from, to, _) => (to - from) as u64,
            Lost::Copy { len, .. } => *len,
            Lost::Piece(unsent) => unsent.len as u64,
        }
    }
}

static LOST: Mutex<Vec<Lost>> = Mutex::new(Vec::new());
/// Something is in [`LOST`]: a submission looks at this alone.
static ANY: AtomicBool = AtomicBool::new(false);
/// The length at which the list is tidied next: twice what the last tidying left.
static TIDY_AT: AtomicUsize = AtomicUsize::new(TIDY_FROM);
/// No try before this time (`crate::host::now_ms`).
static NEXT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// This thread is in [`again`], and whether an upload of it found no memory.
    static AGAIN: Cell<Option<bool>> = const { Cell::new(None) };
}

/// [`AGAIN`] while it lives, a panic included.
struct Trying;

impl Trying {
    fn enter() -> Self {
        AGAIN.set(Some(false));
        Self
    }

    fn refused(&self) -> bool {
        AGAIN.get() == Some(true)
    }
}

impl Drop for Trying {
    fn drop(&mut self) {
        AGAIN.set(None);
    }
}

fn note(what: Lost) {
    if !on() {
        return;
    }
    if AGAIN.get().is_some() {
        AGAIN.set(Some(true));
        NEXT.store(crate::host::now_ms() + REST_MS, Ordering::Relaxed);
        if what.once() {
            return;
        }
    }
    let mut lost = LOST.lock().unwrap_or_else(|e| e.into_inner());
    lost.push(what);
    if lost.len() >= TIDY_AT.load(Ordering::Relaxed) {
        *lost = tidied(std::mem::take(&mut *lost));
        TIDY_AT.store((2 * lost.len()).max(TIDY_FROM), Ordering::Relaxed);
    }
    ANY.store(true, Ordering::Release);
}

/// `[from, to)` of the fed graphics heap did not go up.
pub(crate) fn heap(from: usize, to: usize, event: Event) {
    if from < to {
        note(Lost::Heap(from, to, event));
    }
}

/// The bytes under the copy `shadow` did not go up.
pub(crate) fn copy(shadow: &Arc<Shadow>) {
    let uploads_alone = shadow.uploaded_object().is_some_and(|o| o.only_uploads_write()) && shadow.readback().is_none();
    note(Lost::Copy { shadow: Arc::downgrade(shadow), len: shadow.span().1, once: !uploads_alone });
}

/// Bytes of a piece did not go up.
pub(crate) fn piece(unsent: Unsent) {
    note(Lost::Piece(unsent));
}

/// The ranges with those that overlap or touch made one, in address order.
fn joined<E>(mut ranges: Vec<(usize, usize, E)>) -> Vec<(usize, usize, E)> {
    ranges.sort_by_key(|r| r.0);
    let mut out: Vec<(usize, usize, E)> = Vec::with_capacity(ranges.len());
    for (from, to, event) in ranges {
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to, event)),
        }
    }
    out
}

/// `lost` with nothing in it twice: the copies that have the next submission
/// alone first, then the rest, the smallest first: one too large for the
/// memory there is, refused at each try, keeps none of the others from it.
fn tidied(lost: Vec<Lost>) -> Vec<Lost> {
    let (mut once, mut out, mut ranges) = (Vec::new(), Vec::new(), Vec::new());
    let (mut copies, mut pieces) = (HashSet::new(), HashSet::new());
    for what in lost {
        match what {
            Lost::Heap(from, to, event) => ranges.push((from, to, event)),
            Lost::Copy { ref shadow, once: alone, .. } => {
                if copies.insert((shadow.as_ptr() as usize, alone)) {
                    if alone { once.push(what) } else { out.push(what) }
                }
            }
            Lost::Piece(unsent) => {
                if pieces.insert(unsent) {
                    out.push(what);
                }
            }
        }
    }
    for (from, to, event) in joined(ranges) {
        out.extend((from..to).step_by(PART).map(|at| Lost::Heap(at, to.min(at + PART), event)));
    }
    out.sort_by_key(Lost::bytes);
    once.extend(out);
    once
}

/// Runs `make` over `lost` until one is refused or [`MOST`] bytes are made;
/// what is left for a later submission.
fn make_some(lost: Vec<Lost>, mut make: impl FnMut(Lost) -> bool) -> Vec<Lost> {
    let mut lost = lost.into_iter();
    let mut bytes = 0u64;
    while bytes < MOST {
        let Some(what) = lost.next() else { break };
        bytes += what.bytes();
        if !make(what) {
            break;
        }
    }
    lost.filter(|l| !l.once()).collect()
}

/// Makes the uploads noted again. On the submitting thread, with no lock of
/// the uploads' held, before it takes them.
pub(crate) fn again() {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let now = {
        let mut lost = LOST.lock().unwrap_or_else(|e| e.into_inner());
        if crate::host::now_ms() < NEXT.load(Ordering::Relaxed) {
            // (Those of this submission alone are given up.)
            lost.retain(|l| !l.once());
            ANY.store(!lost.is_empty(), Ordering::Release);
            return;
        }
        ANY.store(false, Ordering::Release);
        std::mem::take(&mut *lost)
    };
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(uploads = now.len(), "memory: uploads that found none are made again (CLANCY_UPLOAD_RETRY; said once)")
    });
    let trying = Trying::enter();
    let later = make_some(tidied(now), |what| {
        match what {
            Lost::Heap(from, to, event) => crate::heapfeed::written(from, to - from, event),
            Lost::Copy { shadow, once, .. } => crate::shadow::upload_again(&shadow, once),
            Lost::Piece(unsent) => crate::pieces::go_up_again(unsent),
        }
        !trying.refused()
    });
    if !later.is_empty() {
        LOST.lock().unwrap_or_else(|e| e.into_inner()).extend(later);
        ANY.store(true, Ordering::Release);
    }
}

/// Diagnostics builds: whether upload memory asked for now is refused, one
/// time in `CLANCY_UPLOAD_REFUSE` (unset or 0: never), to see the uploads
/// left out come back.
#[cfg(feature = "diagnostics")]
pub(crate) fn refuse() -> bool {
    static EVERY: OnceLock<u64> = OnceLock::new();
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let every = *EVERY.get_or_init(|| std::env::var("CLANCY_UPLOAD_REFUSE").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0));
    every != 0 && ASKED.fetch_add(1, Ordering::Relaxed) % every == every - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_that_meet_go_up_as_one() {
        let ranges = vec![(40, 50, 'a'), (0, 10, 'b'), (10, 20, 'c'), (45, 48, 'd'), (21, 22, 'e')];
        assert_eq!(joined(ranges), [(0, 20, 'b'), (21, 22, 'e'), (40, 50, 'a')]);
        assert!(joined::<()>(Vec::new()).is_empty());
    }

    fn copy(once: bool) -> Lost {
        Lost::Copy { shadow: Weak::new(), len: 4, once }
    }

    fn piece(id: u64, len: usize) -> Lost {
        Lost::Piece(Unsent { address: 1, id, system: 1, len, at: 0 })
    }

    #[test]
    fn nothing_is_made_twice_and_what_cannot_wait_goes_first() {
        let lost = vec![Lost::Heap(0, 4, Event::Flip), piece(1, 1), Lost::Heap(4, 8, Event::Flip), piece(1, 1), copy(true), copy(true)];
        let tidy = tidied(lost);
        assert!(matches!(tidy[..], [Lost::Copy { once: true, .. }, Lost::Piece(_), Lost::Heap(0, 8, _)]));
    }

    #[test]
    fn one_too_large_keeps_no_other_from_its_memory() {
        let lost = vec![piece(1, 100 << 20), Lost::Heap(0, PART + 8, Event::Flip), copy(false), piece(2, 64)];
        let mut made = Vec::new();
        let later = make_some(tidied(lost), |what| {
            made.push(what.bytes());
            what.bytes() < 100 << 20
        });
        assert_eq!(made, [4, 8, 64, PART as u64, 100 << 20]);
        assert!(later.is_empty());
    }

    #[test]
    fn the_first_refusal_ends_the_try_and_drops_what_cannot_wait() {
        let mut made = 0;
        let later = make_some(vec![piece(1, 1), copy(true), copy(false), Lost::Heap(0, 4, Event::Flip)], |_| {
            made += 1;
            false
        });
        assert_eq!(made, 1);
        assert!(matches!(later[..], [Lost::Copy { once: false, .. }, Lost::Heap(..)]));
    }

    #[test]
    fn a_submission_makes_so_many_bytes_at_most() {
        let half = (MOST / 2) as usize;
        let mut made = 0;
        let later = make_some((0..5).map(|id| piece(id, half)).collect(), |_| {
            made += 1;
            true
        });
        assert_eq!((made, later.len()), (2, 3));
    }

    #[test]
    fn a_try_ends_with_its_thread_as_it_was() {
        let tried = std::panic::catch_unwind(|| {
            let trying = Trying::enter();
            assert!(!trying.refused());
            AGAIN.set(Some(true));
            assert!(trying.refused());
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(tried.is_err() && AGAIN.get().is_none());
    }
}
