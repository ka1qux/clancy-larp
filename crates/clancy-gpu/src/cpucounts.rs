//! Measuring aid, in every build (`CLANCY_CPU_COUNTS=1`; without it nothing is counted, timed or
//! said): what the processor spends in the four places whose switches are compared run against
//! run, counted the same whether each switch is on or off. A line in the log every [`EVERY`] with
//! the averages a present since the last one:
//!
//! - `world_s`: seconds since the first present of [`WORLD_DRAWS`] draws or more (-1 before it),
//!   and `draws`: what tells comparable lines of two runs;
//! - `live_ms`, `live_made`, `live_read`, `live_pages`: time in `crate::rt` `live()`, tables of
//!   bottom levels made, structures read from the map for them (with the map locked) and pages
//!   made again (`CLANCY_RT_LIVE_PAGES`);
//! - `table_wait_ms`, `table_waits`, `table_write_ms`, `table_firsts`, `table_circles`: the
//!   title's threads that stood at another thread's rewrite of a global block's table, summed
//!   over threads; the first binds that rewrote one and their time; and the waits given up, since
//!   the start (`CLANCY_GLOBAL_TABLE_LOCKS`);
//! - `object_mb`, `object_up_mb`, `object_ms`, `object_ups`: the bytes of the buffer objects whose
//!   write locks closed, those of them that went up to the card, and the time the closes took
//!   (`CLANCY_BUFOBJ_PAGES`);
//! - `view_tables`, `view_looked`, `view_entries`, `view_ms`: the tables stages read, those of
//!   them looked over for slot views, the entries passed, and the time (one look in
//!   [`SAMPLE`] is timed) (`CLANCY_SLOT_VIEWS_SKIP`).

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Time between two lines.
const EVERY: Duration = Duration::from_secs(5);
/// Draws in a present that say the world is on screen, as the metrics' readers take it.
const WORLD_DRAWS: u64 = 500;
/// Of this many looks for slot views on a thread, one is timed.
pub(crate) const SAMPLE: u32 = 64;

/// What is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum N {
    LiveNs,
    LiveMade,
    LiveRead,
    LivePages,
    TableWaitNs,
    TableWaits,
    TableWriteNs,
    TableFirsts,
    /// Since the start: not averaged.
    TableCircles,
    ObjectBytes,
    ObjectUpBytes,
    ObjectNs,
    ObjectUps,
    ViewTables,
    ViewLooked,
    ViewEntries,
    ViewNs,
}

const COUNTS: usize = N::ViewNs as usize + 1;
static NOW: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Whether anything is counted (`CLANCY_CPU_COUNTS`).
#[inline]
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = clancy_core::switch::on("CLANCY_CPU_COUNTS");
        if on {
            tracing::info!("processor counts: a line every {} s (CLANCY_CPU_COUNTS)", EVERY.as_secs());
        }
        on
    })
}

/// Adds `n` to a count, where they are on.
#[inline]
pub fn add(what: N, n: u64) {
    if on() {
        NOW[what as usize].fetch_add(n, Relaxed);
    }
}

/// The time now, where the counts are on ([`spent`]).
#[inline]
pub fn clock() -> Option<Instant> {
    on().then(Instant::now)
}

/// Adds the time since `since` ([`clock`]) to a count.
#[inline]
pub fn spent(what: N, since: Option<Instant>) {
    if let Some(since) = since {
        NOW[what as usize].fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
    }
}

/// A thread's own counts of its looks for slot views: thousands a frame on every recording
/// thread, which would pull one cache line back and forth.
#[derive(Clone, Copy, Default)]
struct Views {
    tables: u32,
    looked: u32,
    entries: u32,
    ns: u64,
}

thread_local! {
    static VIEWS: Cell<Views> = const { Cell::new(Views { tables: 0, looked: 0, entries: 0, ns: 0 }) };
}

