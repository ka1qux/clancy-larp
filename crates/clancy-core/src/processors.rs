//! How many logical processors this process may run on, and whether that
//! makes a small processor for the layer's thread defaults.
//!
//! Counted from the process's affinity mask, not from the machine: a user who
//! limits the game to some of the processors (Task Manager, `start
//! /affinity`), or a test that pins it, gets the defaults of that many.

use std::sync::OnceLock;

/// At most this many logical processors is a small processor (six cores with
/// two threads each, or fewer): there the layer's helper threads compete with
/// the title's own for the processor, and its thread defaults are leaner.
pub const SMALL: usize = 12;

/// The logical processors this process may run on: those of its affinity
/// mask (`GetProcessAffinityMask`), else `available_parallelism` (4 when that
/// fails too). Read once.
pub fn usable() -> usize {
    static USABLE: OnceLock<usize> = OnceLock::new();
    *USABLE.get_or_init(|| {
        let usable = counted(process_mask(), std::thread::available_parallelism().map_or(4, |n| n.get()));
        tracing::info!(usable, small = is_small(usable), weak = is_weak(usable), "processors: the process may run on {usable}");
        usable
    })
}

/// Whether `usable` logical processors make a small processor ([`SMALL`]).
pub fn is_small(usable: usize) -> bool {
    usable <= SMALL
}

/// [`is_small`] of this process's [`usable`] processors.
pub fn small() -> bool {
    is_small(usable())
}

/// At most this many logical processors is a weak processor (four cores
/// with two threads each, or fewer): there each thread of the layer's, and
/// each of the title's past the console's own count, takes a core the frame
/// needs, and the layer does less work of its own unasked.
pub const WEAK: usize = 8;

/// Whether `usable` logical processors make a weak processor ([`WEAK`]).
pub fn is_weak(usable: usize) -> bool {
    usable <= WEAK
}

/// [`is_weak`] of this process's [`usable`] processors: of its affinity
/// mask, so a process limited to a few processors is weak too.
pub fn weak() -> bool {
    is_weak(usable())
}

/// A switch that is on by default on a weak processor only ([`weak`]): as
/// `name` says when it is set ([`crate::switch::on`]), else [`weak`].
pub fn on_when_weak(name: &str) -> bool {
    on_when_weak_in(name, std::env::var_os(name).as_deref(), weak)
}

/// [`on_when_weak`] from a value already read, `weak` asked only when unset.
fn on_when_weak_in(name: &str, value: Option<&std::ffi::OsStr>, weak: impl FnOnce() -> bool) -> bool {
    match value {
        None => weak(),
        Some(_) => crate::switch::value_on(name, value),
    }
}

/// The processors of `mask`, or `otherwise` (at least 1) with no mask: the
/// host answers none, or 0 for a process with threads in several groups.
fn counted(mask: Option<usize>, otherwise: usize) -> usize {
    match mask {
        Some(mask) if mask != 0 => mask.count_ones() as usize,
        _ => otherwise.max(1),
    }
}

#[cfg(windows)]
fn process_mask() -> Option<usize> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: the process's pseudo handle, and two masks to fill.
    let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } != 0;
    ok.then_some(process)
}

#[cfg(not(windows))]
fn process_mask() -> Option<usize> {
    None
}

/// Whether the processors this process may run on are of more than one
/// efficiency class: performance and efficiency cores (a hybrid processor,
/// Intel's 12th generation and later), as Windows tells each core's class.
/// `false` where Windows does not say, or tells one class. Read once.
pub fn hybrid() -> bool {
    static HYBRID: OnceLock<bool> = OnceLock::new();
    *HYBRID.get_or_init(|| {
        let classes = core_classes(&core_records(), process_mask());
        let hybrid = classes > 1;
        tracing::info!(hybrid, classes, "processors: cores of {classes} efficiency class(es)");
        hybrid
    })
}

/// Windows' records of the processor cores (`GetLogicalProcessorInformationEx`,
/// `RelationProcessorCore`), as bytes; empty where it does not answer.
#[cfg(windows)]
fn core_records() -> Vec<u8> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
    let mut len = 0u32;
    // SAFETY: a size query; nothing is written with no buffer.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: a buffer of the size Windows asked for.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut len) } != 0;
    if ok {
        buf.truncate(len as usize);
        buf
    } else {
        Vec::new()
    }
}

#[cfg(not(windows))]
fn core_records() -> Vec<u8> {
    Vec::new()
}

