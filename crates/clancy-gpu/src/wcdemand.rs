//! The title's write-combined heap, committed as it is used.
//!
//! The title commits the whole heap at start (`xmem_init_memtype_heaps`,
//! the console's size for it) and its allocator hands out ranges of it;
//! an allocation that finds no room stops the title at a break. The
//! allocator keeps its books beside the heap, not in it, and takes and
//! frees through two entries of its class (`xmem_extheap_alloc_vfn`,
//! `xmem_extheap_free_vfn`).
//! Nothing of the title's needs a byte of the heap
//! outside a live allocation, and none relies on an allocation's memory
//! being cleared.
//!
//! So the heap is only reserved here ([`on_demand`], asked by
//! `XMemVirtualAlloc`), at a size no quality option reaches, and the two
//! entries are detoured: an allocation's pages are committed when the
//! allocator hands it out ([`allocated`]), and when it is freed the pages
//! no neighbour shares are given back ([`freeing`]). The process then
//! holds what the title has allocated, not the console's worst case.
//!
//! The pages are given back before the allocator hears of the free: until
//! then no other allocation can be handed their range, and one handed a
//! neighbouring range meanwhile commits its own pages again before its
//! caller has the address.
//!
//! On the console a freed range stays readable. A read or write of the
//! heap outside a live allocation (the title's after a free, or one of
//! ours of a buffer just released) faults here; the handler commits the
//! page and has the instruction run again, and the count is in the memory
//! line ([`figures`]).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_DECOMMIT, VirtualAlloc, VirtualFree};

/// The host's page.
const PAGE: usize = 4096;

/// The title's allocator object for the heap, 0 until [`arm`].
static ALLOCATOR: AtomicUsize = AtomicUsize::new(0);
/// The heap's reservation and the protection its pages are committed with,
/// zeros until [`reserved`].
static RANGE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static PROTECT: AtomicUsize = AtomicUsize::new(0);
/// A live allocation and the eager-commit bytes credited to it in `COUNTS[0]`.
/// Credits are per range, so a shared page can be counted more than once.
struct LiveRange {
    len: usize,
    eager_commit_credit: u64,
}

const DEFERRED_CAP: usize = 32 << 20;
const DEFERRED_IDLE_MS: u64 = 45_000;

struct Deferred {
    /// Disjoint page-aligned ranges `[start, end)` kept committed while warm:
    /// `start -> (end, freed_at_ms)`.
    ranges: BTreeMap<usize, (usize, u64)>,
    bytes: usize,
}

impl Deferred {
    const fn new() -> Self {
        Self { ranges: BTreeMap::new(), bytes: 0 }
    }

    fn insert(&mut self, mut from: usize, mut to: usize, now: u64) {
        if from >= to {
            return;
        }
        if let Some((&prev_start, &(prev_end, _))) = self.ranges.range(..=from).next_back()
            && prev_end >= from
        {
            self.ranges.remove(&prev_start);
            self.bytes = self.bytes.saturating_sub(prev_end - prev_start);
            from = from.min(prev_start);
            to = to.max(prev_end);
        }
        let merge: Vec<(usize, usize)> = self
            .ranges
            .range(from..=to)
            .map(|(&s, &(e, _))| (s, e))
            .collect();
        for (s, e) in merge {
            self.ranges.remove(&s);
            self.bytes = self.bytes.saturating_sub(e - s);
            from = from.min(s);
            to = to.max(e);
        }
        self.ranges.insert(from, (to, now));
        self.bytes += to - from;
    }

