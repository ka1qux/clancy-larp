//! In-place `ExecuteIndirect` merging (`CLANCY_INDIRECT_MERGE`, on by default;
//! `=0` / `off` disables while still collecting per-frame verdict telemetry).
//!
//! Coalesces consecutive single-record, non-counted, unclamped `ExecuteIndirect`
//! calls on the same host list into one multi-record `ExecuteIndirect` when:
//! - no title call that records into the list came between them (`HostList::title_calls`),
//! - no binding state changed between them (`draw::State::rebinds`),
//! - same kind and resolved host pipeline, neither kept alone nor clamped/split,
//! - the run's last binding left `HostList::epoch` settled and nothing moved it since,
//! - the next record lies in the same host buffer at a valid uniform stride (`step`):
//!   - on the 2nd record (`records == 1`), `step = call.at - run.at` is inferred if
//!     `step >= max(run.stride, call.stride) && step <= MAX_INFERRED_STEP && step % 4 == 0`,
//!   - on records 3+, `call.at == run.at + records * step`.

use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;

/// Maximum inferred byte stride between consecutive merged indirect records.
pub(crate) const MAX_INFERRED_STEP: u64 = 4096;

/// Whether executions are joined (`CLANCY_INDIRECT_MERGE`, on by default).
#[inline]
pub(crate) fn on() -> bool {
    crate::perf_flags::indirect_merge()
}

/// An indirect execution as the joining weighs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    /// The list's title calls before it (`HostList::title_calls`).
    pub(crate) calls: u64,
    /// The title's changes of the binding before it: `[constants, others]`.
    pub(crate) rebinds: [u64; 2],
    /// Global monotonic persistent descriptor table write count (`tablefill::persistent_writes`).
    pub(crate) persistent_writes: u64,
    /// PC numbering: 0 draw, 1 indexed draw, 2 dispatch, 10 mesh dispatch.
    pub(crate) kind: u32,
    /// The resolved host pipeline (its `ID3D12PipelineState` pointer).
    pub(crate) pipeline: usize,
    /// One record, no count buffer, and not split.
    pub(crate) single: bool,
    /// Kept alone whatever comes before or after it (split/checked/diagnostics captures).
    pub(crate) alone: bool,
    /// A clamp or check pass was recorded for its record.
    pub(crate) clamped: bool,
    /// The list's epoch before its binding.
    pub(crate) epoch: u64,
    /// The host buffer its record is in (`ID3D12Resource::as_raw() as usize`),
    /// host buffer total byte width, byte offset there, and title record stride.
    pub(crate) buffer: usize,
    pub(crate) buffer_width: u64,
    pub(crate) at: u64,
    pub(crate) stride: u32,
}

/// Executions recorded as one, or that could have been.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) kind: u32,
    pub(crate) pipeline: usize,
    pub(crate) single: bool,
    pub(crate) alone: bool,
    pub(crate) buffer: usize,
    pub(crate) buffer_width: u64,
    pub(crate) at: u64,
    pub(crate) stride: u32,
    /// Inferred byte step between consecutive records (`None` when `records == 1`).
    pub(crate) step: Option<u32>,
    pub(crate) records: u32,
    pub(crate) calls: u64,
    pub(crate) rebinds: [u64; 2],
    pub(crate) persistent_writes: u64,
    pub(crate) epoch: u64,
    /// The last execution's binding left the epoch where it found it.
    pub(crate) settled: bool,
}

impl Run {
    /// A run of `call` alone, which left the list's epoch at `epoch`.
    /// When `force_settled` is true (a freshly bound unclamped call held for merging),
    /// the run starts settled at its post-bind `epoch` so the 2nd call in a batch can join.
    pub(crate) fn of(call: &Call, epoch: u64, force_settled: bool) -> Run {
        Run {
            kind: call.kind,
            pipeline: call.pipeline,
            single: call.single,
            alone: call.alone,
            buffer: call.buffer,
            buffer_width: call.buffer_width,
            at: call.at,
            stride: call.stride,
            step: None,
            records: 1,
            calls: call.calls,
            rebinds: call.rebinds,
            persistent_writes: call.persistent_writes,
            epoch,
            settled: force_settled || epoch == call.epoch,
        }
    }

