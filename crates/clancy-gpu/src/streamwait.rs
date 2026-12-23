//! Whether streamed data comes in time: the waits of the storage requests and
//! of the textures' mip levels, counted in every build.
//!
//! Driving fast, a street whose textures stay blurred may wait for the card's
//! memory (the pool's refusals, `crate::pager`), for storage, or for the title
//! itself, which asks for a few upgrades a frame. These counts say which:
//!
//! - **Storage requests** ([`storage_done`], from `clancy_hle` dstorage's
//!   workers): the time from the title's Submit to the request's end, as a
//!   spread; its wait in the queue before a worker took it; and the worker's
//!   time by phase: the file's read, the inflate, the BCPack decode, the write
//!   to the destination, and the landing (a mip read's detiling and upload).
//!   A long read with a short queue is the drive's; a long queue with short
//!   phases is too few workers; every phase long at once is workers that get
//!   no processor.
//! - **Mip changes** ([`Wait`], `crate::mips`): a texture whose finer levels
//!   the title asked for shows the coarser ones until they are in: how many
//!   were asked for and came, how long each stayed below what was asked, and
//!   how many wait now. Not counted: a change answered from a texture on the
//!   card already, and a drop to fewer levels.
//! - **The streamed pool** (`crate::pager`): its use and budget, the ceiling
//!   the card's room allows a Series S pool (`CLANCY_SERIES_S_TEXTURE_ROOM`),
//!   and the hand-outs refused for its budget: a texture the pool refused is
//!   not asked of storage at all.
//! - **The title's own cap** ([`presented`]): the finer sets asked for in each
//!   frame against the texture upgrades a frame of the title's settings
//!   (`crate::cardmem::texture_upgrades_setting`). Frames at the cap with short
//!   waits are a title that asks too slowly, not a layer that answers slowly.
//!
//! One line a minute with the session watch's ([`minute`]), and columns of the
//! `CLANCY_METRICS` CSV (`crate::metrics`). The cost is a few atomic adds and
//! clock readings a request, and one short lock a mip change.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A spread's buckets: four to a doubling, from 1 us to over a minute.
const BUCKETS: usize = 108;
/// A mip change that took this long came late: the player sees the blur
/// (2^18 us, a bucket's edge: the count is exact).
pub(crate) const LATE: Duration = Duration::from_micros(1 << 18);
/// One that took this long is a street still blurred as it is driven past.
const VERY_LATE: Duration = Duration::from_micros(1 << 20);

/// The bucket of `us` microseconds: the first whose upper edge is over it.
fn bucket(us: u64) -> usize {
    let us = us.max(1);
    let octave = us.ilog2() as usize;
    let part = if octave >= 2 { (us >> (octave - 2)) as usize & 3 } else { ((us << (2 - octave)) as usize) & 3 };
    (octave * 4 + part).min(BUCKETS - 1)
}

/// The lower edge of bucket `i`, in microseconds.
fn edge(i: usize) -> f64 {
    (1u64 << (i / 4)) as f64 * (1.0 + (i % 4) as f64 / 4.0)
}

/// Times counted in buckets, since the start.
struct Spread([AtomicU64; BUCKETS]);

impl Spread {
    const fn new() -> Spread {
        Spread([const { AtomicU64::new(0) }; BUCKETS])
    }
    fn add(&self, time: Duration) {
        self.0[bucket(u64::try_from(time.as_micros()).unwrap_or(u64::MAX))].fetch_add(1, Relaxed);
    }
    fn now(&self) -> [u64; BUCKETS] {
        self.0.each_ref().map(|c| c.load(Relaxed))
    }
}