    /// Removes `[from, to)` from deferred committed ranges and returns the sorted
    /// uncovered sub-ranges `[a, b)` that still need `VirtualAlloc(MEM_COMMIT)`.
    fn claim(&mut self, from: usize, to: usize) -> Vec<(usize, usize)> {
        if from >= to {
            return Vec::new();
        }
        let mut overlapping = Vec::new();
        if let Some((&s, &(e, ts))) = self.ranges.range(..=from).next_back()
            && e > from
        {
            overlapping.push((s, e, ts));
        }
        for (&s, &(e, ts)) in self
            .ranges
            .range((std::ops::Bound::Excluded(from), std::ops::Bound::Excluded(to)))
        {
            overlapping.push((s, e, ts));
        }
        if overlapping.is_empty() {
            return vec![(from, to)];
        }
        let mut missing = Vec::new();
        let mut cursor = from;
        for (s, e, ts) in overlapping {
            self.ranges.remove(&s);
            self.bytes = self.bytes.saturating_sub(e - s);
            if s < from {
                self.ranges.insert(s, (from, ts));
                self.bytes += from - s;
            }
            if e > to {
                self.ranges.insert(to, (e, ts));
                self.bytes += e - to;
            }
            let cov_start = s.max(from);
            let cov_end = e.min(to);
            if cov_start > cursor {
                missing.push((cursor, cov_start));
            }
            cursor = cursor.max(cov_end);
        }
        if cursor < to {
            missing.push((cursor, to));
        }
        missing
    }

    /// Drop only the excess at the high end of the coldest interval.
    /// A small overflow must not discard a whole contiguous warm heap.
    fn evict_excess(&mut self, cap: usize) -> Option<(usize, usize)> {
        let excess = self.bytes.saturating_sub(cap);
        if excess == 0 {
            return None;
        }
        let (&start, _) = self.ranges.iter().min_by_key(|(_, (_, ts))| *ts)?;
        let (end, ts) = self.ranges.remove(&start)?;
        let cut = end - excess.min(end - start);
        if cut > start {
            self.ranges.insert(start, (cut, ts));
        }
        self.bytes -= end - cut;
        Some((cut, end))
    }

    fn evict_expired(&mut self, now: u64, idle_ms: u64, cap: usize) -> Vec<(usize, usize)> {
        let mut evicted = Vec::new();
        if cap == 0 {
            for (s, (e, _)) in std::mem::take(&mut self.ranges) {
                evicted.push((s, e));
            }
            self.bytes = 0;
            return evicted;
        }
        let expired_keys: Vec<usize> = self
            .ranges
            .iter()
            .filter_map(|(&s, &(_, ts))| (now.saturating_sub(ts) >= idle_ms).then_some(s))
            .collect();
        for k in expired_keys {
            if let Some((e, _)) = self.ranges.remove(&k) {
                self.bytes = self.bytes.saturating_sub(e - k);
                evicted.push((k, e));
            }
        }
        while self.bytes > cap {
            let Some(range) = self.evict_excess(cap) else { break };
            evicted.push(range);
        }
        evicted
    }
}

struct WcState {
    live: BTreeMap<usize, LiveRange>,
    deferred: Deferred,
}

impl WcState {
    const fn new() -> Self {
        Self { live: BTreeMap::new(), deferred: Deferred::new() }
    }
}

/// Live allocations and warm deferred-decommit ranges.
static LIVE: Mutex<WcState> = Mutex::new(WcState::new());
/// Eager-commit credits for live ranges now and at most (a shared page may
/// count once per range), pages committed by the handler, and commits the
/// host refused; then, since [`figures`] last took them, the commits of
/// [`allocated`], nanoseconds in them, the decommits of [`freeing`] and
/// nanoseconds in them (each under the live allocations' lock, in every build).
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const COMMITS: usize = 4;
const COMMIT_NS: usize = 5;
const DECOMMITS: usize = 6;
const DECOMMIT_NS: usize = 7;
/// Frames presented when [`figures`] last took the per-frame counts.
static FIGURES_FRAME: AtomicU64 = AtomicU64::new(0);

/// The detours on the allocator's entries are in place for the allocator
/// object at `allocator`: from now on the heap's reservation is not
/// committed. Call before the title runs.
pub fn arm(allocator: usize) {
    ALLOCATOR.store(allocator, Relaxed);
}

/// Whether a reservation with these arguments of `XMemVirtualAlloc` is the
/// heap's and is to be made without its commit.
pub fn on_demand(kind: u32, flags: u64, protect: u32) -> bool {
    ALLOCATOR.load(Relaxed) != 0 && crate::regions::is_wc_heap(kind, flags, protect)
}

