//! A line in the log for a frame that took far longer than the frames before it (1.9): when a
//! player says the game stutters, the log says when, how long, and what the card's memory and
//! frame generation were at that moment. `CLANCY_HITCH_MS` is how long a frame must take to be
//! told (65 ms unless set; 0: none told).

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

// Peaks are independent and can overlap on different threads. Charge an
// operation to the interval in which it finishes. Bytes are requested spans,
// never a substitute for the OS page-fault counter.
static GPU_SUM: AtomicU64 = AtomicU64::new(0);
static RELAY_SUM: AtomicU64 = AtomicU64::new(0);
static XELL_SUM: AtomicU64 = AtomicU64::new(0);
pub(crate) fn extra_waits() -> [u64; 3] {
    [GPU_SUM.load(Relaxed), RELAY_SUM.load(Relaxed), XELL_SUM.load(Relaxed)]
}

pub(crate) static GPU_WAIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static RELAY_WAIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static PIPE_WAIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static PAGER_WAIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static SWEEP: AtomicU64 = AtomicU64::new(0);
pub(crate) static PRESENT: AtomicU64 = AtomicU64::new(0);
pub(crate) static XELL_WAIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static PAGER_COMMIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static PAGER_DECOMMIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static PAGER_REUSE: AtomicU64 = AtomicU64::new(0);
pub(crate) static MIP_COLD: AtomicU64 = AtomicU64::new(0);
pub(crate) static WC_COMMIT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn note(counter: &AtomicU64, elapsed: std::time::Duration) {
    let us = elapsed.as_micros() as u64;
    if us > 0 {
        if std::ptr::eq(counter, &GPU_WAIT) { GPU_SUM.fetch_add(us, Relaxed); }
        else if std::ptr::eq(counter, &RELAY_WAIT) { RELAY_SUM.fetch_add(us, Relaxed); }
        else if std::ptr::eq(counter, &XELL_WAIT) { XELL_SUM.fetch_add(us, Relaxed); }
    }
    if us > counter.load(Relaxed) {
        counter.fetch_max(us, Relaxed);
    }
}

pub(crate) const COLUMNS: &str = "gpu_wait_max_us,relay_wait_max_us,pipeline_wait_max_us,pager_wait_max_us,sweep_max_us,present_max_us,xell_max_us,pager_commit_kib,pager_decommit_kib,pager_reuse_kib,mip_cold_kib,wc_commit_kib";

#[derive(Clone, Copy)]
pub(crate) struct Sample([u64; 12]);

impl std::fmt::Display for Sample {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, n) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            write!(f, "{n}")?;
        }
        Ok(())
    }
}

pub(crate) fn sample() -> Sample {
    Sample([
        GPU_WAIT.swap(0, Relaxed), RELAY_WAIT.swap(0, Relaxed),
        PIPE_WAIT.swap(0, Relaxed), PAGER_WAIT.swap(0, Relaxed),
        SWEEP.swap(0, Relaxed), PRESENT.swap(0, Relaxed), XELL_WAIT.swap(0, Relaxed),
        PAGER_COMMIT.swap(0, Relaxed) >> 10, PAGER_DECOMMIT.swap(0, Relaxed) >> 10,
        PAGER_REUSE.swap(0, Relaxed) >> 10, MIP_COLD.swap(0, Relaxed) >> 10,
        WC_COMMIT.swap(0, Relaxed) >> 10,
    ])
}

fn generation_label(xess: Option<u32>, intel_chain: bool, generated: u32) -> String {
    match xess {
        Some(each) if each > 1 => format!("XeSS {each}x"),
        _ if intel_chain => "XeSS (no current multiplier)".to_owned(),
        _ if generated > 0 => format!("{generated} generated to each"),
        _ => "off".to_owned(),
    }
}

/// The frames before one that its own time is set against.
const BEFORE: usize = 30;
/// At least this many of them, or nothing is told (the first frames, after a line was logged).
const FEWEST: usize = 10;
/// Lines told at most this often (a burst of long frames is one line, with a count).
const APART_MS: u64 = 1000;

