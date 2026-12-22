//! The title's record sets kept under their 16-bit limit, build 1.0.2.1
//! only (`CLANCY_RECORD_SET_GUARD`: `0` off; `report`; `1`, the default
//! since 2.0).
//!
//! A record set (0x30 bytes: `+0x08` its buffer, `+0x24` the count of
//! records, `+0x26` the bytes used, `+0x28` the buffer's size, `+0x2A`
//! flags, u16 each) keeps its records at the end of its buffer, the newest
//! first (`buffer + size - used`); a record says its size at `+0x0E` and its
//! type at `+0x0F`, 0 when killed. The growth (`+0x4DA2E30`) computes the
//! new size in 32 bits and stores it in 16 (`mov [r14+28h], di` at
//! `+0x4DA2EB0`): a set whose records pass 0xFFE0 bytes gets a size of
//! 0x00E0 or so, and the next records are written about 64 KiB below its
//! buffer, over whatever lies there. Records of type 0x1A (0x30 bytes, put
//! only by `+0x4E4E010`) are never dropped by the compaction's merging
//! (`+0x4E4E59E`), so a set of them in a long session reaches the limit at
//! 1,365 records [inferred from the code; not seen in our logs].
//!
//! Here the type-0x1A putter is hooked at its entry. A put that would take
//! the set's bytes past 0xFF00 walks the set's records first (each size and
//! type checked, the walk must end at the buffer's end). With `report`
//! that is all: the log says which set, how full, and what would be
//! dropped, the 1st, 2nd, 4th... time. With `1` the oldest live records are
//! killed by the title's own kill (`+0x4E4E790`) until 0x8000 bytes are
//! left, and the set is compacted by the title's own compaction
//! (`+0x5296600`), on the putting thread, before the put. A set whose walk
//! does not hold is left alone and said. The records dropped are the
//! oldest of a set that would otherwise be written below its buffer.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use clancy_loader::callhook::{self, Regs};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_RECORD_SET_GUARD";

/// The type-0x1A putter `(set, ...)`: `push r14; push rsi; push rdi; push
/// rbx; sub rsp, 28h`.
const PUTTER: usize = 0x4E4_E010;
const PUTTER_ENTRY: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28];
/// The kill of a record `(record)` and the compaction of a set `(set)`.
const KILL: usize = 0x4E4_E790;
const COMPACT: usize = 0x529_6600;

/// The code the guard relies on, compared before anything is placed.
const CHECKS: [(usize, &[u8], &str); 7] = [
    (
        PUTTER,
        &[
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x4D, 0x89, 0xCE, 0x4C, 0x89, 0xC3, 0x41, 0xB0, 0x1A, 0x41, 0xB1, 0x20, 0x48,
            0x89, 0xCE, 0xE8, 0x63, 0x4D, 0xF5, 0xFF,
        ],
        "the type-0x1a putter (its set in RCX, type 0x1a, 0x20 bytes after the record's head)",
    ),
    (
        KILL,
        &[
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x0F, 0xB7, 0x41, 0x0C, 0xA9, 0x00, 0x10, 0x00, 0x00, 0x75, 0x1A, 0x25, 0xFF, 0xEF, 0x00, 0x00, 0xC7,
            0x41, 0x08, 0x00, 0x00, 0x00, 0x00, 0xC6, 0x41, 0x0F, 0x00, 0x66, 0x89, 0x41, 0x0C,
        ],
        "the record's kill (type 0, its release when flagged)",
    ),
    (0x4E4_E7BA, &[0x48, 0x89, 0xCE, 0xE8, 0xDE, 0x34, 0xF8, 0xFF], "the kill's release call"),
    (COMPACT, &[0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x18], "the compaction"),
    (0x4DA_2EAC, &[0x49, 0x89, 0x5E, 0x08, 0x66, 0x41, 0x89, 0x7E, 0x28], "the growth's 16-bit store of the size"),
    (0x4E4_E59E, &[0x80, 0xFB, 0x1A, 0x74, 0xB8], "the merging's pass over type 0x1a"),
    (0x4E4_DF49, &[0xE8, 0xC2, 0x00, 0x00, 0x00], "the putter's caller"),
];