/// The heap was reserved at `[base, base + len)`, its pages to be
/// committed with the host protection `protect`.
pub fn reserved(base: usize, len: usize, protect: u32) {
    PROTECT.store(protect as usize, Relaxed);
    RANGE[1].store(base + len, Relaxed);
    RANGE[0].store(base, Relaxed);
    install();
}

fn in_range(at: usize) -> bool {
    let base = RANGE[0].load(Relaxed);
    base != 0 && base <= at && at < RANGE[1].load(Relaxed)
}

fn live() -> std::sync::MutexGuard<'static, WcState> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

fn page_up(at: usize) -> Option<usize> {
    at.checked_add(PAGE - 1).map(|end| end & !(PAGE - 1))
}

fn page_span(at: usize, len: usize) -> Option<(usize, usize)> {
    let end = at.checked_add(len.max(1))?;
    Some((at & !(PAGE - 1), page_up(end)?))
}

/// Tracks `(at, len)` in `live` before committing `[from, to)`, so a failed
/// commit still protects the allocation's range from a neighbour's free.
fn commit_and_track(
    live: &mut BTreeMap<usize, LiveRange>,
    committed: &AtomicU64,
    peak: &AtomicU64,
    at: usize,
    len: usize,
    commit: impl FnOnce(usize, usize) -> bool,
) -> bool {
    let len = len.max(1);
    let Some((from, to)) = page_span(at, len) else {
        return false;
    };
    if let Some(previous) = live.insert(
        at,
        LiveRange {
            len,
            eager_commit_credit: 0,
        },
    ) && previous.eager_commit_credit > 0
    {
        committed.fetch_sub(previous.eager_commit_credit, Relaxed);
    }
    if !commit(from, to - from) {
        return false;
    }
    let bytes = (to - from) as u64;
    live.get_mut(&at)
        .expect("the range was just inserted")
        .eager_commit_credit = bytes;
    let now = committed.fetch_add(bytes, Relaxed) + bytes;
    peak.fetch_max(now, Relaxed);
    true
}

/// Untracks `at` from `live`, subtracts its eager-committed bytes from
/// `committed`, and returns the `[from, to)` page range not shared by any
/// live neighbour.
fn untrack_and_decommit_range(
    live: &mut BTreeMap<usize, LiveRange>,
    committed: &AtomicU64,
    at: usize,
) -> Option<(usize, usize)> {
    let range = live.get(&at)?;
    let (span_from, span_to) = page_span(at, range.len)?;
    let below_end = live
        .range(..at)
        .next_back()
        .map_or(Some(0), |(&a, range)| a.checked_add(range.len))?;
    let below = page_up(below_end)?;
    let above = live
        .range((std::ops::Bound::Excluded(at), std::ops::Bound::Unbounded))
        .next()
        .map_or(usize::MAX, |(&a, _)| a);
    let from = span_from.max(below);
    let to = span_to.min(above & !(PAGE - 1));
    let range = live.remove(&at)?;
    if range.eager_commit_credit > 0 {
        committed.fetch_sub(range.eager_commit_credit, Relaxed);
    }
    Some((from, to))
}

/// The allocator object `allocator` handed out `[at, at + len)`: its pages
/// are committed (reusing warm deferred-decommit ranges when present) before the
/// caller has the address.
pub fn allocated(allocator: usize, at: usize, len: usize) {
    if at == 0 || allocator != ALLOCATOR.load(Relaxed) || !in_range(at) {
        return;
    }
    let mut state = live();
    let WcState { live, deferred } = &mut *state;
    let ok = commit_and_track(live, &COUNTS[0], &COUNTS[1], at, len, |from, bytes| {
        let missing = deferred.claim(from, from + bytes);
        if missing.is_empty() {
            return true;
        }
        let protect = PROTECT.load(Relaxed) as u32;
        for (a, b) in missing {
            let started = std::time::Instant::now();
            // SAFETY: pages of the heap's reservation; committing a committed page
            // leaves it as it is.
            let done = unsafe { VirtualAlloc(a as *const _, b - a, MEM_COMMIT, protect) };
            COUNTS[COMMIT_NS].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
            COUNTS[COMMITS].fetch_add(1, Relaxed);
            if done.is_null() {
                return false;
            }
            crate::hitch::WC_COMMIT.fetch_add((b - a) as u64, Relaxed);
        }
        true
    });
    if !ok {
        let error = std::io::Error::last_os_error();
        COUNTS[3].fetch_add(1, Relaxed);
        tracing::error!(at = format_args!("{at:#x}"), len, %error, "write-combined heap: an allocation's pages could not be committed");
    }
}