/// How many efficiency classes the cores in `records` have, counting only
/// cores with a processor in `mask` (processor group 0; all with no mask).
/// A record: its kind and size (two dwords), the core's flags and class
/// (bytes 8 and 9), its group count (bytes 30 and 31), then its groups'
/// masks (a pointer-sized mask, then the group's number).
fn core_classes(records: &[u8], mask: Option<usize>) -> usize {
    const MASK_AT: usize = 32;
    let word = size_of::<usize>();
    let mut seen = [false; 256];
    let mut at = 0;
    while at + 8 <= records.len() {
        let size = u32::from_le_bytes(records[at + 4..at + 8].try_into().unwrap_or([0; 4])) as usize;
        if size < MASK_AT + word + 2 || at + size > records.len() {
            break;
        }
        let record = &records[at..at + size];
        let class = record[9];
        let core_mask = usize::from_le_bytes(record[MASK_AT..MASK_AT + word].try_into().unwrap_or([0; size_of::<usize>()]));
        let group = u16::from_le_bytes([record[MASK_AT + word], record[MASK_AT + word + 1]]);
        let ours = match mask {
            Some(m) if m != 0 => group == 0 && core_mask & m != 0,
            _ => true,
        };
        if ours {
            seen[class as usize] = true;
        }
        at += size;
    }
    seen.iter().filter(|&&s| s).count()
}

#[cfg(test)]
mod tests {
    use super::{SMALL, WEAK, core_classes, counted, is_small, is_weak, on_when_weak_in, usable};

    #[test]
    fn the_mask_counts_its_processors() {
        assert_eq!(counted(Some(0xfff), 20), 12);
        assert_eq!(counted(Some(0b1010_0101), 20), 4);
        assert_eq!(counted(Some(usize::MAX), 4), usize::BITS as usize);
    }

    #[test]
    fn no_mask_or_an_empty_one_falls_back() {
        assert_eq!(counted(None, 20), 20);
        assert_eq!(counted(Some(0), 20), 20);
        assert_eq!(counted(None, 0), 1);
    }

    #[test]
    fn twelve_processors_or_fewer_are_small() {
        assert!(is_small(1));
        assert!(is_small(6));
        assert!(is_small(SMALL));
        assert!(!is_small(SMALL + 1));
        assert!(!is_small(20));
    }

    #[test]
    fn eight_processors_or_fewer_are_weak() {
        assert!(is_weak(4));
        assert!(is_weak(WEAK));
        assert!(!is_weak(WEAK + 1));
        assert!(!is_weak(12));
        // Every weak processor is a small one too.
        assert!(WEAK <= SMALL);
    }

    #[test]
    fn a_weak_default_follows_the_processor_unless_set() {
        let os = |v: &'static str| Some(std::ffi::OsStr::new(v));
        assert!(on_when_weak_in("X", None, || true));
        assert!(!on_when_weak_in("X", None, || false));
        assert!(on_when_weak_in("X", os("1"), || false));
        assert!(!on_when_weak_in("X", os("0"), || true));
        assert!(!on_when_weak_in("X", os(""), || true));
        // Set, the processor is not asked.
        assert!(on_when_weak_in("X", os("1"), || unreachable!()));
    }

    /// A core's record as Windows lays it out on a 64-bit PC: kind, size,
    /// flags, class, reserved bytes, group count, mask, group, padding.
    fn core(class: u8, mask: usize) -> Vec<u8> {
        let mut r = vec![0u8; 48];
        r[4..8].copy_from_slice(&48u32.to_le_bytes());
        r[9] = class;
        r[30] = 1;
        r[32..40].copy_from_slice(&(mask as u64).to_le_bytes());
        r
    }

    #[test]
    fn cores_of_two_classes_make_a_hybrid_processor() {
        // Six performance cores (two threads each) and eight efficiency cores.
        let mut hybrid = Vec::new();
        for c in 0..6 {
            hybrid.extend(core(1, 0b11 << (2 * c)));
        }
        for c in 0..8 {
            hybrid.extend(core(0, 1 << (12 + c)));
        }
        assert_eq!(core_classes(&hybrid, None), 2);
        assert_eq!(core_classes(&hybrid, Some(usize::MAX)), 2);
        // Pinned to the performance cores: one class.
        assert_eq!(core_classes(&hybrid, Some(0xfff)), 1);
        // Eight cores of one class (two threads each).
        let mut even = Vec::new();
        for c in 0..8 {
            even.extend(core(0, 0b11 << (2 * c)));
        }
        assert_eq!(core_classes(&even, None), 1);
        assert_eq!(core_classes(&[], None), 0);
        // A record cut short stops the count.
        assert_eq!(core_classes(&even[..20], None), 0);
    }

    #[test]
    fn this_process_may_run_on_at_least_one() {
        assert!(usable() >= 1);
    }
}
