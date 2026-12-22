//! Global illumination after Ultra (the F10 `gi_after_ultra` row,
//! `CLANCY_GI_AFTER_ULTRA`), build 1.0.2.1 only, off by default.
//!
//! Two things the title keeps from Ultra when global illumination is turned
//! down from it within a run (the option is taken at the title's frame
//! reset):
//!
//! - **The screen probes.** The title sizes the probe buffers, and the
//!   filters over them, by the closest probe spacing of any level since the
//!   start (`title+0x1ee805e`: `cmp r15d, esi; cmovae r15d, esi`): 8 pixels at
//!   Ultra, 32 below it. A lower level after Ultra filters 16 times the
//!   probes it places, until a restart. The patch takes the current level's
//!   spacing (`mov r15d, esi`, the rest a four-byte no-op).
//! - **The reflections' tile lists.** The setup of the reflections
//!   (`title+0x1eea9e0`, called by the frame reset) makes two tile lists for
//!   each of three kinds of reflecting surface, each from the buffer and view
//!   its slot holds. At Ultra one list serves, and the second list's slots
//!   are given the first's (`title+0x1eece61`). At a lower level after that
//!   the second list is made from the first one's objects, and the passes read
//!   one list's tiles for the other: the reflections break into squares. The
//!   detour gives the second list its own objects back before the setup runs
//!   ([`with_own_tiles`]).
//!
//! Both go in before the title runs, every byte compared first; any byte
//! not as expected leaves both out, with one line in the log.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::Relaxed};

/// Off where the settings file and `CLANCY_GI_AFTER_ULTRA` say nothing: its
/// cost in frame time is not measured.
pub const DEFAULT_ON: bool = false;

/// The retail build these offsets are for (1.0.2.1, the BLAKE3 of the exe).
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `cmp r15d, esi; cmovae r15d, esi`: the closest spacing since the start.
const PROBE_SPACING: usize = 0x01ee_805e;
const PROBE_SPACING_SHIPPED: [u8; 7] = [0x41, 0x39, 0xf7, 0x44, 0x0f, 0x43, 0xfe];
/// `mov r15d, esi; nop dword [rax+0]`: the current level's spacing.
const PROBE_SPACING_CURRENT: [u8; 7] = [0x41, 0x89, 0xf7, 0x0f, 0x1f, 0x40, 0x00];

/// The reflections' setup: `push rbp; push r15; push r14; push r13`, whole
/// instructions with no relative operand.
const REFLECTION_SETUP: usize = 0x01ee_a9e0;
const REFLECTION_SETUP_PROLOGUE: [u8; 7] = [0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55];

/// Kinds of reflecting surface: one pointer each in a set of slots.
const KINDS: usize = 3;
/// The slots in the title's data, first list's and second list's: the
/// buffers, then their views.
const TILE_SLOTS: [(usize, usize); 2] = [(0x0876_e680, 0x0876_e640), (0x0876_e6a0, 0x0876_e660)];

type Slots = [AtomicUsize; KINDS];

/// The setup as it was ([`clancy_loader::detour`]).
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The title's image base, once both are placed.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The second list's own objects, kept while its slots hold the first's.
static OWN: [Slots; 2] = [const { [const { AtomicUsize::new(0) }; KINDS] }; 2];

static ON: AtomicBool = AtomicBool::new(DEFAULT_ON);
static PLACED: AtomicU8 = AtomicU8::new(PLACED_NOT_ASKED);
const PLACED_NOT_ASKED: u8 = 0;
const PLACED_YES: u8 = 1;
const PLACED_OTHER_BUILD: u8 = 2;
const PLACED_DIFFERS: u8 = 3;

/// The option's value as the run starts (`crate::settings`: the file, or
/// `CLANCY_GI_AFTER_ULTRA`, which wins); `None` is its default. Both go in at
/// start only, so a change in the menu is for the next start.
pub fn set(on: Option<bool>) {
    ON.store(on.unwrap_or(DEFAULT_ON), Relaxed);
}

pub fn on() -> bool {
    ON.load(Relaxed)
}

/// The option's line in the menu.
pub fn status() -> String {
    status_of(PLACED.load(Relaxed), on()).to_owned()
}

fn status_of(placed: u8, on: bool) -> &'static str {
    match (placed, on) {
        (PLACED_YES, true) => "active",
        (PLACED_YES, false) => "off from the next start",
        (PLACED_OTHER_BUILD, _) => "not for this game build (1.0.2.1 only)",
        (PLACED_DIFFERS, _) => "left out: the game's code is not as expected (see the log)",
        (_, true) => "on from the next start",
        _ => "",
    }
}

/// Patches the probe spacing and detours the reflections' setup of the
/// image (BLAKE3 `blake3_hex`, `size` bytes at `base`) when the option is on
/// and the image is the retail build with every byte as expected. One line
/// in the log either way; on another build nothing is read or written.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes; no title thread runs
/// yet.
pub unsafe fn install(blake3_hex: &str, base: usize, size: usize) {
    // SAFETY: the caller's promise.
    PLACED.store(unsafe { place(on(), blake3_hex, base, size) }, Relaxed);
}

