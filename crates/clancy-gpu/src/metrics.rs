//! Measuring aid, in every build (nothing without the variable):
//! `CLANCY_METRICS=<csv>` gets one line per present, for comparing runs and the phases of `CLANCY_AB` offline:
//!
//! - `frame`, `time_ms` (since the first line), `frame_ms` (since the last);
//! - `draws`: draws run on the host since the last present (the world is
//!   on screen from the first frame of 500 or more);
//! - `ram_commit_mb`, `ram_working_set_mb`: the process's private committed
//!   memory and working set;
//! - `vram_used_mb`, `vram_budget_mb`, `shared_used_mb`: the card's own
//!   memory this process uses and the budget the system gives it, and the
//!   PC's memory shared with the card in use (where what does not fit on
//!   the card goes), read every [`VRAM_EVERY`] presents;
//! - `ab`: the `CLANCY_AB` switches on (a bit each);
//! - `card_<pool>_mb`, `card_free_mb`, `pc_layer_mb`: the layer's own account
//!   (`crate::hostmem`) read with the card's memory: what each pool holds on
//!   the card, the free space of the layer's heaps there, and all the layer
//!   holds in the PC's memory; of the free space, the streamed textures'
//!   heaps' (`card_streamed_free_mb`), and the count of `crate::heaps`'
//!   heaps (`layer_heaps`, 128 MB each); then those heaps by kind (`heaps_card`, the
//!   buffers a frame makes and lets go, and `heaps_tiles`, reserved buffers' tiles), each
//!   with its free MB;
//! - `page_faults`: the process's page faults since the last line (soft
//!   ones included: first touches of fresh memory, write-watch and guard
//!   faults);
//! - `aim`: 1 while a pad's left trigger is held past half at the input's
//!   last poll with the player on foot (the title's aim, the mouse's right
//!   button included), else 0 ([`note_aim`]): which frames of a run are
//!   aimed. In a vehicle the trigger is the brake, reverse or throttle, and
//!   is not counted;
//! - `pipe_wait_ms`: the time the title's threads stood at pipelines being
//!   made (waiting for one, or making it themselves), counted whole in the
//!   line of the frame each wait ended in, summed over threads (two threads
//!   at the same pipeline count twice);
//!   `pipes_made`: host pipelines created since the last line, from their
//!   blobs or compiled, by any thread;
//! - `mips_told`: changes of what a mip handle shows told to the staged
//!   views since the last line (`crate::descriptor::stage`, either way:
//!   `CLANCY_MIP_CHANGES_APART`); `buffer_changes`: changes counted in the
//!   count every draw state's answers of buffer copies stand on (mip
//!   handles' among them unless told apart); `log_lock_us`: the time the
//!   staged views' makings and the passes over heaps' buffer views spent at
//!   the lock of the log of those changes, waiting included, summed over
//!   threads; `memo_drops`: draw states' memos of buffer copies emptied
//!   within a frame by a change of that count (each memo once, whatever it
//!   held);
//! - the streaming's waits (`crate::streamwait`): the storage requests ended
//!   since the last line (`ds_done`), those waiting for a worker now
//!   (`ds_waiting`), and over the ended ones the sums, in ms, of their time
//!   from the title's Submit (`ds_wait_ms`), of it in the queue
//!   (`ds_queue_ms`) and of the workers' phases (`ds_read_ms`,
//!   `ds_inflate_ms`, `ds_unpack_ms`, `ds_land_ms`: a mip read's detiling);
//!   the time from Submit of the requests ended since the last reading of the
//!   card's memory, as `ds_p50_ms`, `ds_p95_ms`, `ds_p99_ms`; the finer mip
//!   sets the title asked for and those that came in since the last line
//!   (`mips_asked`, `mips_in`), the time the latter stood below what was
//!   asked, summed (`mips_wait_ms`), those waiting at the last reading and of
//!   them for a quarter of a second or more (`mips_open`, `mips_late`); and
//!   `driving`: 1 while the player is at a vehicle's controls;
//! - the streamed pool at the last reading: its use and budget, MB
//!   (`pool_used_mb`, `pool_budget_mb`), the ceiling the card's room allows a
//!   Series S pool (`pool_ceiling_mb`, the budget where that is off), and the
//!   hand-outs refused for its budget since the last line (`pool_refused`).
//!   The last columns.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// A pad's left trigger held past half at the input's last poll ([`note_aim`]).
static AIM: AtomicBool = AtomicBool::new(false);

/// Called by the input's poll: whether a pad's left trigger (the title's
/// aim, whatever presses it) is held past half now with the player on foot.
/// The metrics line's `aim`.
pub fn note_aim(held: bool) {
    if AIM.load(Relaxed) != held {
        AIM.store(held, Relaxed);
    }
}

/// Presents between two readings of the card's memory (a system call each).
const VRAM_EVERY: u64 = 15;

struct Out {
    file: std::io::BufWriter<std::fs::File>,
    start: std::time::Instant,
    last_ms: f64,
    drawn: u64,
    vram: [u64; 3],
    pools: Vec<u64>,
    lines: u64,
    /// The process's page-fault count at the last line.
    faults: u64,
    /// Title threads' time at pipelines being made (us) and pipelines
    /// created, since the start, at the last line.
    pipes: (u64, u64),
    /// The streaming's waits at the last line.
    waits: crate::streamwait::Csv,
    /// Mip handle changes, buffer changes, nanoseconds at the log's lock
    /// and memo drops, since the start, at the last line.
    changes: [u64; 4],
}

