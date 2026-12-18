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
//!   faults), the last column.

use std::io::Write;
use std::sync::{Mutex, OnceLock};

/// Presents between two readings of the card's memory (a system call each).
const VRAM_EVERY: u64 = 15;

// Sums are worker time, not extra wall time. Concurrent waits can overlap.
const ACTIVITY_COLUMNS: &str = "gpu_wait_sum_us,relay_wait_sum_us,xell_wait_sum_us,pipeline_wait_sum_us,pager_wait_sum_us,present_sum_us,sweep_sum_us,pipes_blob,pipes_comp,stream_refused,stream_rest_mb";
type Counters = [u64; 10];

fn activity(current: Counters, prev: &mut Counters) -> Counters {
    let delta = std::array::from_fn(|i| current[i].saturating_sub(prev[i]));
    *prev = current;
    delta
}

#[test]
fn r15_interval_counters_do_not_repeat_and_preserve_csv_width() {
    let mut last = [0; 10];
    assert_eq!(activity([9; 10], &mut last), [9; 10]);
    assert_eq!(activity([9; 10], &mut last), [0; 10]);
    assert_eq!(activity([1; 10], &mut last), [0; 10]);
    assert_eq!(activity([4; 10], &mut last), [3; 10]);
    assert_eq!(ACTIVITY_COLUMNS.split(',').count(), last.len() + 1);
}

struct Out {
    file: std::io::BufWriter<std::fs::File>,
    start: std::time::Instant,
    last_ms: f64,
    drawn: u64,
    // Cached CSV fields, empty for a failed sample, never stale.
    memory: (String, String),
    lines: u64,
    /// The process's page-fault count at the last line.
    faults: u64,
    activity: Counters,
    available_mib: u64,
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
    // The resident graphics index is sampled every 40th reading.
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

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CLANCY_METRICS").is_some())
}

fn memory_fields(vram: Option<[u64; 3]>, pools: &[u64]) -> (String, String) {
    use std::fmt::Write;
    let Some([used, budget, shared]) = vram else {
        return (",,".to_string(), ",".repeat(pool_columns().matches(',').count()));
    };
    let mut text = String::new();
    for v in pools {
        let _ = write!(text, ",{v}");
    }
    (format!("{},{},{}", used >> 20, budget >> 20, shared >> 20), text)
}

#[test]
fn memory_fields_keep_the_last_column_in_place() {
    let width = pool_columns().matches(',').count();
    let missing = memory_fields(None, &[]);
    let present = memory_fields(Some([3 << 20, 4 << 20, 2 << 20]), &vec![9; width]);
    assert_eq!(present.0, "3,4,2");
    for (vram, pools) in [present, missing] {
        let sample = crate::hitch::sample();
        let activity = ",0".repeat(ACTIVITY_COLUMNS.split(',').count());
        let line = format!("{vram},0{pools},1234,{sample}{activity},42");
        assert_eq!(line.split(',').count(), 6 + width + crate::hitch::COLUMNS.split(',').count() + ACTIVITY_COLUMNS.split(',').count());
        assert_eq!(line.split(',').next_back(), Some("42"));
    }
}

fn out() -> Option<&'static Mutex<Out>> {
    static OUT: OnceLock<Option<Mutex<Out>>> = OnceLock::new();
    OUT.get_or_init(|| {
        let path = std::env::var_os("CLANCY_METRICS")?;
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).ok()?);
        writeln!(
            file,
            "frame,time_ms,frame_ms,draws,ram_commit_mb,ram_working_set_mb,vram_used_mb,vram_budget_mb,shared_used_mb,ab{},available_ram_mib,{},{ACTIVITY_COLUMNS},page_faults",
            pool_columns(), crate::hitch::COLUMNS
        )
        .ok()?;
        tracing::info!(path = %std::path::Path::new(&path).display(), "metrics: a line per present");
        Some(Mutex::new(Out {
            file,
            start: std::time::Instant::now(),
            last_ms: 0.0,
            drawn: crate::draw::drawn(),
            memory: Default::default(),
            lines: 0,
            faults: 0,
            activity: [0; 10],
            available_mib: 0,
        }))
    })
    .as_ref()
}

/// The title's present `frame` was counted.
pub(crate) fn presented(frame: u64, sample: crate::hitch::Sample) {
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
    if o.lines.is_multiple_of(VRAM_EVERY) {
        o.available_mib = crate::host::available_physical_ram().unwrap_or(0) >> 20;
        o.memory = match crate::host::host().and_then(|h| h.video_memory()) {
            Some([budget, used, _, shared]) if budget > 0 => memory_fields(Some([used, budget, shared]), &pool_figures()),
            _ => memory_fields(None, &[]),
        };
    }
    o.lines += 1;
    let now = o.start.elapsed().as_secs_f64() * 1000.0;
    let dt = now - o.last_ms;
    o.last_ms = now;
    let draws = drawn.saturating_sub(o.drawn);
    o.drawn = drawn;
    let mb = |b: u64| b >> 20;
    let ab = crate::ab::bits();
    // The first line counts from the process's start.
    let faults = u64::from(c.PageFaultCount);
    let faulted = faults.saturating_sub(o.faults);
    o.faults = faults;
    let available_mib = o.available_mib;
    let [gpu, relay, xell] = crate::hitch::extra_waits();
    let (blobs, compiled) = crate::pipeline::in_play_counts();
    let (refused, rest) = crate::pager::stream_counters();
    let [gpu, relay, xell, pipe, pager, present, sweep, blobs, compiled, refused] = activity(
        [gpu, relay, xell, crate::pipeline::blocked_us_total(), crate::pager::wait_us_total(),
         crate::host::present_us_total(), crate::host::sweep_us_total(), blobs, compiled, refused],
        &mut o.activity,
    );
    let Out { file, memory, .. } = &mut *o;
    let (vram, pools) = memory;
    let _ = writeln!(
        file,
        "{frame},{now:.3},{dt:.3},{draws},{},{},{vram},{ab}{pools},{available_mib},{sample},{gpu},{relay},{xell},{pipe},{pager},{present},{sweep},{blobs},{compiled},{refused},{rest},{faulted}",
        mb(c.PagefileUsage as u64),
        mb(c.WorkingSetSize as u64),
    );
    // Whole lines on disk now and then: a run is often ended by force.
    if o.lines.is_multiple_of(60) {
        let _ = o.file.flush();
    }
}