fn deferred_cap() -> usize {
    crate::lowram::ram_cache_cap(DEFERRED_CAP as u64) as usize
}

/// The allocator object `allocator` is about to free the allocation at
/// `at`: the pages no live neighbour shares go into `deferred` (if within cap
/// and not `commit_tight`) or are immediately decommitted.
pub fn freeing(allocator: usize, at: usize) {
    if at == 0 || allocator != ALLOCATOR.load(Relaxed) || !in_range(at) {
        return;
    }
    let mut state = live();
    let Some((from, to)) = untrack_and_decommit_range(&mut state.live, &COUNTS[0], at) else {
        return;
    };
    if from >= to {
        return;
    }
    let len = to - from;
    let cap = deferred_cap();
    if cap == 0 || len > cap {
        let started = std::time::Instant::now();
        // SAFETY: whole pages of the heap's reservation that no live
        // allocation reaches; held under `LIVE` so no concurrent `allocated` races it.
        unsafe { VirtualFree(from as *mut _, len, MEM_DECOMMIT) };
        COUNTS[DECOMMIT_NS].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        COUNTS[DECOMMITS].fetch_add(1, Relaxed);
        return;
    }
    state.deferred.insert(from, to, crate::host::now_ms());
    while state.deferred.bytes > cap {
        let Some((a, b)) = state.deferred.evict_excess(cap) else { break };
        let started = std::time::Instant::now();
        // SAFETY: whole pages of the heap's reservation held under `LIVE`.
        unsafe { VirtualFree(a as *mut _, b - a, MEM_DECOMMIT) };
        COUNTS[DECOMMIT_NS].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        COUNTS[DECOMMITS].fetch_add(1, Relaxed);
    }
}

/// Decommits expired or over-budget deferred write-combined heap ranges.
/// Called once a second from `host::sweep`.
pub(crate) fn trim_deferred() {
    if RANGE[0].load(Relaxed) == 0 {
        return;
    }
    let cap = deferred_cap();
    let mut state = match LIVE.try_lock() {
        Ok(state) => state,
        Err(std::sync::TryLockError::WouldBlock) => return,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
    };
    if state.deferred.bytes == 0 {
        return;
    }
    let expired = state
        .deferred
        .evict_expired(crate::host::now_ms(), DEFERRED_IDLE_MS, cap);
    for (a, b) in expired {
        let started = std::time::Instant::now();
        // SAFETY: whole pages of the heap's reservation held under `LIVE`.
        unsafe { VirtualFree(a as *mut _, b - a, MEM_DECOMMIT) };
        COUNTS[DECOMMIT_NS].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        COUNTS[DECOMMITS].fetch_add(1, Relaxed);
    }
}

/// Per-range eager-commit credits for live allocations now and at most (a
/// page shared by allocations is counted once for each range), pages the
/// handler committed for an access outside a live allocation, and commits
/// the host refused; then per frame since the last call, commits, milliseconds
/// in them, decommits and milliseconds in them. These diagnostic credits are
/// not a unique-page total or a budget measurement. `None` while the heap is
/// the title's own commit.
pub(crate) fn figures() -> Option<([u64; 4], [f64; 4])> {
    if RANGE[0].load(Relaxed) == 0 {
        return None;
    }
    let now = crate::queue::presented();
    let frames = now.saturating_sub(FIGURES_FRAME.swap(now, Relaxed)).max(1) as f64;
    let per_frame = [COMMITS, COMMIT_NS, DECOMMITS, DECOMMIT_NS].map(|i| {
        let n = COUNTS[i].swap(0, Relaxed) as f64 / frames;
        if i == COMMIT_NS || i == DECOMMIT_NS {
            n / 1e6
        } else {
            n
        }
    });
    Some((std::array::from_fn(|i| COUNTS[i].load(Relaxed)), per_frame))
}