/// The account's columns: a pool's name as in the code, lower case.
fn pool_columns() -> String {
    crate::hostmem::POOLS
        .iter()
        .map(|p| format!(",card_{}_mb", format!("{p:?}").to_ascii_lowercase()))
        .collect::<String>()
        + ",card_free_mb,pc_layer_mb,card_streamed_free_mb,layer_heaps,pipes_kept,pipes_used_9000f"
        + ",heaps_card,heaps_card_free_mb,heaps_tiles,heaps_tiles_free_mb"
}

/// The account's figures in MB, in [`pool_columns`]'s order.
fn pool_figures() -> Vec<u64> {
    use crate::hostmem::{POOLS, Place};
    let a = crate::hostmem::now();
    let mut v: Vec<u64> = POOLS.iter().map(|&p| a.pools[p as usize][Place::Card as usize] >> 20).collect();
    v.push(a.free[Place::Card as usize] >> 20);
    v.push(a.total(Place::Pc) >> 20);
    // Of the free space: the streamed textures' heaps' (D3D12 Memory
    // Allocator's); the rest is in the layer's heaps, held by count.
    v.push(a.streamed_free >> 20);
    v.push(crate::heaps::counts()[3]);
    // Graphics pipelines kept, and those drawn with in the last 9,000
    // frames (some 4 to 6 minutes): counted every 40th reading only (a walk
    // over every pipeline), the last count repeated between.
    static PIPES: std::sync::Mutex<([u64; 2], u32)> = std::sync::Mutex::new(([0, 0], 0));
    let mut pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
    if pipes.1.is_multiple_of(40) {
        pipes.0 = crate::pipeline::use_counts(9000);
    }
    pipes.1 += 1;
    v.extend(pipes.0);
    // The layer's card heaps by kind: the buffers a frame makes and lets go,
    // and the reserved buffers' tiles; each as heaps held and free MB.
    for (heaps, free) in crate::heaps::card_kinds() {
        v.push(heaps);
        v.push(free >> 20);
    }
    v
}

fn out() -> Option<&'static Mutex<Out>> {
    static OUT: OnceLock<Option<Mutex<Out>>> = OnceLock::new();
    OUT.get_or_init(|| {
        let path = std::env::var_os("CLANCY_METRICS")?;
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).ok()?);
        writeln!(
            file,
            "frame,time_ms,frame_ms,draws,ram_commit_mb,ram_working_set_mb,vram_used_mb,vram_budget_mb,shared_used_mb,ab{},page_faults,aim,pipe_wait_ms,pipes_made,mips_told,buffer_changes,log_lock_us,memo_drops{}",
            pool_columns(),
            crate::streamwait::COLUMNS
        )
        .ok()?;
        tracing::info!(path = %std::path::Path::new(&path).display(), "metrics: a line per present");
        crate::descriptor::stage::count_changes();
        Some(Mutex::new(Out {
            file,
            start: std::time::Instant::now(),
            last_ms: 0.0,
            drawn: crate::draw::drawn(),
            vram: [0; 3],
            pools: vec![0; crate::hostmem::POOLS.len() + 6],
            lines: 0,
            faults: 0,
            pipes: crate::pipeline::waited_and_made(),
            waits: crate::streamwait::Csv::new(),
            changes: changes(),
        }))
    })
    .as_ref()
}

/// Whether a CSV is asked for this run. (Its clock starts at the first present, not here.)
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CLANCY_METRICS").is_some())
}

/// The counts behind the CSV's mip and buffer columns, since the start.
fn changes() -> [u64; 4] {
    let (mips, buffers, lock_ns) = crate::descriptor::stage::change_counts();
    [mips, buffers, lock_ns, crate::draw::memo_drops()]
}

/// The title's present `frame` was counted.
pub(crate) fn presented(frame: u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let Some(out) = out() else {
        return;
    };
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: a valid out structure of the size given.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    let drawn = crate::draw::drawn();
    let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
    let read = o.lines.is_multiple_of(VRAM_EVERY);
    if read
        && let Some([budget, used, _, shared]) = crate::host::host().and_then(|h| h.video_memory())
    {
        o.vram = [used, budget, shared];
        o.pools = pool_figures();
    }
    o.lines += 1;
    let now = o.start.elapsed().as_secs_f64() * 1000.0;
    let dt = now - o.last_ms;
    o.last_ms = now;
    let draws = drawn.saturating_sub(o.drawn);
    o.drawn = drawn;
    let mb = |b: u64| b >> 20;
    let [used, budget, shared] = o.vram.map(mb);
    let ab = crate::ab::bits();
    let pools: String = o.pools.iter().map(|v| format!(",{v}")).collect();
    // The first line counts from the process's start.
    let faults = u64::from(c.PageFaultCount);
    let faulted = faults.saturating_sub(o.faults);
    o.faults = faults;
    let aim = u8::from(AIM.load(Relaxed));
    let pipes = crate::pipeline::waited_and_made();
    let (waited_us, made) = (pipes.0.saturating_sub(o.pipes.0), pipes.1.saturating_sub(o.pipes.1));
    o.pipes = pipes;
    let now_changes = changes();
    let [mips, buffers, lock_ns, drops] = std::array::from_fn(|i| now_changes[i].saturating_sub(o.changes[i]));
    o.changes = now_changes;
    let waits = o.waits.line(read);
    let _ = writeln!(
        o.file,
        "{frame},{now:.3},{dt:.3},{draws},{},{},{used},{budget},{shared},{ab}{pools},{faulted},{aim},{:.1},{made},{mips},{buffers},{:.1},{drops}{waits}",
        mb(c.PagefileUsage as u64),
        mb(c.WorkingSetSize as u64),
        waited_us as f64 / 1e3,
        lock_ns as f64 / 1e3,
    );
    // Whole lines on disk now and then: a run is often ended by force.
    if o.lines.is_multiple_of(60) {
        let _ = o.file.flush();
    }
}