    /// Returns the step `call` would use to join `self`, if its offset follows
    /// `self` contiguously in the same buffer and the strided `ExecuteIndirect`
    /// stays strictly within `buffer_width`.
    pub(crate) fn join_step(&self, call: &Call) -> Option<u32> {
        if call.buffer != self.buffer || call.stride != self.stride {
            return None;
        }
        let step = match self.step {
            None => {
                let delta = call.at.checked_sub(self.at)?;
                let min_step = u64::from(self.stride.max(call.stride));
                if delta >= min_step && delta <= MAX_INFERRED_STEP && delta.is_multiple_of(4) {
                    u32::try_from(delta).ok()?
                } else {
                    return None;
                }
            }
            Some(step) => {
                let expected = self.at.checked_add(u64::from(self.records).checked_mul(u64::from(step))?)?;
                if call.at != expected {
                    return None;
                }
                step
            }
        };
        // D3D12 ExecuteIndirect requires ArgumentBufferOffset + MaxCommandCount * ByteStride <= ResourceWidth.
        let next_count = u64::from(self.records.checked_add(1)?);
        let span_end = self.at.checked_add(next_count.checked_mul(u64::from(step))?)?;
        let width = self.buffer_width.min(call.buffer_width);
        (span_end <= width).then_some(step)
    }

    /// `call` (which [`Verdict::Joins`] it) is now the run's last execution.
    pub(crate) fn join(&mut self, call: &Call, step: u32, epoch: u64) {
        self.step = Some(step);
        self.records += 1;
        self.calls = call.calls;
        self.rebinds = call.rebinds;
        self.persistent_writes = call.persistent_writes;
        self.settled = epoch == call.epoch;
        self.epoch = epoch;
    }

    /// Where the next record of the run would be (when `step` is known).
    #[cfg(test)]
    pub(crate) fn next(&self) -> Option<u64> {
        let step = self.step?;
        self.at.checked_add(u64::from(self.records) * u64::from(step))
    }
}

/// Whether an execution joins a list's run, and if not, why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Joins,
    First,
    Between,
    Counted,
    Alone,
    Differs,
    Clamped,
    Rebound,
    Constants,
    Unsettled,
    Apart,
}

/// Whether `call` joins `run`, the list's run when the call came.
pub(crate) fn verdict(run: Option<&Run>, call: &Call) -> Verdict {
    let Some(run) = run else {
        return Verdict::First;
    };
    if call.calls != run.calls {
        Verdict::Between
    } else if !call.single || !run.single {
        Verdict::Counted
    } else if call.alone || run.alone {
        Verdict::Alone
    } else if call.kind != run.kind || call.pipeline != run.pipeline {
        Verdict::Differs
    } else if call.clamped {
        Verdict::Clamped
    } else if call.rebinds[1] != run.rebinds[1] || call.persistent_writes != run.persistent_writes {
        Verdict::Rebound
    } else if call.rebinds[0] != run.rebinds[0] {
        Verdict::Constants
    } else if !run.settled || call.epoch != run.epoch {
        Verdict::Unsettled
    } else if run.join_step(call).is_none() {
        Verdict::Apart
    } else {
        Verdict::Joins
    }
}

/// A run's execution not recorded yet: the signature it is recorded with
/// (of the title's stride for one record, of the run's inferred step for more)
/// and the host buffer it reads.
pub(crate) struct Held {
    pub(crate) signature: ID3D12CommandSignature,
    pub(crate) buffer: ID3D12Resource,
}

impl Held {
    /// Records the execution of `run`.
    pub(crate) fn record(&self, list: &ID3D12GraphicsCommandList, run: &Run) {
        // SAFETY: an open list with the run's binding set (everything that
        // records flushes this first); `self.buffer` keeps the host resource
        // alive and `self.signature` is cached for the process.
        unsafe { list.ExecuteIndirect(&self.signature, run.records, &self.buffer, run.at, None, 0) };
    }
}

/// Of indirect executions run, by [`Verdict`], then those joined.
static COUNTS: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
const JOINED: usize = 11;

/// Records a verdict and whether the call was actually joined into the held run.
pub(crate) fn count(verdict: Verdict, joined: bool) {
    COUNTS[verdict as usize].fetch_add(1, Ordering::Relaxed);
    if joined {
        COUNTS[JOINED].fetch_add(1, Ordering::Relaxed);
    }
}