/// The time under which the share `q` of the `counts` lies, in ms: the middle
/// of its bucket, so within an eighth of the truth. 0 with none.
fn quantile(counts: &[u64; BUCKETS], q: f64) -> f64 {
    let all: u64 = counts.iter().sum();
    if all == 0 {
        return 0.0;
    }
    let rank = ((all as f64 * q).ceil() as u64).clamp(1, all);
    let mut seen = 0;
    for (i, &n) in counts.iter().enumerate() {
        seen += n;
        if seen >= rank {
            return (edge(i) + edge(i + 1)) / 2.0 / 1e3;
        }
    }
    0.0
}

/// How many of the `counts` took `least` or longer (a bucket's edge).
fn at_least(counts: &[u64; BUCKETS], least: Duration) -> u64 {
    counts[bucket(least.as_micros() as u64)..].iter().sum()
}

/// A storage request that ended, for [`storage_done`].
#[derive(Clone, Copy, Debug, Default)]
pub struct StorageRequest {
    /// From the title's Submit to its end.
    pub total: Duration,
    /// From the title's Submit to a worker taking it.
    pub queued: Duration,
    /// Its bytes read from a file (0 for a memory source).
    pub file_bytes: u64,
    /// The worker's time by phase, nanoseconds.
    pub read: u64,
    pub inflate: u64,
    pub unpack: u64,
    pub write: u64,
    pub land: u64,
}

/// What is summed over the storage requests, since the start.
const SUMS: usize = 9;
const DONE: usize = 0;
const TOTAL_US: usize = 1;
const QUEUED_US: usize = 2;
const FILE_BYTES: usize = 3;
const READ_NS: usize = 4;
const INFLATE_NS: usize = 5;
const UNPACK_NS: usize = 6;
const WRITE_NS: usize = 7;
const LAND_NS: usize = 8;

static STORAGE: [AtomicU64; SUMS] = [const { AtomicU64::new(0) }; SUMS];
static STORAGE_TIMES: Spread = Spread::new();
/// Requests submitted that no worker has taken.
static WAITING: AtomicU64 = AtomicU64::new(0);
/// The most of them since the minute's line.
static MOST_WAITING: AtomicU64 = AtomicU64::new(0);
/// Times the workers were raised, or helpers let in, for late requests
/// (`clancy_hle` dstorage's catching up).
static RAISED: AtomicU64 = AtomicU64::new(0);

/// A storage request ended (`clancy_hle` dstorage, on its worker).
pub fn storage_done(r: &StorageRequest) {
    let us = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
    let add = |i: usize, n: u64| {
        STORAGE[i].fetch_add(n, Relaxed);
    };
    STORAGE_TIMES.add(r.total);
    add(TOTAL_US, us(r.total));
    add(QUEUED_US, us(r.queued));
    add(FILE_BYTES, r.file_bytes);
    add(READ_NS, r.read);
    add(INFLATE_NS, r.inflate);
    add(UNPACK_NS, r.unpack);
    add(WRITE_NS, r.write);
    add(LAND_NS, r.land);
    add(DONE, 1);
}

/// The storage requests waiting for a worker now (written under the
/// scheduler's lock).
pub fn storage_waiting(n: usize) {
    WAITING.store(n as u64, Relaxed);
    MOST_WAITING.fetch_max(n as u64, Relaxed);
}

/// Times requests waited for staging space alone, and how long (us).
static HELD: AtomicU64 = AtomicU64::new(0);
static HELD_US: AtomicU64 = AtomicU64::new(0);

/// Requests waited `d` for staging space (`clancy_hle` dstorage) while a
/// worker had nothing to do.
pub fn storage_held(d: Duration) {
    HELD.fetch_add(1, Relaxed);
    HELD_US.fetch_add(d.as_micros() as u64, Relaxed);
}

/// The storage requests waiting for a worker now.
pub(crate) fn storage_waiting_now() -> u64 {
    WAITING.load(Relaxed)
}

/// The storage requests ended since the start, and the bytes read from files for them.
pub(crate) fn storage_ended() -> [u64; 2] {
    [STORAGE[DONE].load(Relaxed), STORAGE[FILE_BYTES].load(Relaxed)]
}