/// Bytes used past which a put is looked at, and those kept by the drop.
const NEAR: u32 = 0xFF00;
const KEEP: u32 = 0x8000;
/// A type-0x1A record's bytes.
const RECORD: u32 = 0x30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Report,
    Act,
}

/// What `CLANCY_RECORD_SET_GUARD` asks for: unset, `1` or `on` drop (the
/// default since 2.0); `report` tells; anything else leaves the title's
/// code as it is.
fn mode(value: Option<&str>) -> Option<Mode> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("report") => Some(Mode::Report),
        None | Some("1" | "on") => Some(Mode::Act),
        _ => None,
    }
}

/// A set's head as the title keeps it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Head {
    buffer: u64,
    count: u16,
    used: u16,
    size: u16,
    flags: u16,
}

impl Head {
    fn read(b: &[u8; 0x30]) -> Self {
        let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        Self {
            buffer: u64::from_le_bytes(b[8..16].try_into().expect("eight bytes")),
            count: u16_at(0x24),
            used: u16_at(0x26),
            size: u16_at(0x28),
            flags: u16_at(0x2A),
        }
    }

    fn text(&self) -> String {
        format!("{} records, {:#x} bytes used of {:#x}, flags {:#x}", self.count, self.used, self.size, self.flags)
    }
}

/// The records of a set, newest first: `(address, size, type)`; `None`
/// when the walk does not hold (a size under 16, a type past 0x24, a record
/// past the buffer, or not ending at its end).
fn records(h: &Head, read: impl Fn(u64) -> [u8; 16]) -> Option<Vec<(u64, u8, u8)>> {
    if h.size == 0 || h.used > h.size || h.buffer < 1 << 16 || h.buffer >= 1 << 47 || u32::from(h.count) * 0x10 > u32::from(h.used) {
        return None;
    }
    let end = h.buffer + u64::from(h.size);
    let mut at = end - u64::from(h.used);
    let mut all = Vec::with_capacity(usize::from(h.count));
    for _ in 0..h.count {
        if at + 0x10 > end {
            return None;
        }
        let r = read(at);
        let (size, kind) = (r[0x0E], r[0x0F]);
        if size < 0x10 || kind > 0x24 || at + u64::from(size) > end {
            return None;
        }
        all.push((at, size, kind));
        at += u64::from(size);
    }
    (at == end).then_some(all)
}