/// Whether the thread's next look for slot views is timed: the time now.
#[inline]
pub(crate) fn view_clock() -> Option<Instant> {
    (on() && VIEWS.get().tables.is_multiple_of(SAMPLE)).then(Instant::now)
}

/// A table a stage reads was looked over for slot views, `entries` of it (`None`: not looked
/// over), begun at `since` ([`view_clock`]).
#[inline]
pub(crate) fn views(entries: Option<usize>, since: Option<Instant>) {
    if !on() {
        return;
    }
    let mut v = VIEWS.get();
    v.tables += 1;
    v.looked += u32::from(entries.is_some());
    v.entries += entries.unwrap_or(0) as u32;
    if let Some(since) = since {
        v.ns += since.elapsed().as_nanos() as u64 * u64::from(SAMPLE);
    }
    // Whole samples only, so that the timed look stands for those counted with it.
    if v.tables >= 4 * SAMPLE {
        for (what, n) in [
            (N::ViewTables, u64::from(v.tables)),
            (N::ViewLooked, u64::from(v.looked)),
            (N::ViewEntries, u64::from(v.entries)),
            (N::ViewNs, v.ns),
        ] {
            NOW[what as usize].fetch_add(n, Relaxed);
        }
        v = Views::default();
    }
    VIEWS.set(v);
}

/// What the lines are made from between two of them.
struct Line {
    since: Instant,
    world: Option<Instant>,
    presents: u64,
    drawn: u64,
    /// The draws so far at the last present.
    last: u64,
}

/// A present of the title's was counted.
pub(crate) fn presented() {
    static LINE: Mutex<Option<Line>> = Mutex::new(None);
    if !on() {
        return;
    }
    let (now, drawn) = (Instant::now(), crate::draw::drawn());
    let mut line = LINE.lock().unwrap_or_else(|e| e.into_inner());
    let line = line.get_or_insert(Line { since: now, world: None, presents: 0, drawn, last: drawn });
    if line.world.is_none() && drawn.saturating_sub(line.last) >= WORLD_DRAWS {
        line.world = Some(now);
    }
    line.last = drawn;
    line.presents += 1;
    if now.duration_since(line.since) < EVERY {
        return;
    }
    let n: [u64; COUNTS] = std::array::from_fn(|i| NOW[i].swap(0, Relaxed));
    let circles = n[N::TableCircles as usize];
    NOW[N::TableCircles as usize].fetch_add(circles, Relaxed);
    let presents = line.presents as f64;
    let per = |what: N| n[what as usize] as f64 / presents;
    let ms = |what: N| per(what) / 1e6;
    let mb = |what: N| per(what) / 1e6;
    tracing::info!(
        "processor counts: world_s={:.0} draws={:.0} frame_ms={:.2} live_ms={:.4} live_made={:.2} live_read={:.0} \
         live_pages={:.1} table_wait_ms={:.4} table_waits={:.2} table_write_ms={:.4} table_firsts={:.1} \
         table_circles={} object_mb={:.3} object_up_mb={:.3} object_ms={:.4} object_ups={:.1} view_tables={:.0} \
         view_looked={:.0} view_entries={:.0} view_ms={:.4}",
        line.world.map_or(-1.0, |w| now.duration_since(w).as_secs_f64()),
        drawn.saturating_sub(line.drawn) as f64 / presents,
        now.duration_since(line.since).as_secs_f64() * 1e3 / presents,
        ms(N::LiveNs),
        per(N::LiveMade),
        per(N::LiveRead),
        per(N::LivePages),
        ms(N::TableWaitNs),
        per(N::TableWaits),
        ms(N::TableWriteNs),
        per(N::TableFirsts),
        circles,
        mb(N::ObjectBytes),
        mb(N::ObjectUpBytes),
        ms(N::ObjectNs),
        per(N::ObjectUps),
        per(N::ViewTables),
        per(N::ViewLooked),
        per(N::ViewEntries),
        ms(N::ViewNs),
    );
    (line.since, line.presents, line.drawn) = (now, 0, drawn);
}