/// [`install`] with the option's value given; how it stands after (one of
/// the `PLACED_*`).
///
/// # Safety
/// As [`install`].
unsafe fn place(wanted: bool, blake3_hex: &str, base: usize, size: usize) -> u8 {
    if !wanted {
        tracing::debug!("GI after Ultra: off (the gi_after_ultra option or CLANCY_GI_AFTER_ULTRA=1 turns it on), nothing placed");
        return PLACED_NOT_ASKED;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        tracing::info!("GI after Ultra: not for this game build (1.0.2.1 only), nothing placed");
        return PLACED_OTHER_BUILD;
    }
    // SAFETY: the caller's image.
    let placed = unsafe { checks(base, size) }.and_then(|()| {
        BASE.store(base, Relaxed);
        // SAFETY: the setup's first bytes, compared in `checks` (whole
        // instructions, no relative operand); the hook has its signature (one
        // pointer in rcx, nothing returned); no title thread runs yet.
        unsafe {
            clancy_loader::detour(
                base + REFLECTION_SETUP,
                &REFLECTION_SETUP_PROLOGUE,
                &[],
                reflection_setup as *const () as usize,
                &ORIGINAL,
            )
        }
        .map_err(|e| format!("the reflections' setup not detoured: {e}"))?;
        // SAFETY: whole instructions compared in `checks`; the new ones end
        // where they did and nothing after reads the flags the compare set
        // (a call follows); no title thread runs yet.
        unsafe { clancy_loader::patch(base + PROBE_SPACING, &PROBE_SPACING_SHIPPED, &PROBE_SPACING_CURRENT) }
            .map_err(|e| format!("the probe spacing not patched ({e}); the reflections' tile lists are kept apart"))
    });
    match placed {
        Ok(()) => {
            tracing::info!(
                "GI after Ultra: on for build 1.0.2.1 (screen probes sized for the current level, the reflections' tile lists kept apart); gi_after_ultra = off or CLANCY_GI_AFTER_ULTRA=0 turns it off"
            );
            PLACED_YES
        }
        Err(why) => {
            tracing::warn!("GI after Ultra: left out: {why}");
            PLACED_DIFFERS
        }
    }
}

/// Every byte both changes stand on is in the image and as expected.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes.
unsafe fn checks(base: usize, size: usize) -> Result<(), String> {
    let slots_end = TILE_SLOTS.iter().flat_map(|&(a, b)| [a, b]).max().unwrap_or(0) + KINDS * 8;
    if size < slots_end {
        return Err(format!("the image is {size:#x} bytes, short of the tile list slots"));
    }
    for (at, expected) in [(PROBE_SPACING, &PROBE_SPACING_SHIPPED[..]), (REFLECTION_SETUP, &REFLECTION_SETUP_PROLOGUE[..])] {
        // SAFETY: inside the mapped image (checked against `size` above).
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, expected.len()) };
        if found != expected {
            return Err(format!("title+{at:#x} holds {found:02x?}, not {expected:02x?}"));
        }
    }
    Ok(())
}

/// In place of the reflections' setup: the same, with the second lists'
/// slots given their own objects first ([`with_own_tiles`]).
extern "system" fn reflection_setup(reset: *const std::ffi::c_void) {
    // SAFETY: what `clancy_loader::detour` stored before the hook could be
    // reached: the setup as it was, of this signature.
    let original: extern "system" fn(*const std::ffi::c_void) = unsafe { std::mem::transmute(ORIGINAL.load(Relaxed)) };
    let base = BASE.load(Relaxed);
    // SAFETY: aligned pointer slots in the title's data of the image at
    // `base`, `KINDS` of each (checked against the image's size at install);
    // only the setup, which runs on the frame reset while nothing draws,
    // writes them.
    let at = |rva: usize| unsafe { &*((base + rva) as *const Slots) };
    let lists = [0, 1].map(|i| (at(TILE_SLOTS[i].0), at(TILE_SLOTS[i].1), &OWN[i]));
    let separated = with_own_tiles(&lists, || original(reset));
    if separated != 0 {
        tracing::info!(separated, "GI after Ultra: the reflections' second tile lists given their own buffers back");
    }
}