/// The storage workers were raised for a late request.
pub fn storage_raised() {
    RAISED.fetch_add(1, Relaxed);
}

/// Mip changes: brought by reads and asked for, complete, and let go before
/// they were complete; and the time textures stood below what was asked, us.
static MIPS_ASKED: AtomicU64 = AtomicU64::new(0);
static MIPS_LET_GO: AtomicU64 = AtomicU64::new(0);
static MIPS_US: AtomicU64 = AtomicU64::new(0);
static MIP_TIMES: Spread = Spread::new();
/// The changes waiting now, by the order they were asked in: when each was.
static OPEN: Mutex<BTreeMap<u64, Instant>> = Mutex::new(BTreeMap::new());

/// A texture's wait for the levels the title asked for: from the change's
/// opening to its completion ([`Wait::came`]). Dropped before that (the title
/// let the texture go), it counts as let go.
pub(crate) struct Wait {
    id: u64,
    since: Instant,
}

impl Wait {
    pub(crate) fn begin() -> Wait {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let wait = Wait { id: NEXT.fetch_add(1, Relaxed), since: Instant::now() };
        MIPS_ASKED.fetch_add(1, Relaxed);
        ASKED_THIS_FRAME.fetch_add(1, Relaxed);
        OPEN.lock().unwrap_or_else(|e| e.into_inner()).insert(wait.id, wait.since);
        wait
    }

    /// The levels are in, and their texture is the one shown.
    pub(crate) fn came(self) {
        let took = self.since.elapsed();
        MIP_TIMES.add(took);
        MIPS_US.fetch_add(u64::try_from(took.as_micros()).unwrap_or(u64::MAX), Relaxed);
        self.close();
        std::mem::forget(self);
    }

    /// It was no finer set after all (a drop to a coarser one read whole):
    /// not counted.
    pub(crate) fn uncount(self) {
        MIPS_ASKED.fetch_sub(1, Relaxed);
        let _ = ASKED_THIS_FRAME.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(1)));
        self.close();
        std::mem::forget(self);
    }

    fn close(&self) {
        OPEN.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        MIPS_LET_GO.fetch_add(1, Relaxed);
        self.close();
    }
}

/// The changes waiting now, and those of them for [`LATE`] or longer. The
/// oldest come first in the map, so only the late ones are walked.
fn open_now() -> [u64; 2] {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let late = open.values().take_while(|since| since.elapsed() >= LATE).count();
    [open.len() as u64, late as u64]
}

/// Finer sets asked for since the last present.
static ASKED_THIS_FRAME: AtomicU64 = AtomicU64::new(0);
/// Frames since the start, those that asked for the title's cap or more, and
/// the most a frame since the minute's line.
static FRAMES: AtomicU64 = AtomicU64::new(0);
static FRAMES_AT_CAP: AtomicU64 = AtomicU64::new(0);
static MOST_A_FRAME: AtomicU64 = AtomicU64::new(0);

/// The title's present: the frame's count of finer sets asked for against the
/// title's cap (none known: no frame is at it).
pub(crate) fn presented() {
    let asked = ASKED_THIS_FRAME.swap(0, Relaxed);
    FRAMES.fetch_add(1, Relaxed);
    MOST_A_FRAME.fetch_max(asked, Relaxed);
    if crate::cardmem::texture_upgrades().is_some_and(|cap| cap > 0 && asked >= u64::from(cap)) {
        FRAMES_AT_CAP.fetch_add(1, Relaxed);
    }
}

/// Whether the player drives now, for the CSV's `driving` ([`note_driving`]).
static DRIVING: AtomicBool = AtomicBool::new(false);

/// Called by the input's poll while a CSV is written: whether the local
/// player is at a vehicle's controls.
pub fn note_driving(driving: bool) {
    DRIVING.store(driving, Relaxed);
}

