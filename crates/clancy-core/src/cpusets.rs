//! Which processors the layer's background and frame threads prefer, by
//! Windows' CPU sets, on two kinds of host. Both off by default:
//!
//! - `CLANCY_SLOW_FIRST=1`, a hybrid processor only (cores of two efficiency
//!   classes within the process's processors): the layer's pipeline workers
//!   prefer the cores of the lowest class while nothing waits for them. A
//!   worker a draw waits for is raised by its waiter (the pipeline module's
//!   boost) and then runs anywhere ([`any_processor`]) until it is done with
//!   that pipeline; it goes back to the slow cores before it takes the next
//!   ([`background_thread`]). Storage and audio threads stay where Windows
//!   puts them: a late storage read is a late texture.
//! - `CLANCY_SMT_SPLIT=1`, a processor of one class whose cores all have two
//!   hardware threads, six cores or fewer within the process's processors
//!   (4C/8T, 6C/12T): the layer's frame threads prefer the first hardware
//!   thread of each core ([`frame_thread`]), and its pipeline workers the
//!   second, as above, so a compile shares a core with a frame thread less
//!   often. The title's threads are not placed.
//!
//! A CPU set selection is a preference Windows keeps while the sets are
//! available to the process, within a thread's affinity mask. Nothing is
//! placed where Windows does not describe its sets, or describes processors
//! of more than one group.

use std::sync::OnceLock;

const SLOW_FIRST: &str = "CLANCY_SLOW_FIRST";
const SMT_SPLIT: &str = "CLANCY_SMT_SPLIT";

/// One CPU set: its id, its logical processor (group 0), its core and the
/// core's efficiency class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Set {
    id: u32,
    processor: u8,
    core: u8,
    class: u8,
}

/// The sets each side prefers; empty: not placed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Plan {
    background: Vec<u32>,
    frame: Vec<u32>,
}

/// The sets of `records` (`GetSystemCpuSetInformation`'s records: size and
/// type, then id, group, processor, core, cache, node and class at 8, 12,
/// 14, 15, 16, 17 and 18) on processors of `mask`; `None` if a record is
/// cut short or any set lies outside group 0.
fn parse(records: &[u8], mask: usize) -> Option<Vec<Set>> {
    let mut sets = Vec::new();
    let mut at = 0;
    while at + 8 <= records.len() {
        let size = u32::from_le_bytes(records[at..at + 4].try_into().ok()?) as usize;
        if size < 20 || at + size > records.len() {
            return None;
        }
        let r = &records[at..at + size];
        if u32::from_le_bytes(r[4..8].try_into().ok()?) == 0 {
            if u16::from_le_bytes([r[12], r[13]]) != 0 {
                return None;
            }
            let set = Set { id: u32::from_le_bytes(r[8..12].try_into().ok()?), processor: r[14], core: r[15], class: r[18] };
            if (set.processor as u32) < usize::BITS && mask >> set.processor & 1 != 0 {
                sets.push(set);
            }
        }
        at += size;
    }
    Some(sets)
}

/// The slow-first plan of `sets`: the lowest class's sets for the
/// background, where there are two classes or more.
fn slow_first_plan(sets: &[Set]) -> Plan {
    let (Some(low), Some(high)) = (sets.iter().map(|s| s.class).min(), sets.iter().map(|s| s.class).max()) else {
        return Plan::default();
    };
    if low == high {
        return Plan::default();
    }
    Plan { background: sets.iter().filter(|s| s.class == low).map(|s| s.id).collect(), frame: Vec::new() }
}

/// The SMT split of `sets`: the second hardware thread of each core for
/// the background, the first for frame threads, where the cores are of one
/// class, six or fewer, and each has two.
fn smt_split_plan(sets: &[Set]) -> Plan {
    let mut cores: Vec<u8> = sets.iter().map(|s| s.core).collect();
    cores.sort_unstable();
    cores.dedup();
    let one_class = sets.iter().all(|s| sets.first().is_some_and(|f| f.class == s.class));
    if sets.is_empty() || !one_class || cores.len() > 6 {
        return Plan::default();
    }
    let mut plan = Plan::default();
    for core in cores {
        let mut of: Vec<&Set> = sets.iter().filter(|s| s.core == core).collect();
        if of.len() != 2 {
            return Plan::default();
        }
        of.sort_unstable_by_key(|s| s.processor);
        plan.frame.push(of[0].id);
        plan.background.push(of[1].id);
    }
    plan
}

