//! Measuring aid, in every build (`CLANCY_CPU_COUNTS=1`; without it nothing is counted, timed or
//! said): what the processor spends in the four places whose switches are compared run against
//! run, counted the same whether each switch is on or off. A line in the log every [`EVERY`] with
//! the averages a present since the last one:
//!
//! With `CLANCY_AB` a line also ends with each phase, and with the first [`SETTLE`] of one, so that
//! none has two phases' numbers and what a change of phase itself costs has a line of its own:
//!
//! - `ab`: the switches on, a bit each; `phase_s`: how long the phase had lasted when the line
//!   began; `presents`: the line's (to weigh lines together);
//! - `world_s`: seconds since the first present of [`WORLD_DRAWS`] draws or more (-1 before it),
//!   and `draws`: what tells comparable lines of two runs;
//! - `live_ms`, `live_made`, `live_read`, `live_pages`: time in `crate::rt` `live()`, tables of
//!   bottom levels made, structures read from the map for them (with the map locked) and pages
//!   made again (`CLANCY_RT_LIVE_PAGES`);
//! - `table_wait_ms`, `table_waits`, `table_write_ms`, `table_firsts`: the title's threads that
//!   stood at another thread's rewrite of a global block's table, summed over threads; the first
//!   binds that rewrote one and their time; `table_apart`: those of them made side by side;
//!   `table_nested`: binds of a block made by another block's setter; and since the start
//!   `table_nesting`, the blocks seen to make one, and `table_stuck`, the waits that did not end
//!   (`CLANCY_GLOBAL_TABLE_LOCKS`);
//! - `object_mb`, `object_up_mb`, `object_ms`, `object_ups`: the bytes of the buffer objects whose
//!   write locks closed, those of them that went up to the card, and the time the closes took
//!   (`CLANCY_BUFOBJ_PAGES`);
//! - `view_tables`, `view_looked`, `view_entries`, `view_ms`: the tables stages read, those of
//!   them looked over for slot views, the entries passed, and the time (one look in
//!   [`SAMPLE`] is timed) (`CLANCY_SLOT_VIEWS_SKIP`);
//! - `submit_ms`, `submits`, `submit_calls`, `submit_merged`: the host submissions sent ahead
//!   (`crate::host` `Host::submit`): their time on the submitting thread from after the waits
//!   for flights before them to their lists sent, the waits for flights inside left out; how
//!   many; their `ExecuteCommandLists` calls of the title's lists (the compare list's own call
//!   left out, none for a submission with no lists); and the calls `CLANCY_SUBMIT_MERGE` saved
//!   (a write it joined at the submission's last list saves none);
//! - `uploads_wait_ms`, `uploads_copy_wait_ms`: the time threads stood at the lock of the uploads
//!   of buffer objects and taken buffers (`crate::shadow`), summed over threads, and the time
//!   the submissions that take those uploads waited for the closes still reading their bytes
//!   with the lock let go (`CLANCY_UPLOAD_COPY_OFFLOCK`).

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Time between two lines.
const EVERY: Duration = Duration::from_secs(5);
/// The part of a phase that has a line of its own.
const SETTLE: Duration = Duration::from_secs(1);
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
    TableApart,
    TableNested,
    /// Since the start: not averaged ([`EVER`]).
    TableNesting,
    /// As the one before.
    TableStuck,
    ObjectBytes,
    ObjectUpBytes,
    ObjectNs,
    ObjectUps,
    ViewTables,
    ViewLooked,
    ViewEntries,
    ViewNs,
    SubmitNs,
    Submits,
    SubmitCalls,
    SubmitMerged,
    UploadsWaitNs,
    UploadsCopyWaitNs,
}

const COUNTS: usize = N::UploadsCopyWaitNs as usize + 1;
/// Those counted since the start.
const EVER: [N; 2] = [N::TableNesting, N::TableStuck];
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
    /// The switches on (`crate::ab`), and since when.
    ab: u32,
    phase: Instant,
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
    let line = line.get_or_insert(Line {
        since: now,
        ab: crate::ab::bits(),
        phase: now,
        world: None,
        presents: 0,
        drawn,
        last: drawn,
    });
    if line.world.is_none() && drawn.saturating_sub(line.last) >= WORLD_DRAWS {
        line.world = Some(now);
    }
    line.last = drawn;
    line.presents += 1;
    // (The phases change just before this, at the same present: what is counted is of the phase
    // that ended.)
    let ab = crate::ab::bits();
    let (long, before) = (now.duration_since(line.since), line.since.duration_since(line.phase));
    let settled = crate::ab::any() && before.is_zero() && long >= SETTLE;
    if ab == line.ab && !settled && long < EVERY {
        return;
    }
    let n: [u64; COUNTS] = std::array::from_fn(|i| NOW[i].swap(0, Relaxed));
    for what in EVER {
        NOW[what as usize].fetch_add(n[what as usize], Relaxed);
    }
    let presents = line.presents as f64;
    let per = |what: N| n[what as usize] as f64 / presents;
    let ms = |what: N| per(what) / 1e6;
    let mb = |what: N| per(what) / 1e6;
    tracing::info!(
        "processor counts: ab={} phase_s={:.1} presents={} world_s={:.0} draws={:.0} frame_ms={:.2} live_ms={:.4} live_made={:.2} live_read={:.0} \
         live_pages={:.1} table_wait_ms={:.4} table_waits={:.2} table_write_ms={:.4} table_firsts={:.1} \
         table_apart={:.1} table_nested={:.2} table_nesting={} table_stuck={} object_mb={:.3} object_up_mb={:.3} object_ms={:.4} object_ups={:.1} view_tables={:.0} \
         view_looked={:.0} view_entries={:.0} view_ms={:.4} submit_ms={:.4} submits={:.2} submit_calls={:.2} \
         submit_merged={:.2} uploads_wait_ms={:.4} uploads_copy_wait_ms={:.4}",
        line.ab,
        before.as_secs_f64(),
        line.presents,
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
        per(N::TableApart),
        per(N::TableNested),
        n[N::TableNesting as usize],
        n[N::TableStuck as usize],
        mb(N::ObjectBytes),
        mb(N::ObjectUpBytes),
        ms(N::ObjectNs),
        per(N::ObjectUps),
        per(N::ViewTables),
        per(N::ViewLooked),
        per(N::ViewEntries),
        ms(N::ViewNs),
        ms(N::SubmitNs),
        per(N::Submits),
        per(N::SubmitCalls),
        per(N::SubmitMerged),
        ms(N::UploadsWaitNs),
        ms(N::UploadsCopyWaitNs),
    );
    if ab != line.ab {
        (line.ab, line.phase) = (ab, now);
    }
    (line.since, line.presents, line.drawn) = (now, 0, drawn);
}