/// The counts at one moment; two of them make a stretch.
#[derive(Clone)]
struct Counts {
    storage: [u64; SUMS],
    storage_times: [u64; BUCKETS],
    asked: u64,
    let_go: u64,
    mips_us: u64,
    mip_times: [u64; BUCKETS],
    frames: u64,
    at_cap: u64,
    raised: u64,
    /// Waits for staging space, and their time.
    held: u64,
    held_us: u64,
    /// Hand-outs of the streamed pool refused for its budget.
    refused: u64,
}

impl Counts {
    const ZERO: Counts = Counts {
        storage: [0; SUMS],
        storage_times: [0; BUCKETS],
        asked: 0,
        let_go: 0,
        mips_us: 0,
        mip_times: [0; BUCKETS],
        frames: 0,
        at_cap: 0,
        raised: 0,
        held: 0,
        held_us: 0,
        refused: 0,
    };

    fn now() -> Counts {
        Counts {
            storage: STORAGE.each_ref().map(|c| c.load(Relaxed)),
            storage_times: STORAGE_TIMES.now(),
            asked: MIPS_ASKED.load(Relaxed),
            let_go: MIPS_LET_GO.load(Relaxed),
            mips_us: MIPS_US.load(Relaxed),
            mip_times: MIP_TIMES.now(),
            frames: FRAMES.load(Relaxed),
            at_cap: FRAMES_AT_CAP.load(Relaxed),
            raised: RAISED.load(Relaxed),
            held: HELD.load(Relaxed),
            held_us: HELD_US.load(Relaxed),
            refused: crate::pager::pool_now().map_or(0, |p| p.2),
        }
    }

    /// The stretch from `before` to here.
    fn since(&self, before: &Counts) -> Counts {
        let d = |a: u64, b: u64| a.saturating_sub(b);
        Counts {
            storage: std::array::from_fn(|i| d(self.storage[i], before.storage[i])),
            storage_times: std::array::from_fn(|i| d(self.storage_times[i], before.storage_times[i])),
            asked: d(self.asked, before.asked),
            let_go: d(self.let_go, before.let_go),
            mips_us: d(self.mips_us, before.mips_us),
            mip_times: std::array::from_fn(|i| d(self.mip_times[i], before.mip_times[i])),
            frames: d(self.frames, before.frames),
            at_cap: d(self.at_cap, before.at_cap),
            raised: d(self.raised, before.raised),
            held: d(self.held, before.held),
            held_us: d(self.held_us, before.held_us),
            refused: d(self.refused, before.refused),
        }
    }

    fn came(&self) -> u64 {
        self.mip_times.iter().sum()
    }

    /// A request's mean of a summed time, in ms: `per_ms` of its units.
    fn mean(&self, i: usize, per_ms: f64) -> f64 {
        self.storage[i] as f64 / per_ms / self.storage[DONE].max(1) as f64
    }
}

/// The streamed pool now, MB: its use and budget, and the title's own budget
/// with the room's ceiling where the room is on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pool {
    used: u64,
    budget: u64,
    room: Option<(u64, u64)>,
}

impl Pool {
    fn now() -> Option<Pool> {
        let (used, budget, _) = crate::pager::pool_now()?;
        let room = crate::pager::room_now().map(|(own, ceiling)| (own >> 20, ceiling >> 20));
        Some(Pool { used: used >> 20, budget: budget >> 20, room })
    }

    /// For the minute's line, with the refusals of the stretch.
    fn text(pool: Option<Pool>, refused: u64) -> String {
        let Some(p) = pool else { return String::new() };
        let room = p.room.map_or_else(String::new, |(own, ceiling)| {
            format!(" (the title's own {own} MB, the card's room allows {ceiling})")
        });
        format!("; streamed pool {} of {} MB{room}, {refused} hand-outs refused for its budget", p.used, p.budget)
    }
}