/// This process's plan, read once: slow-first when asked and the processor
/// is hybrid, else the SMT split when asked and it fits, else none.
fn plan() -> &'static Plan {
    static PLAN: OnceLock<Plan> = OnceLock::new();
    PLAN.get_or_init(|| {
        let (slow, split) = (crate::switch::on(SLOW_FIRST), crate::switch::on(SMT_SPLIT));
        if !slow && !split {
            return Plan::default();
        }
        let Some(sets) = sys::records().and_then(|r| parse(&r, sys::process_mask().unwrap_or(usize::MAX))) else {
            tracing::info!("cpu sets: Windows does not describe its sets in one group; nothing is placed ({SLOW_FIRST}, {SMT_SPLIT})");
            return Plan::default();
        };
        if slow {
            let plan = slow_first_plan(&sets);
            if !plan.background.is_empty() {
                tracing::info!(
                    slow = plan.background.len(),
                    of = sets.len(),
                    "cpu sets: the pipeline workers prefer the slowest cores while nothing waits for them ({SLOW_FIRST})"
                );
                return plan;
            }
            tracing::info!("cpu sets: {SLOW_FIRST} asked, but the process's cores are of one class; nothing is placed");
        }
        if split {
            let plan = smt_split_plan(&sets);
            if !plan.background.is_empty() {
                tracing::info!(
                    cores = plan.frame.len(),
                    "cpu sets: the layer's frame threads prefer each core's first hardware thread, the pipeline \
                     workers its second ({SMT_SPLIT})"
                );
                return plan;
            }
            tracing::info!(
                "cpu sets: {SMT_SPLIT} asked, but the process's cores are not six or fewer of one class with two \
                 hardware threads each; nothing is placed"
            );
        }
        Plan::default()
    })
}

/// The calling thread is a background one (a pipeline worker that nothing
/// waits for now): it prefers the plan's background sets. Whether it was
/// placed.
pub fn background_thread() -> bool {
    let ids = &plan().background;
    !ids.is_empty() && sys::select_current(ids)
}

/// The calling thread is one of the layer's frame threads: it prefers the
/// plan's frame sets, if any.
pub fn frame_thread() {
    let ids = &plan().frame;
    if !ids.is_empty() {
        sys::select_current(ids);
    }
}

/// Whether background threads are placed at all.
pub fn placing() -> bool {
    !plan().background.is_empty()
}

/// A background thread something waits for now (`thread`, a handle with
/// the right to set its limited information) runs on any processor until
/// it places itself again ([`background_thread`]).
pub fn any_processor(thread: isize) {
    if placing() {
        sys::select(thread, &[]);
    }
}

/// [`any_processor`] for the calling thread.
pub fn any_processor_current() {
    if placing() {
        sys::select_current(&[]);
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::System::SystemInformation::GetSystemCpuSetInformation;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, SetThreadSelectedCpuSets,
    };

    /// `GetSystemCpuSetInformation` for this process, as bytes.
    pub(super) fn records() -> Option<Vec<u8>> {
        let mut len = 0u32;
        // SAFETY: a size query; nothing is written with no buffer.
        unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut len, GetCurrentProcess(), 0) };
        if len == 0 {
            return None;
        }
        // (In 8-byte words, for the records' alignment.)
        let mut words = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: a buffer of the size Windows asked for.
        let ok = unsafe { GetSystemCpuSetInformation(words.as_mut_ptr().cast(), len, &mut len, GetCurrentProcess(), 0) } != 0;
        ok.then(|| words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect())
    }

    pub(super) fn process_mask() -> Option<usize> {
        let (mut process, mut system) = (0usize, 0usize);
        // SAFETY: the process's pseudo handle, and two masks to fill.
        let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } != 0;
        ok.then_some(process)
    }

    pub(super) fn select_current(ids: &[u32]) -> bool {
        // SAFETY: this thread's pseudo handle.
        select(unsafe { GetCurrentThread() } as isize, ids)
    }

    /// `ids` empty: the selection cleared.
    pub(super) fn select(thread: isize, ids: &[u32]) -> bool {
        let list = if ids.is_empty() { std::ptr::null() } else { ids.as_ptr() };
        // SAFETY: the caller's handle; ids Windows listed, or none.
        unsafe { SetThreadSelectedCpuSets(thread as _, list, ids.len() as u32) != 0 }
    }
}