fn threshold_ms() -> u32 {
    static MS: OnceLock<u32> = OnceLock::new();
    *MS.get_or_init(|| std::env::var("CLANCY_HITCH_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(65))
}

/// The median of the frames before (in microseconds) where `gap` is a hitch at `threshold_ms`:
/// as long as the threshold at least, and the frames before it running at under half of it
/// or a spike at least three times the preceding median. A steady 30 FPS
/// baseline is just above half of 65 ms and used to hide even a 1s pause.
pub(crate) fn hitch(gap: u32, before: &[u32], threshold_ms: u32) -> Option<u32> {
    let threshold = threshold_ms.checked_mul(1000)?;
    if threshold == 0 || gap < threshold || before.len() < FEWEST {
        return None;
    }
    let mut sorted = before.to_vec();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    (median.saturating_mul(2) < threshold || gap / 3 >= median).then_some(median)
}

#[derive(Clone, Copy, Default)]
struct FrameSnap {
    init: bool,
    pipe_us: u64,
    pipe_blob_n: u64,
    pipe_comp_n: u64,
    sweep_us: u64,
    present_us: u64,
    pager_us: u64,
    drawn: u64,
}

impl FrameSnap {
    fn capture() -> Self {
        let (pipe_blob_n, pipe_comp_n) = crate::pipeline::in_play_counts();
        Self {
            init: true,
            pipe_us: crate::pipeline::blocked_us_total(),
            pipe_blob_n,
            pipe_comp_n,
            sweep_us: crate::host::sweep_us_total(),
            present_us: crate::host::present_us_total(),
            pager_us: crate::pager::wait_us_total(),
            drawn: crate::draw::drawn(),
        }
    }
}

/// Called with the time between presents just measured (the last of `times`, in microseconds).
pub(crate) fn presented(times: &[u32], sample: Sample) {
    static PREV: Mutex<FrameSnap> = Mutex::new(FrameSnap {
        init: false,
        pipe_us: 0,
        pipe_blob_n: 0,
        pipe_comp_n: 0,
        sweep_us: 0,
        present_us: 0,
        pager_us: 0,
        drawn: 0,
    });
    let cur = FrameSnap::capture();
    let prev = {
        let mut guard = PREV.lock().unwrap_or_else(|e| e.into_inner());
        let old = *guard;
        *guard = cur;
        old
    };
    let Some((&gap, rest)) = times.split_last() else { return };
    let before = &rest[rest.len().saturating_sub(BEFORE)..];
    let Some(median) = hitch(gap, before, threshold_ms()) else { return };
    static START: OnceLock<Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + APART_MS;
    let last = LAST.load(Relaxed);
    if last != 0 && now - last < APART_MS {
        HELD.fetch_add(1, Relaxed);
        return;
    }
    LAST.store(now, Relaxed);
    let held = HELD.swap(0, Relaxed);
    let memory = crate::cardmem::figures().map_or_else(|| "unknown".to_owned(), |f| format!("{} of {} MB", f.used >> 20, f.budget >> 20));
    let fg_label = generation_label(crate::xefg::status().map(|(_, each)| each), crate::xefg::presents(), crate::dlssfg::generated_each());
    let [gpu, relay, pipe, pager, sweep, present, xell, committed, decommitted, reuse, mip, wc] = sample.0;
    let (pipe_ms, pipes_blob, pipes_comp, sweep_ms, present_ms, pager_ms, draws) = if prev.init {
        (
            cur.pipe_us.saturating_sub(prev.pipe_us) as f64 / 1e3,
            cur.pipe_blob_n.saturating_sub(prev.pipe_blob_n),
            cur.pipe_comp_n.saturating_sub(prev.pipe_comp_n),
            cur.sweep_us.saturating_sub(prev.sweep_us) as f64 / 1e3,
            cur.present_us.saturating_sub(prev.present_us) as f64 / 1e3,
            cur.pager_us.saturating_sub(prev.pager_us) as f64 / 1e3,
            cur.drawn.saturating_sub(prev.drawn),
        )
    } else {
        (0.0, 0, 0, 0.0, 0.0, 0.0, 0)
    };
    let (ws_mb, commit_mb, pf_total) = {
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        // SAFETY: `c` has valid `cb` and buffer size.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 {
            (c.WorkingSetSize as u64 >> 20, c.PagefileUsage as u64 >> 20, u64::from(c.PageFaultCount))
        } else {
            (0, 0, 0)
        }
    };
    let avail_phys_mb = crate::host::available_physical_ram().map_or(0, |b| b >> 20);
    tracing::warn!(
        gpu_wait_max_us = gpu, relay_wait_max_us = relay, pipeline_wait_max_us = pipe,
        pager_wait_max_us = pager, sweep_max_us = sweep, present_max_us = present, xell_max_us = xell,
        pager_commit_kib = committed, pager_decommit_kib = decommitted, pager_reuse_kib = reuse,
        mip_cold_kib = mip, wc_commit_kib = wc,
        pipe_ms = format_args!("{pipe_ms:.1}"),
        pipes_blob,
        pipes_comp,
        sweep_ms = format_args!("{sweep_ms:.1}"),
        present_ms = format_args!("{present_ms:.1}"),
        pager_ms = format_args!("{pager_ms:.1}"),
        draws,
        ws_mb,
        commit_mb,
        avail_phys_mb,
        pf_total,
        "hitch: a frame of {:.0} ms where the {} before ran at {:.1} ms (median); the card's memory {memory}; frame \
         generation {fg_label}; frame {}{}",
        f64::from(gap) / 1e3,
        before.len(),
        f64::from(median) / 1e3,
        crate::frame::current(),
        if held > 0 { format!(" ({held} more since the last such line, not told)") } else { String::new() },
    );
}

#[cfg(test)]
mod tests {
    use super::hitch;

    #[test]
    fn intel_swap_chain_is_not_reported_as_disabled() {
        assert_eq!(super::generation_label(Some(2), true, 0), "XeSS 2x");
        assert!(super::generation_label(None, true, 0).starts_with("XeSS"));
        assert_eq!(super::generation_label(None, false, 0), "off");
        assert_eq!(super::generation_label(None, false, 1), "1 generated to each");
    }

    #[test]
    fn interval_maximum_and_csv_width() {
        let t = super::AtomicU64::new(0);
        for us in [300, 28, 710_000, 5] {
            super::note(&t, std::time::Duration::from_micros(us));
        }
        assert_eq!(t.load(super::Relaxed), 710_000);
        assert_eq!(super::Sample([0; 12]).to_string().split(',').count(), super::COLUMNS.split(',').count());
    }



    #[test]
    fn only_a_long_frame_among_quick_ones_is_a_hitch() {
        assert_eq!(hitch(120_000, &[33_333; 30], 65), Some(33_333));
        assert_eq!(hitch(70_000, &[33_333; 30], 65), None);
        assert_eq!(hitch(95_000, &[33_333; 30], u32::MAX), None);
        let smooth = [16_700u32; 30];
        assert_eq!(hitch(90_000, &smooth, 65), Some(16_700));
        assert_eq!(hitch(50_000, &smooth, 65), None, "under the threshold");
        assert_eq!(hitch(90_000, &smooth[..5], 65), None, "too few frames before it");
        assert_eq!(hitch(90_000, &[40_000u32; 30], 65), None, "slow throughout: not a hitch");
        assert_eq!(hitch(900_000, &smooth, 0), None, "0: off");
    }
}