/// The minute's line: the stretch `c` of `secs`, with the most requests that
/// waited at once, the most finer sets a frame asked for, the title's cap,
/// the changes open now (all, late) and the streamed pool.
fn text(c: &Counts, secs: f64, most_waiting: u64, most_a_frame: u64, cap: Option<u32>, open: [u64; 2], pool: Option<Pool>) -> String {
    let mb = c.storage[FILE_BYTES] as f64 / 1e6;
    let busy: u64 = [READ_NS, INFLATE_NS, UNPACK_NS, WRITE_NS, LAND_NS].iter().map(|&i| c.storage[i]).sum();
    let cap = cap.map_or_else(|| "not read".to_owned(), |v| v.to_string());
    let raised = if c.raised > 0 { format!(", raised for late requests {} times", c.raised) } else { String::new() };
    let held = if c.held > 0 {
        format!(", held for staging space {} times, {:.0} ms", c.held, c.held_us as f64 / 1e3)
    } else {
        String::new()
    };
    format!(
        "streaming waits: {} storage requests, from submit to done 50% {:.1} ms, 95% {:.1}, 99% {:.1}; mean ms each: in \
         the queue {:.1}, read {:.2}, inflate {:.2}, unpack {:.2}, write {:.2}, landing {:.2}; {mb:.0} MB read, workers \
         busy on average {:.2}, most waiting at once {most_waiting}{raised}{held}; finer mip sets: {} asked for, {} in, {} let go \
         before; below the mips asked for 50% {:.0} ms, 95% {:.0}, 99% {:.0}, {} over {:.2} s and {} over {:.2} s, {:.1} \
         texture-seconds in all; waiting now {} ({} late); frames that asked for the title's cap of {cap} or more {} of {}, \
         most in a frame {most_a_frame}{}",
        c.storage[DONE],
        quantile(&c.storage_times, 0.5),
        quantile(&c.storage_times, 0.95),
        quantile(&c.storage_times, 0.99),
        c.mean(QUEUED_US, 1e3),
        c.mean(READ_NS, 1e6),
        c.mean(INFLATE_NS, 1e6),
        c.mean(UNPACK_NS, 1e6),
        c.mean(WRITE_NS, 1e6),
        c.mean(LAND_NS, 1e6),
        busy as f64 / 1e9 / secs.max(0.001),
        c.asked,
        c.came(),
        c.let_go,
        quantile(&c.mip_times, 0.5),
        quantile(&c.mip_times, 0.95),
        quantile(&c.mip_times, 0.99),
        at_least(&c.mip_times, LATE),
        LATE.as_secs_f64(),
        at_least(&c.mip_times, VERY_LATE),
        VERY_LATE.as_secs_f64(),
        c.mips_us as f64 / 1e6,
        open[0],
        open[1],
        c.at_cap,
        c.frames,
        Pool::text(pool, c.refused),
    )
}

/// The minute since the last call, for the session watch: empty where
/// nothing was asked of storage or of the mips.
pub(crate) fn minute() -> String {
    static LAST: Mutex<Option<(Instant, Counts)>> = Mutex::new(None);
    let now = Counts::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (secs, c) = match last.as_ref() {
        Some((at, before)) => (at.elapsed().as_secs_f64(), now.since(before)),
        None => (60.0, now.clone()),
    };
    *last = Some((Instant::now(), now));
    drop(last);
    let most_waiting = MOST_WAITING.swap(WAITING.load(Relaxed), Relaxed);
    let most_a_frame = MOST_A_FRAME.swap(0, Relaxed);
    if c.storage[DONE] == 0 && c.asked == 0 && c.refused == 0 {
        return String::new();
    }
    text(&c, secs, most_waiting, most_a_frame, crate::cardmem::texture_upgrades(), open_now(), Pool::now())
}

/// The CSV's columns ([`Csv`]).
pub(crate) const COLUMNS: &str = ",ds_done,ds_waiting,ds_wait_ms,ds_queue_ms,ds_read_ms,ds_inflate_ms,ds_unpack_ms,\
    ds_land_ms,ds_p50_ms,ds_p95_ms,ds_p99_ms,mips_asked,mips_in,mips_wait_ms,mips_open,mips_late,driving,pool_used_mb,\
    pool_budget_mb,pool_ceiling_mb,pool_refused";