/// Runs `setup` with each slot of a second list that holds its first list's
/// object given back its own (kept in `own`, or none, so the setup makes
/// one). An object of its own that `setup` then puts aside for the first
/// list's is kept in `own`, so none is lost. How many slots were given back.
fn with_own_tiles(lists: &[(&Slots, &Slots, &Slots); 2], setup: impl FnOnce()) -> usize {
    let shares = |first: &AtomicUsize, second: &AtomicUsize| {
        let object = second.load(Relaxed);
        object != 0 && object == first.load(Relaxed)
    };
    let mut given_back = 0;
    let mut before = [[0usize; KINDS]; 2];
    for ((first, second, own), before) in lists.iter().zip(&mut before) {
        for kind in 0..KINDS {
            if shares(&first[kind], &second[kind]) {
                second[kind].store(own[kind].swap(0, Relaxed), Relaxed);
                given_back += 1;
            }
            before[kind] = second[kind].load(Relaxed);
        }
    }
    setup();
    for ((first, second, own), before) in lists.iter().zip(&before) {
        for kind in 0..KINDS {
            if before[kind] != 0 && shares(&first[kind], &second[kind]) {
                own[kind].store(before[kind], Relaxed);
            }
        }
    }
    given_back
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> Slots {
        [const { AtomicUsize::new(0) }; KINDS]
    }

    fn values(s: &Slots) -> [usize; KINDS] {
        s.each_ref().map(|v| v.load(Relaxed))
    }

    /// The title's setup as read: each list made from the object its slot
    /// holds, or from a new one; at Ultra the second slots get the first's.
    fn title(first: &Slots, second: &Slots, ultra: bool, next: &AtomicUsize) {
        for (a, b) in first.iter().zip(second) {
            if a.load(Relaxed) == 0 {
                a.store(next.fetch_add(0x10, Relaxed), Relaxed);
            }
            if ultra {
                b.store(a.load(Relaxed), Relaxed);
            } else if b.load(Relaxed) == 0 {
                b.store(next.fetch_add(0x10, Relaxed), Relaxed);
            }
        }
    }

    #[test]
    fn the_second_lists_keep_their_own_objects_across_ultra() {
        let (f0, s0, o0, f1, s1, o1) = (slots(), slots(), slots(), slots(), slots(), slots());
        let next = AtomicUsize::new(0x100);
        let lists = [(&f0, &s0, &o0), (&f1, &s1, &o1)];
        let run = |ultra| {
            with_own_tiles(&lists, || {
                title(&f0, &s0, ultra, &next);
                title(&f1, &s1, ultra, &next);
            })
        };
        assert_eq!(run(false), 0);
        let (a0, b0, a1, b1) = (values(&f0), values(&s0), values(&f1), values(&s1));
        assert!(a0.iter().all(|v| !b0.contains(v)) && a1.iter().all(|v| !b1.contains(v)));
        for _ in 0..3 {
            // Ultra: the title shares; the own objects are kept aside.
            assert_eq!(run(true), 0);
            assert_eq!((values(&s0), values(&o0), values(&s1), values(&o1)), (a0, b0, a1, b1));
            // Another reset at Ultra: given back, shared again, kept again.
            assert_eq!(run(true), 2 * KINDS);
            assert_eq!((values(&s0), values(&o0)), (a0, b0));
            // Down from Ultra: each list from its own objects again.
            assert_eq!(run(false), 2 * KINDS);
            assert_eq!((values(&f0), values(&s0), values(&o0)), (a0, b0, [0; KINDS]));
            assert_eq!((values(&f1), values(&s1), values(&o1)), (a1, b1, [0; KINDS]));
        }
        // No object was made or lost on the way.
        assert_eq!(next.load(Relaxed), 0x100 + 4 * KINDS * 0x10);
    }

    #[test]
    fn a_start_at_ultra_makes_the_second_lists_when_it_leaves() {
        let (f0, s0, o0, f1, s1, o1) = (slots(), slots(), slots(), slots(), slots(), slots());
        let next = AtomicUsize::new(0x100);
        let lists = [(&f0, &s0, &o0), (&f1, &s1, &o1)];
        let run = |ultra| {
            with_own_tiles(&lists, || {
                title(&f0, &s0, ultra, &next);
                title(&f1, &s1, ultra, &next);
            })
        };
        assert_eq!(run(true), 0);
        assert_eq!(run(false), 2 * KINDS);
        for (f, s) in [(&f0, &s0), (&f1, &s1)] {
            assert!(f.iter().zip(s).all(|(a, b)| a.load(Relaxed) != b.load(Relaxed) && b.load(Relaxed) != 0));
        }
    }

    #[test]
    fn the_patch_keeps_its_length_and_the_slots_do_not_overlap() {
        assert_eq!(PROBE_SPACING_SHIPPED.len(), PROBE_SPACING_CURRENT.len());
        let mut sets: Vec<usize> = TILE_SLOTS.iter().flat_map(|&(a, b)| [a, b]).collect();
        sets.sort_unstable();
        assert!(sets.iter().all(|at| at % 8 == 0));
        assert!(sets.windows(2).all(|w| w[1] - w[0] >= KINDS * 8));
    }

    #[test]
    fn nothing_is_placed_unless_asked_and_on_the_retail_build() {
        // SAFETY: neither reaches the image: off, then another build.
        unsafe {
            assert_eq!(place(false, RETAIL_BUILD, 0, 0), PLACED_NOT_ASKED);
            assert_eq!(place(true, "00", 0, 0), PLACED_OTHER_BUILD);
        }
        assert_eq!(status_of(PLACED_NOT_ASKED, false), "");
        assert_eq!(status_of(PLACED_NOT_ASKED, true), "on from the next start");
        assert_eq!(status_of(PLACED_YES, true), "active");
        assert_eq!(status_of(PLACED_OTHER_BUILD, true), "not for this game build (1.0.2.1 only)");
    }

    #[test]
    fn it_is_off_by_default() {
        assert!(!DEFAULT_ON);
    }
}