/// Installs the handler for an access of the heap outside a live
/// allocation, once.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
        EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn outside(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let (what, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
        if what > 1 || !in_range(at) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let page = at & !(PAGE - 1);
        // SAFETY: a page of the heap's reservation. No lock is taken: a
        // free giving the same page back at this moment leaves it to fault
        // once more.
        if unsafe {
            VirtualAlloc(
                page as *const _,
                PAGE,
                MEM_COMMIT,
                PROTECT.load(Relaxed) as u32,
            )
        }
        .is_null()
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        if COUNTS[2].fetch_add(1, Relaxed) < 8 {
            tracing::warn!(
                at = format_args!("{at:#x}"),
                code = format_args!("{:#x}", r.ExceptionAddress as usize),
                write = what == 1,
                "write-combined heap: an access outside a live allocation, its page committed"
            );
        }
        EXCEPTION_CONTINUE_EXECUTION
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits
    // memory of ours.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(outside));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_commit_then_first_touch_preserves_shared_page_until_a_frees() {
        let mut live = BTreeMap::new();
        let committed = AtomicU64::new(0);
        let peak = AtomicU64::new(0);
        let mut pages = BTreeMap::new();

        let a = 0x10000;
        let b = 0x10100;
        assert!(!commit_and_track(
            &mut live,
            &committed,
            &peak,
            a,
            64,
            |_, _| false
        ));
        assert_eq!(live.get(&a).unwrap().eager_commit_credit, 0);
        assert_eq!(committed.load(Relaxed), 0);

        assert!(commit_and_track(
            &mut live,
            &committed,
            &peak,
            b,
            64,
            |from, bytes| {
                pages.insert(from, vec![0; bytes]);
                true
            }
        ));
        assert_eq!(committed.load(Relaxed), PAGE as u64);
        assert_eq!(peak.load(Relaxed), PAGE as u64);

        // Lock-free first-touch handler (`outside`) commits page 0x10000
        // without touching `live` or `committed`, and A writes to it.
        pages.entry(0x10000).or_insert_with(|| vec![0; PAGE]);
        let marker = [0x5a; 8];
        pages.get_mut(&0x10000).unwrap()[..marker.len()].copy_from_slice(&marker);

        let decommit_b = untrack_and_decommit_range(&mut live, &committed, b).unwrap();
        assert!(decommit_b.0 >= decommit_b.1);
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(&pages[&0x10000][..marker.len()], marker);
        assert!(live.contains_key(&a));

        let (from_a, to_a) = untrack_and_decommit_range(&mut live, &committed, a).unwrap();
        assert_eq!((from_a, to_a), (0x10000, 0x11000));
        for page in (from_a..to_a).step_by(PAGE) {
            pages.remove(&page);
        }
        assert!(pages.is_empty());
        assert_eq!(committed.load(Relaxed), 0);
    }

    #[test]
    fn failed_commit_alone_and_duplicate_address_keep_committed_exact() {
        let mut live = BTreeMap::new();
        let committed = AtomicU64::new(0);
        let peak = AtomicU64::new(0);

        assert!(!commit_and_track(
            &mut live,
            &committed,
            &peak,
            0x20000,
            64,
            |_, _| false
        ));
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(
            untrack_and_decommit_range(&mut live, &committed, 0x20000),
            Some((0x20000, 0x21000))
        );
        assert_eq!(committed.load(Relaxed), 0);

        assert!(commit_and_track(
            &mut live,
            &committed,
            &peak,
            0x30000,
            64,
            |_, _| true
        ));
        assert_eq!(committed.load(Relaxed), PAGE as u64);

        // Re-allocating the same address without a free drops the previous credit.
        assert!(!commit_and_track(
            &mut live,
            &committed,
            &peak,
            0x30000,
            64,
            |_, _| false
        ));
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(
            untrack_and_decommit_range(&mut live, &committed, 0x30000),
            Some((0x30000, 0x31000))
        );
        assert_eq!(committed.load(Relaxed), 0);
    }

    #[test]
    fn successful_overlapping_ranges_credit_shared_page_until_both_are_freed() {
        for free_first in [0x10000, 0x10100] {
            let mut live = BTreeMap::new();
            let committed = AtomicU64::new(0);
            let peak = AtomicU64::new(0);
            let a = 0x10000;
            let b = 0x10100;

            assert!(commit_and_track(
                &mut live,
                &committed,
                &peak,
                a,
                64,
                |_, _| true
            ));
            assert!(commit_and_track(
                &mut live,
                &committed,
                &peak,
                b,
                64,
                |_, _| true
            ));
            assert_eq!(committed.load(Relaxed), (2 * PAGE) as u64);
            assert_eq!(peak.load(Relaxed), (2 * PAGE) as u64);

            let free_second = if free_first == a { b } else { a };
            let first_span = untrack_and_decommit_range(&mut live, &committed, free_first).unwrap();
            assert!(first_span.0 >= first_span.1);
            assert_eq!(committed.load(Relaxed), PAGE as u64);

            let last_span = untrack_and_decommit_range(&mut live, &committed, free_second).unwrap();
            assert_eq!(last_span, (0x10000, 0x11000));
            assert_eq!(committed.load(Relaxed), 0);
        }
    }

    #[test]
    fn overflowing_page_spans_are_rejected_before_tracking_or_committing() {
        let mut live = BTreeMap::new();
        let committed = AtomicU64::new(0);
        let peak = AtomicU64::new(0);

        for (at, len) in [(usize::MAX - 7, 16), (usize::MAX - PAGE + 1, 1)] {
            assert!(!commit_and_track(
                &mut live,
                &committed,
                &peak,
                at,
                len,
                |_, _| panic!("an overflowing span must not be committed")
            ));
        }

        assert!(live.is_empty());
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(peak.load(Relaxed), 0);
    }

    #[test]
    fn one_page_over_the_cap_keeps_the_rest_reusable() {
        let mut d = Deferred::new();
        let start = 0x10000;
        let end = start + DEFERRED_CAP;
        d.insert(start, end, 1);
        d.insert(end, end + PAGE, 2);
        assert_eq!(d.evict_excess(DEFERRED_CAP), Some((end, end + PAGE)));
        assert_eq!(d.bytes, DEFERRED_CAP);
        assert_eq!(d.evict_excess(DEFERRED_CAP), None);
        assert_eq!(d.claim(start, end + PAGE), vec![(end, end + PAGE)]);
        assert_eq!(d.bytes, 0);
    }

    #[test]
    fn deferred_coalesces_splits_on_claim_and_evicts_by_age_or_cap() {
        let mut d = Deferred::new();
        d.insert(0x2000, 0x4000, 100);
        d.insert(0x4000, 0x6000, 200);
        assert_eq!(d.bytes, 0x4000);
        assert_eq!(d.ranges.len(), 1);

        // Middle claim splits into [0x2000, 0x3000) and [0x5000, 0x6000) with zero missing.
        assert!(d.claim(0x3000, 0x5000).is_empty());
        assert_eq!(d.bytes, 0x2000);

        // Spanning claim covers both ends and reports the uncovered middle gap.
        let missing = d.claim(0x2800, 0x5800);
        assert_eq!(missing, vec![(0x3000, 0x5000)]);
        assert_eq!(d.bytes, 0x1000);

        d.insert(0x8000, 0xA000, 50);
        assert_eq!(d.evict_excess(0x1000), Some((0x8000, 0xA000)));
        assert_eq!(d.bytes, 0x1000);

        let expired = d.evict_expired(50_000, 45_000, 0x1000);
        assert_eq!(expired, vec![(0x2000, 0x2800), (0x5800, 0x6000)]);
        assert_eq!(d.bytes, 0);
        assert!(d.ranges.is_empty());
    }
}