/// The CSV's figures from one line to the next. Sums are of the requests and
/// changes that ended since the last line (and the pool's refusals); the percentiles, and the changes
/// open and late, are read with the card's memory every some presents
/// (`crate::metrics`), over the requests that ended since that reading.
pub(crate) struct Csv {
    line: Counts,
    reading: Counts,
    spread: [f64; 3],
    open: [u64; 2],
    pool: Option<Pool>,
}

impl Csv {
    pub(crate) fn new() -> Csv {
        Csv { line: Counts::ZERO, reading: Counts::ZERO, spread: [0.0; 3], open: [0; 2], pool: None }
    }

    /// The columns of a line; `read`: the slower figures are read anew.
    pub(crate) fn line(&mut self, read: bool) -> String {
        let now = Counts::now();
        if read {
            let c = now.since(&self.reading);
            self.spread = [0.5, 0.95, 0.99].map(|q| quantile(&c.storage_times, q));
            self.open = open_now();
            self.pool = Pool::now();
            self.reading = now.clone();
        }
        let c = now.since(&self.line);
        self.line = now;
        let s = &c.storage;
        format!(
            ",{},{},{:.1},{:.1},{:.2},{:.2},{:.2},{:.2},{:.1},{:.1},{:.1},{},{},{:.1},{},{},{},{},{},{},{}",
            s[DONE],
            WAITING.load(Relaxed),
            s[TOTAL_US] as f64 / 1e3,
            s[QUEUED_US] as f64 / 1e3,
            s[READ_NS] as f64 / 1e6,
            s[INFLATE_NS] as f64 / 1e6,
            s[UNPACK_NS] as f64 / 1e6,
            s[LAND_NS] as f64 / 1e6,
            self.spread[0],
            self.spread[1],
            self.spread[2],
            c.asked,
            c.came(),
            c.mips_us as f64 / 1e3,
            self.open[0],
            self.open[1],
            u8::from(DRIVING.load(Relaxed)),
            self.pool.map_or(0, |p| p.used),
            self.pool.map_or(0, |p| p.budget),
            // The ceiling where the room is on, else the budget.
            self.pool.map_or(0, |p| p.room.map_or(p.budget, |r| r.1)),
            c.refused,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_holds_the_times_between_its_edges() {
        for us in [1u64, 2, 3, 4, 5, 6, 7, 8, 9, 100, 1000, 8_000, 262_143, 262_144, 1 << 20, 60_000_000] {
            let i = bucket(us);
            // (Under 4 us a bucket's edges are fractions: some hold none.)
            assert!(edge(i) <= us as f64 && (us as f64) < edge(i + 1).max(us as f64 + 0.5), "{us} us in bucket {i}");
        }
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(u64::MAX), BUCKETS - 1);
        assert_eq!(edge(bucket(LATE.as_micros() as u64)), LATE.as_micros() as f64);
        assert_eq!(edge(bucket(VERY_LATE.as_micros() as u64)), VERY_LATE.as_micros() as f64);
    }

    #[test]
    fn the_quantiles_are_within_an_eighth_and_none_is_zero() {
        let s = Spread::new();
        assert_eq!(quantile(&s.now(), 0.5), 0.0);
        for ms in 1..=1000u64 {
            s.add(Duration::from_millis(ms));
        }
        let counts = s.now();
        for (q, truth) in [(0.5, 500.0), (0.95, 950.0), (0.99, 990.0)] {
            let said = quantile(&counts, q);
            assert!((said - truth).abs() <= truth / 7.0, "{q}: {said} ms, not {truth}");
        }
        assert_eq!(at_least(&counts, LATE), 1000 - 262);
        assert_eq!(at_least(&counts, VERY_LATE), 0);
    }

    #[test]
    fn a_stretch_is_the_difference_of_two_moments() {
        let mut a = Counts::ZERO;
        a.storage[DONE] = 10;
        a.storage[QUEUED_US] = 5_000;
        a.asked = 3;
        let mut b = a.clone();
        b.storage[DONE] = 14;
        b.storage[QUEUED_US] = 13_000;
        b.asked = 4;
        let c = b.since(&a);
        assert_eq!((c.storage[DONE], c.asked), (4, 1));
        assert_eq!(c.mean(QUEUED_US, 1e3), 2.0);
        // Nothing done: no division by it.
        assert_eq!(a.since(&a).mean(QUEUED_US, 1e3), 0.0);
    }

    #[test]
    fn the_minutes_line_says_the_waits_and_the_titles_cap() {
        let mut c = Counts::ZERO;
        c.storage = [2000, 40_000_000, 30_000_000, 500_000_000, 4_000_000_000, 6_000_000_000, 0, 1_000_000_000, 1_000_000_000];
        c.storage_times[bucket(16_000)] = 2000;
        c.asked = 12;
        c.mip_times[bucket(300_000)] = 9;
        c.mip_times[bucket(2_000_000)] = 1;
        c.let_go = 1;
        c.mips_us = 4_700_000;
        (c.frames, c.at_cap) = (1200, 300);
        let t = text(&c, 60.0, 77, 9, Some(5), [1, 0], None);
        assert!(t.starts_with("streaming waits: 2000 storage requests, from submit to done 50% 15.4 ms, 95% 15.4, 99% 15.4; "), "{t}");
        assert!(t.contains("in the queue 15.0, read 2.00, inflate 3.00, unpack 0.00, write 0.50, landing 0.50; 500 MB read"), "{t}");
        assert!(t.contains("workers busy on average 0.20, most waiting at once 77; finer mip sets: 12 asked for, 10 in, 1 let go"), "{t}");
        assert!(t.contains("10 over 0.26 s and 1 over 1.05 s, 4.7 texture-seconds in all; waiting now 1 (0 late)"), "{t}");
        assert!(t.ends_with("the title's cap of 5 or more 300 of 1200, most in a frame 9"), "{t}");
        (c.raised, c.held, c.held_us) = (2, 5, 412_300);
        let t = text(&c, 60.0, 77, 9, None, [0, 0], None);
        assert!(t.contains("at once 77, raised for late requests 2 times, held for staging space 5 times, 412 ms;") && t.contains("cap of not read"), "{t}");
        c.refused = 4_000_000;
        let pool = Pool { used: 3975, budget: 3977, room: None };
        assert!(text(&c, 60.0, 0, 0, None, [0, 0], Some(pool)).ends_with("; streamed pool 3975 of 3977 MB, 4000000 hand-outs refused for its budget"));
        let pool = Pool { used: 4800, budget: 5120, room: Some((3977, 5216)) };
        assert!(text(&c, 60.0, 0, 0, None, [0, 0], Some(pool)).ends_with(
            "; streamed pool 4800 of 5120 MB (the title's own 3977 MB, the card's room allows 5216), 4000000 hand-outs refused for its budget"
        ));
    }

    #[test]
    fn a_csv_line_has_a_figure_for_each_column() {
        let mut csv = Csv::new();
        for read in [true, false] {
            assert_eq!(csv.line(read).matches(',').count(), COLUMNS.matches(',').count());
        }
    }

    #[test]
    fn a_wait_leaves_the_open_ones_however_it_ends() {
        let held = |id: u64| OPEN.lock().unwrap().contains_key(&id);
        let (a, b, c) = (Wait::begin(), Wait::begin(), Wait::begin());
        let ids = [a.id, b.id, c.id];
        assert!(ids.iter().all(|&id| held(id)));
        a.came();
        b.uncount();
        drop(c);
        assert!(!ids.iter().any(|&id| held(id)));
    }
}