/// The oldest live records to kill so that the live bytes are `keep` or
/// fewer, and the live bytes left.
fn oldest(all: &[(u64, u8, u8)], keep: u32) -> (Vec<u64>, u32) {
    let mut live: u32 = all.iter().filter(|r| r.2 != 0).map(|r| u32::from(r.1)).sum();
    let mut kill = Vec::new();
    for &(at, size, kind) in all.iter().rev() {
        if live <= keep {
            break;
        }
        if kind != 0 {
            kill.push(at);
            live -= u32::from(size);
        }
    }
    (kill, live)
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static ACT: AtomicBool = AtomicBool::new(false);
static NEAR_SEEN: AtomicU64 = AtomicU64::new(0);
static BROKEN: AtomicU64 = AtomicU64::new(0);
static DROPS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// On while this thread runs the title's kill and compaction.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// # Safety
/// `set` is the set the title is putting into on this thread.
unsafe fn head(set: u64) -> Head {
    // SAFETY: the caller's promise.
    Head::read(&unsafe { std::ptr::read_volatile(set as *const [u8; 0x30]) })
}

/// The read of a record's head, inside a set whose walk is being checked.
fn read16(at: u64) -> [u8; 16] {
    // SAFETY: `records` reads only inside the set's buffer, which it checked
    // against the set's own head first.
    unsafe { std::ptr::read_volatile(at as *const [u8; 16]) }
}

/// Before the type-0x1A putter, with its registers.
unsafe extern "C" fn before_put(regs: *mut Regs) {
    if BUSY.try_with(Cell::get).unwrap_or(true) {
        return;
    }
    // SAFETY: the thunk's saved registers.
    let set = unsafe { (*regs).rcx };
    if set == 0 || set & 7 != 0 || set >= 1 << 47 {
        return;
    }
    // SAFETY: the set the title is putting into on this thread.
    let h = unsafe { head(set) };
    if u32::from(h.used) + RECORD <= NEAR {
        return;
    }
    let n = NEAR_SEEN.fetch_add(1, Relaxed) + 1;
    let Some(all) = records(&h, read16) else {
        let b = BROKEN.fetch_add(1, Relaxed) + 1;
        if b.is_power_of_two() {
            tracing::warn!("record set: set {set:#x} is near its 16-bit limit but its records do not walk; left alone: {} ({SWITCH})", h.text());
        }
        return;
    };
    let live: u32 = all.iter().filter(|r| r.2 != 0).map(|r| u32::from(r.1)).sum();
    if live + RECORD <= NEAR {
        // Killed records the title's next growth compacts away.
        return;
    }
    let (kill, left) = oldest(&all, KEEP);
    if !ACT.load(Relaxed) {
        if n.is_power_of_two() {
            tracing::warn!(
                "record set: set {set:#x} would pass its 16-bit limit: {}, {live:#x} live; with {SWITCH}=1 the {} oldest records would be dropped ({left:#x} left); {n} so far",
                h.text(),
                kill.len()
            );
        }
        return;
    }
    let base = BASE.load(Relaxed);
    // SAFETY: the title's own functions, their bytes compared at install.
    let (kill_fn, compact_fn) = unsafe {
        (
            std::mem::transmute::<usize, unsafe extern "C" fn(u64)>(base + KILL),
            std::mem::transmute::<usize, unsafe extern "C" fn(u64)>(base + COMPACT),
        )
    };
    let _ = BUSY.try_with(|b| b.set(true));
    // SAFETY: live records of this set (walked above), then the set, on the
    // thread that owns the put; as the title's own growth compacts it.
    unsafe {
        for &at in &kill {
            kill_fn(at);
        }
        compact_fn(set);
    }
    let _ = BUSY.try_with(|b| b.set(false));
    // SAFETY: as above.
    let after = unsafe { head(set) };
    let sound = records(&after, read16).is_some() && u32::from(after.used) + RECORD <= NEAR;
    let d = DROPS.fetch_add(1, Relaxed) + 1;
    if d.is_power_of_two() || !sound {
        tracing::warn!(
            "record set: set {set:#x} kept under its 16-bit limit: {} oldest records dropped and compacted, before {}, after {}{}; {d} so far ({SWITCH})",
            kill.len(),
            h.text(),
            after.text(),
            if sound { "" } else { " (THE SET DOES NOT WALK AFTER)" }
        );
    }
}

/// Hooks the type-0x1A putter in the image at `base`, unless
/// `CLANCY_RECORD_SET_GUARD` is off, if it is build 1.0.2.1. Call before the
/// title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(mode) = mode(std::env::var(SWITCH).ok().as_deref()) else {
        return;
    };
    if blake3_hex != RETAIL_BUILD {
        tracing::info!("record set: none for this build ({SWITCH})");
        return;
    }
    for (rva, bytes, what) in CHECKS {
        // SAFETY: the retail image (its hash), mapped at `base`.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } != bytes {
            tracing::warn!("record set: title+{rva:#x} ({what}) is not the code read; nothing placed ({SWITCH})");
            return;
        }
    }
    BASE.store(base, Relaxed);
    ACT.store(mode == Mode::Act, Relaxed);
    // SAFETY: the putter's entry, compared above (whole instructions, no
    // RIP-relative operand, no branch into them); no title code runs yet.
    match unsafe { callhook::hook_entry(base + PUTTER, &PUTTER_ENTRY, before_put) } {
        Ok(()) => tracing::info!(
            "record set: puts into a set near its 16-bit limit are {} ({SWITCH}={})",
            if mode == Mode::Act { "kept under it by dropping its oldest records" } else { "told, not changed" },
            if mode == Mode::Act { "1" } else { "report" }
        ),
        Err(e) => tracing::warn!("record set: the putter not hooked: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(mode(None), Some(Mode::Act), "on by default");
        assert_eq!(mode(Some("0")), None);
        assert_eq!(mode(Some("off")), None);
        assert_eq!(mode(Some(" Report ")), Some(Mode::Report));
        assert_eq!(mode(Some("1")), Some(Mode::Act));
        assert_eq!(mode(Some("yes")), None);
    }

    /// A set of `n` type-0x1A records at the end of a buffer of `size`.
    fn set(n: usize, size: u16) -> (Vec<u8>, Head) {
        let mut buf = vec![0u8; usize::from(size)];
        let start = usize::from(size) - n * 0x30;
        for i in 0..n {
            buf[start + i * 0x30 + 0x0E] = 0x30;
            buf[start + i * 0x30 + 0x0F] = 0x1A;
        }
        (buf, Head { buffer: 0x10_0000, count: n as u16, used: (n * 0x30) as u16, size, flags: 0 })
    }

    fn reader(buf: &[u8], buffer: u64) -> impl Fn(u64) -> [u8; 16] + '_ {
        move |at| {
            let o = (at - buffer) as usize;
            buf[o..o + 16].try_into().unwrap()
        }
    }

    #[test]
    fn a_full_set_walks_and_drops_its_oldest_half() {
        let (buf, h) = set(1364, 0xFFE0);
        let all = records(&h, reader(&buf, h.buffer)).unwrap();
        assert_eq!(all.len(), 1364);
        let (kill, left) = oldest(&all, KEEP);
        assert!(left <= KEEP && left + 0x30 > KEEP);
        // The oldest is the last in the buffer.
        assert_eq!(kill[0], all.last().unwrap().0);
        assert_eq!(kill.len() + (left / 0x30) as usize, 1364);
    }

    #[test]
    fn killed_records_are_not_dropped_again() {
        let (mut buf, h) = set(10, 0x200);
        let start = 0x200 - 10 * 0x30;
        // The oldest two are dead already.
        buf[start + 9 * 0x30 + 0x0F] = 0;
        buf[start + 8 * 0x30 + 0x0F] = 0;
        let all = records(&h, reader(&buf, h.buffer)).unwrap();
        // Eight live records of 0x30: down to six, the two oldest live go.
        let (kill, left) = oldest(&all, 0x30 * 6);
        assert_eq!(kill, [all[7].0, all[6].0]);
        assert_eq!(left, 0x30 * 6);
        let (kill, left) = oldest(&all, 0x60);
        assert_eq!((kill.len(), left), (6, 0x60));
    }

    #[test]
    fn a_set_that_does_not_walk_is_left_alone() {
        let (mut buf, h) = set(10, 0x200);
        buf[0x200 - 10 * 0x30 + 0x30 + 0x0E] = 0x08;
        assert!(records(&h, reader(&buf, h.buffer)).is_none());
        let (buf, mut h) = set(10, 0x200);
        h.count = 11;
        assert!(records(&h, reader(&buf, h.buffer)).is_none());
        let (buf, mut h) = set(10, 0x200);
        h.used -= 0x30;
        assert!(records(&h, reader(&buf, h.buffer)).is_none(), "not ending at the end");
    }

    #[test]
    fn the_checked_code_is_whole_instructions() {
        for (rva, bytes, what) in CHECKS {
            let all: Vec<_> = iced_x86::Decoder::with_ip(64, bytes, rva as u64, 0).into_iter().collect();
            assert!(all.iter().all(|i| !i.is_invalid()), "{what}");
            assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), bytes.len(), "{what}");
        }
        assert_eq!(CHECKS[0].1[..9], PUTTER_ENTRY);
        // The caller calls the putter.
        let d = i32::from_le_bytes(CHECKS[6].1[1..5].try_into().unwrap());
        assert_eq!((CHECKS[6].0 + 5).wrapping_add_signed(d as isize), PUTTER);
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds() {
        let base = crate::title_exe::mapped();
        for (rva, bytes, what) in CHECKS {
            // SAFETY: bytes of the copy.
            assert_eq!(unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) }, bytes, "{what}");
        }
    }
}