/// Periodic per-frame telemetry line (called from host frame stats).
pub(crate) fn line(frames: f64) {
    if frames <= 0.0 {
        return;
    }
    let [joins, first, between, counted, alone, differs, clamped, rebound, constants, unsettled, apart, joined] =
        std::array::from_fn::<f64, 12, _>(|i| COUNTS[i].swap(0, Ordering::Relaxed) as f64 / frames);
    let all = joins + first + between + counted + alone + differs + clamped + rebound + constants + unsettled + apart;
    if all == 0.0 {
        return;
    }
    tracing::info!(
        "indirect executions per frame: {all:.0}, {joins:.0} joinable \
         (CLANCY_INDIRECT_MERGE={}), {joined:.0} joined; other: {first:.0} first, \
         {between:.0} between, {counted:.0} counted, {alone:.0} alone, {differs:.0} differs, \
         {clamped:.0} clamped, {rebound:.0} rebound, {constants:.0} constants, \
         {unsettled:.0} unsettled, {apart:.0} apart",
        if on() { "on" } else { "off" }
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPATCH: u32 = 2;

    fn call(calls: u64, at: u64, stride: u32) -> Call {
        Call {
            calls,
            rebinds: [2, 5],
            persistent_writes: 10,
            kind: DISPATCH,
            pipeline: 0x5000,
            single: true,
            alone: false,
            clamped: false,
            epoch: 7,
            buffer: 0x100,
            buffer_width: 65536,
            at,
            stride,
        }
    }

    #[test]
    fn infers_tight_and_padded_step_on_second_call() {
        // Tight stride 12
        let first = call(3, 64, 12);
        let mut run = Run::of(&first, 7, false);
        assert!(run.settled);
        let second = call(3, 76, 12);
        assert_eq!(verdict(Some(&run), &second), Verdict::Joins);
        let step = run.join_step(&second).unwrap();
        assert_eq!(step, 12);
        run.join(&second, step, 7);
        assert_eq!((run.records, run.next()), (2, Some(88)));
        assert_eq!(verdict(Some(&run), &call(3, 88, 12)), Verdict::Joins);
        assert_eq!(verdict(Some(&run), &call(3, 100, 12)), Verdict::Apart);

        // Padded stride 32 with 12-byte payload
        let p0 = call(3, 128, 12);
        let mut prun = Run::of(&p0, 7, false);
        let p1 = call(3, 160, 12);
        assert_eq!(verdict(Some(&prun), &p1), Verdict::Joins);
        let pstep = prun.join_step(&p1).unwrap();
        assert_eq!(pstep, 32);
        prun.join(&p1, pstep, 7);
        assert_eq!(verdict(Some(&prun), &call(3, 192, 12)), Verdict::Joins);
        assert_eq!(verdict(Some(&prun), &call(3, 172, 12)), Verdict::Apart);
    }

    #[test]
    fn rejects_overlapping_unaligned_or_huge_step() {
        let first = call(3, 64, 16);
        let run = Run::of(&first, 7, false);
        assert_eq!(verdict(Some(&run), &call(3, 64, 16)), Verdict::Apart);
        assert_eq!(verdict(Some(&run), &call(3, 72, 16)), Verdict::Apart);
        assert_eq!(verdict(Some(&run), &call(3, 82, 16)), Verdict::Apart);
        assert_eq!(verdict(Some(&run), &call(3, 64 + MAX_INFERRED_STEP + 4, 16)), Verdict::Apart);
        // Strided ExecuteIndirect exceeding host buffer width is rejected
        let near_end = Call { buffer_width: 112, ..call(3, 64, 12) };
        let run_end = Run::of(&near_end, 7, false);
        let second_over = Call { buffer_width: 112, ..call(3, 96, 12) }; // 64 + 2*32 = 128 > 112
        assert_eq!(verdict(Some(&run_end), &second_over), Verdict::Apart);
    }

    #[test]
    fn separates_on_calls_rebinds_constants_and_epoch() {
        let run = Run::of(&call(3, 64, 12), 7, false);
        assert_eq!(verdict(None, &call(0, 0, 12)), Verdict::First);
        assert_eq!(verdict(Some(&run), &call(4, 76, 12)), Verdict::Between);
        assert_eq!(verdict(Some(&run), &Call { rebinds: [3, 5], ..call(3, 76, 12) }), Verdict::Constants);
        assert_eq!(verdict(Some(&run), &Call { rebinds: [2, 6], ..call(3, 76, 12) }), Verdict::Rebound);
        assert_eq!(verdict(Some(&run), &Call { persistent_writes: 11, ..call(3, 76, 12) }), Verdict::Rebound);
        assert_eq!(verdict(Some(&run), &Call { epoch: 8, ..call(3, 76, 12) }), Verdict::Unsettled);
        let unsettled = Run::of(&call(3, 64, 12), 8, false);
        assert_eq!(verdict(Some(&unsettled), &Call { epoch: 8, ..call(3, 76, 12) }), Verdict::Unsettled);
    }
}