#[cfg(not(windows))]
mod sys {
    pub(super) fn records() -> Option<Vec<u8>> {
        None
    }
    pub(super) fn process_mask() -> Option<usize> {
        None
    }
    pub(super) fn select_current(_: &[u32]) -> bool {
        false
    }
    pub(super) fn select(_: isize, _: &[u32]) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A set's record as Windows lays it out: size 32, type 0.
    fn record(id: u32, processor: u8, core: u8, class: u8) -> Vec<u8> {
        let mut r = vec![0u8; 32];
        r[0..4].copy_from_slice(&32u32.to_le_bytes());
        r[8..12].copy_from_slice(&id.to_le_bytes());
        r[14] = processor;
        r[15] = core;
        r[18] = class;
        r
    }

    /// i5-13600KF: six cores of class 1 with two threads (0-11), eight of
    /// class 0 with one (12-19); ids from 0x100.
    fn hybrid() -> Vec<u8> {
        let mut all = Vec::new();
        for p in 0..20u8 {
            let (core, class) = if p < 12 { (p / 2, 1) } else { (p - 6, 0) };
            all.extend(record(0x100 + p as u32, p, core, class));
        }
        all
    }

    #[test]
    fn slow_first_takes_the_lowest_class_of_the_process_s_processors() {
        let sets = parse(&hybrid(), usize::MAX).unwrap();
        assert_eq!(sets.len(), 20);
        let plan = slow_first_plan(&sets);
        assert_eq!(plan.background, (12..20).map(|p| 0x100 + p).collect::<Vec<u32>>());
        assert!(plan.frame.is_empty());
        // Two P cores and eight E cores (0xFF00F): still hybrid.
        let sets = parse(&hybrid(), 0xFF00F).unwrap();
        assert_eq!(slow_first_plan(&sets).background.len(), 8);
        // P cores only: one class, nothing.
        assert_eq!(slow_first_plan(&parse(&hybrid(), 0xFFF).unwrap()), Plan::default());
    }

    #[test]
    fn the_smt_split_fits_four_or_six_cores_with_two_threads() {
        // 4C/8T of the P cores (0xFF).
        let plan = smt_split_plan(&parse(&hybrid(), 0xFF).unwrap());
        assert_eq!(plan.frame, vec![0x100, 0x102, 0x104, 0x106]);
        assert_eq!(plan.background, vec![0x101, 0x103, 0x105, 0x107]);
        // 6C/12T.
        assert_eq!(smt_split_plan(&parse(&hybrid(), 0xFFF).unwrap()).frame.len(), 6);
        // One thread per core (0x55), two classes, more than six cores: nothing.
        for mask in [0x55, 0xF00FF, usize::MAX] {
            assert_eq!(smt_split_plan(&parse(&hybrid(), mask).unwrap()), Plan::default(), "{mask:#x}");
        }
        assert_eq!(smt_split_plan(&[]), Plan::default());
    }

    #[test]
    fn records_cut_short_or_of_another_group_give_none() {
        let all = hybrid();
        assert_eq!(parse(&all[..40], usize::MAX), None);
        let mut other = record(1, 0, 0, 0);
        other[12] = 1;
        assert_eq!(parse(&other, usize::MAX), None);
        assert_eq!(parse(&[], usize::MAX), Some(Vec::new()));
    }
}
