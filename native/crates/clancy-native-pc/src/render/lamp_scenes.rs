//! For people: which structures the lamps' records name (`CLANCY_NATIVE_LIGHT_SCENES_LOG=1`; `docs/PC_RENDER.md`, "Structures for rays").
//!
//! The programs that send the lamps' shadow rays take the structure from the heap slot a lamp's record names, or from the pass's own table where
//! that is 0. This reads the same field of the same records at one of their dispatches in so many, and says what was found whenever that is new.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU32;

use super::*;
use crate::render::records;

/// The programs that do so.
const TRACES: [u64; 5] = [0x96cc_b14e_f981_fd85, 0x07c9_3bfb_77fe_cebb, 0xdbdb_f362_9872_7135, 0x0e64_f14f_ae06_0d04, 0x002e_93a6_cc2a_a355];
/// The entry with the lamps' records in the table at slot 0, the bytes of a record, where the structure's number is and which bits of that.
const LAMPS: u32 = 27;
const LAMP: u64 = 512;
const NAMES: u64 = 0x60;
const NUMBER: u32 = 0xff_ffff;

/// Dispatches between two that are looked at, lamps looked at, and lines written at the most.
const EVERY: u32 = 64;
const MOST: u64 = 4096;
const LINES: u32 = 40;

pub(super) fn looks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("CLANCY_NATIVE_LIGHT_SCENES_LOG").is_ok_and(|v| !matches!(v.trim(), "" | "0" | "off" | "false" | "no")))
}

/// What a row of lamps' records says: how many there are, how many name slot 0, and which others, each with how many lamps.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub(super) struct Named {
    pub(super) lamps: u64,
    pub(super) fixed: u64,
    pub(super) slots: BTreeMap<u32, u64>,
}

pub(super) fn named(words: impl Iterator<Item = u32>) -> Named {
    let mut all = Named::default();
    for word in words {
        all.lamps += 1;
        match word & NUMBER {
            0 => all.fixed += 1,
            slot => *all.slots.entry(slot).or_default() += 1,
        }
    }
    all
}

/// What was seen so far, over all recorders.
static SEEN: AtomicU32 = AtomicU32::new(0);
static SAID: Mutex<(u32, String)> = Mutex::new((0, String::new()));

impl Recorder {
    /// A dispatch is about to be recorded; its tables are in place.
    ///
    /// # Safety
    /// As [`Recorder::begin`].
    pub(super) unsafe fn look_at_lamps(&mut self) {
        let Some(hash) = self.hashes()[0].filter(|h| TRACES.contains(h)) else { return };
        let n = SEEN.fetch_add(1, Relaxed);
        if n % EVERY != 0 {
            return;
        }
        // SAFETY: the caller's.
        let (what, state) = unsafe { self.lamps_text() };
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        // (Lamps come and go: a line for each change in what the slots are, not in how many name them.)
        if said.0 >= LINES || said.1 == state {
            return;
        }
        said.0 += 1;
        said.1 = state;
        tracing::info!("PC renderer: lamps' rays ({hash:016x}, dispatch {} of its kind): {what}; slots with a structure: {}", n + 1, self.r.views.scenes_text());
    }

    /// For people, and the same without the numbers of lamps.
    ///
    /// # Safety
    /// As [`Recorder::begin`].
    pub(super) unsafe fn lamps_text(&mut self) -> (String, String) {
        let same = |text: &str| (text.to_owned(), text.to_owned());
        // SAFETY: the caller's; records of the engine's heap.
        unsafe {
            let Some(i) = Pipe::Compute.roots(self.ctx).and_then(|roots| roots.table_at(0)) else { return same("no table with lamps") };
            let record = self.cell(1, i, LAMPS).record;
            let Some((address, bytes)) = (record != 0).then(|| self.r.views.raw_bytes(record)).flatten() else { return same("no view of lamps") };
            let count = (bytes / LAMP).min(MOST);
            let mut unread = 0;
            let words: Vec<u32> = (0..count)
                .filter_map(|k| {
                    let mut word = 0u32;
                    let there = self.r.space.read(address + LAMP * k + NAMES, (&raw mut word).cast(), 4);
                    unread += u64::from(!there);
                    there.then_some(word)
                })
                .collect();
            let found = named(words.into_iter());
            let slots: Vec<(u32, u64, String)> = found.slots.iter().take(16).map(|(&slot, &lamps)| (slot, lamps, self.slot_text(slot))).collect();
            let whole: Vec<String> = slots.iter().map(|(slot, lamps, is)| format!("{lamps} name {slot}: {is}")).collect();
            let state: Vec<String> = slots.iter().map(|(slot, _, is)| format!("{slot}: {is}")).collect();
            let what = format!(
                "{} records at {address:#x} ({unread} could not be read), {} of them with slot 0 (the pass's own structure, or an empty record), {} with one of {} other slots [{}]",
                count,
                found.fixed,
                found.lamps - found.fixed,
                found.slots.len(),
                whole.join("; ")
            );
            (what, format!("{} {}", unread != 0, state.join("; ")))
        }
    }

    /// # Safety
    /// As [`Recorder::begin`].
    unsafe fn slot_text(&self, slot: u32) -> String {
        if slot >= TITLE {
            return "past the title's slots".into();
        }
        // SAFETY: a record of the engine's heap, whose first one a variable of its own has.
        let words = unsafe { get::<Words>((get::<u64>(self.r.engine.views) + 32 * u64::from(slot)) as usize) };
        let Some(address) = records::structure_of(&words) else { return "its record is of no structure".into() };
        let built = match self.r.rays.at(address) {
            None => "not known",
            Some((_, None)) => "known, never built",
            Some((_, Some(b))) if b.top => "known, built",
            Some(_) => "known, but one of triangles",
        };
        let shows = match self.r.views.scene_in(slot) {
            None | Some((_, 0)) => "shows no structure: its rays miss",
            Some((a, shown)) if a == shown => "shows it",
            Some(_) => "shows the empty one: its rays miss",
        };
        format!("a structure at {address:#x}, {built}; the slot {shows}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lamps_record_names_its_structure_in_the_lower_bits() {
        let words = [0, 0xff00_0000, 77, 0x0100_004d, 0x7fff_ffff, 5];
        let found = named(words.into_iter());
        assert_eq!((found.lamps, found.fixed), (6, 2));
        assert_eq!(found.slots.into_iter().collect::<Vec<_>>(), [(5, 1), (77, 2), (0xff_ffff, 1)]);
    }
}
