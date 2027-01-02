//! How much of a buffer the engine has written when it unlocks it.
//!
//! The engine has large buffers that it fills from the first byte on every frame, as far as it has something to put there, and it unlocks them without
//! a word about how far that was. All of such a buffer was copied for the card then: on a drive 12 of the 24 MiB of all copies in a frame, of which
//! the engine had written less than one. The functions here fill theirs in one go (a copy of so many entries, or a loop over them), and how many
//! entries it was still stands where they had it from at the unlock. What lies behind is as it was at the unlock before, or as it was when the buffer
//! was made, and that the card has.
//!
//! `CLANCY_NATIVE_WRITTEN_PARTS=0`: all of them is copied, as of any other buffer. `=check`: looks at each whether the card has all of it afterwards
//! (slow; the `buffers:` line says what came of it).
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use crate::title::get;

/// How many entries there are.
enum Many {
    /// In the title's data, 32 bits.
    At(usize),
    /// The lesser of two of 16 bits there.
    LesserAt(usize, usize),
    /// What the caller has in rbx at the unlock.
    InRbx,
    /// So far behind what the caller has in rsi, 32 bits.
    BehindRsi(usize),
}
use Many::{At, BehindRsi, InRbx, LesserAt};

/// Behind the call of the unlock; how many entries; bytes of one.
const FILLERS: [(usize, Many, u32); 7] = [
    // Instances for rays, by the function that makes ready what a structure is built from: it leaves out those the rays are not to meet.
    (0x7_58E8, InRbx, 0x40),
    // The pass that collects the instances for rays: three of its buffers.
    (0x16F_0544, LesserAt(0x840_643C, 0x840_6478), 0x44),
    (0x16F_0668, At(0x840_644C), 0x30),
    (0x16F_1E59, At(0x840_C804), 0xB0),
    (0xB5_C87A, At(0x983_C150), 0x40),
    (0x27B_0487, At(0x78A_99B0), 0x200),
    // Which lights reach each cell of the view: a number for each, one behind the other, and how many is put into the grid (rsi) right before this call.
    (LIGHTS, BehindRsi(0x24), 4),
];
const LIGHTS: usize = 0xA0_5D85;
/// The code before it, which puts the count there and unlocks the texture and the list.
const LIGHTS_LONG: usize = 22;
const LIGHTS_IS: &str = "de08fc6b94513360266b7c198a41f159ede385114378a71f21eaf638f66ab397";

/// Whether the list of lights is copied as far as it was written (`CLANCY_NATIVE_WRITTEN_LIGHTS=0`: all of it), which it is only behind the code known.
///
/// # Safety
/// The title's program lies at `base`.
unsafe fn lights_known(base: usize) -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    *KNOWN.get_or_init(|| {
        // SAFETY: the caller's.
        let known = || are_the_lights(unsafe { std::slice::from_raw_parts((base + LIGHTS - LIGHTS_LONG) as *const u8, LIGHTS_LONG) });
        super::stays_on("CLANCY_NATIVE_WRITTEN_LIGHTS") && known()
    })
}

fn are_the_lights(code: &[u8]) -> bool {
    blake3::hash(code).to_hex().as_str() == LIGHTS_IS
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    Whole,
    Parts,
    Checked,
}

fn way() -> Way {
    static WAY: OnceLock<Way> = OnceLock::new();
    *WAY.get_or_init(|| way_of(std::env::var("CLANCY_NATIVE_WRITTEN_PARTS").ok().as_deref()))
}

fn way_of(value: Option<&str>) -> Way {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off") => Way::Whole,
        Some("check") => Way::Checked,
        _ => Way::Parts,
    }
}

/// The bytes from the first on that the engine has written, by where it called the unlock from (`back`, an address in the title that begins at `base`)
/// and what it had in rbx and rsi there. `None`: not known.
///
/// # Safety
/// The title's program lies at `base`, and the two are what its code had in them where it called.
pub(super) unsafe fn bytes(base: usize, back: usize, had: [usize; 2]) -> Option<u64> {
    if way() == Way::Whole {
        return None;
    }
    let (at, many, each) = FILLERS.iter().find(|f| f.0 == back.wrapping_sub(base))?;
    // SAFETY: the caller's.
    if *at == LIGHTS && !unsafe { lights_known(base) } {
        return None;
    }
    // SAFETY: the caller's.
    Some(unsafe { of(base, many, *each, had) })
}

/// # Safety
/// As [`bytes`].
unsafe fn of(base: usize, many: &Many, each: u32, [rbx, rsi]: [usize; 2]) -> u64 {
    // SAFETY: the caller's: data of the title's, or an object it has just written to.
    let many = unsafe {
        match *many {
            At(rva) => get::<u32>(base + rva),
            LesserAt(a, b) => u32::from(get::<u16>(base + a).min(get::<u16>(base + b))),
            InRbx => rbx as u32,
            BehindRsi(at) => get::<u32>(rsi + at),
        }
    };
    // (The engine reckons with 32 bits. More than the buffer has is the caller's to leave.)
    u64::from(many) * u64::from(each)
}

/// What was left out, and what [`Way::Checked`] saw.
#[derive(Default)]
pub(super) struct Left {
    unlocks: AtomicU64,
    bytes: AtomicU64,
    /// By address: what the card has there, if no more than what is copied came to it.
    has: Mutex<HashMap<u64, Vec<u8>>>,
    looked: AtomicU64,
    wrong: AtomicU64,
}

impl Left {
    /// `written` of the `len` bytes at `address` were copied, from `from`.
    ///
    /// # Safety
    /// `from` is readable for `len` bytes.
    pub(super) unsafe fn out(&self, address: u64, from: usize, written: u64, len: u64) {
        self.unlocks.fetch_add(1, Relaxed);
        self.bytes.fetch_add(len - written, Relaxed);
        if way() == Way::Checked {
            // SAFETY: the caller's.
            self.look(address, unsafe { std::slice::from_raw_parts(from as *const u8, len as usize) }, written as usize);
        }
    }

    fn look(&self, address: u64, now: &[u8], written: usize) {
        let mut all = self.has.lock().unwrap_or_else(|e| e.into_inner());
        let Some(has) = all.get_mut(&address).filter(|h| h.len() == now.len()) else {
            all.insert(address, now.to_vec());
            return;
        };
        self.looked.fetch_add(1, Relaxed);
        has[..written].copy_from_slice(&now[..written]);
        if has[..] != *now {
            let at = has.iter().zip(now).position(|(a, b)| a != b).unwrap_or_default();
            if self.wrong.fetch_add(1, Relaxed) < 20 {
                tracing::error!("PC renderer: a buffer of {} bytes at {address:#x} has changed at {at:#x}, behind the {written:#x} the engine was to have written", now.len());
            }
            has.copy_from_slice(now);
        }
    }

    /// A buffer is made at `address`: the card has all of it.
    pub(super) fn made(&self, address: u64) {
        if way() == Way::Checked {
            self.has.lock().unwrap_or_else(|e| e.into_inner()).remove(&address);
        }
    }

    pub(super) fn line(&self) -> String {
        let [unlocks, bytes, looked, wrong] = [&self.unlocks, &self.bytes, &self.looked, &self.wrong].map(|v| v.load(Relaxed));
        let checked = if way() == Way::Checked { format!(", {looked} looked at: {wrong} had changed behind it") } else { String::new() };
        format!("; {unlocks} copied as far as the engine wrote ({} MiB left out{checked})", bytes >> 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_far_it_is_is_told_by_where_the_unlock_was_called() {
        // (A title of the test's: only its data, at the places above.)
        let base = 0x10_0000usize;
        for (back, rbx, want) in [(0x7_58E8, 3, Some(0xC0)), (0x7_58E8, 0, Some(0)), (0x7_58E8, 7 << 32 | 2, Some(0x80)), (0x7_58E9, 3, None), (0x4E8_ABE0, 3, None)] {
            // SAFETY: none of these reads the title.
            assert_eq!(unsafe { bytes(base, base + back, [rbx, 0]) }, want, "{back:#x}");
        }
        // SAFETY: as above.
        assert_eq!(unsafe { bytes(base, 0x5000, [3, 0]) }, None);
        // The list of lights: the grid says it.
        let (_, lights, each) = FILLERS.iter().find(|f| f.0 == LIGHTS).unwrap();
        let mut grid = [0u32; 18];
        for (many, want) in [(0, 0), (1, 4), (7001, 28004), (u32::MAX, 4 * u64::from(u32::MAX))] {
            grid[0x24 / 4] = many;
            // SAFETY: a grid of the test's.
            assert_eq!(unsafe { of(base, lights, *each, [3, grid.as_ptr() as usize]) }, want);
        }
    }

    /// (Needs the game's program, `CLANCY_GAME_DIR`.)
    #[test]
    fn the_grid_has_its_count_when_the_list_of_lights_is_unlocked() {
        use crate::engine::title_code::{in_file, player_copy};
        let Some(file) = player_copy() else { return };
        let mut code = in_file(&file, LIGHTS - LIGHTS_LONG, LIGHTS_LONG).expect("the place").to_vec();
        assert!(are_the_lights(&code));
        code[3] ^= 1;
        assert!(!are_the_lights(&code));
    }

    #[test]
    fn a_change_behind_what_was_written_is_seen() {
        let left = Left::default();
        let seen = || (left.looked.load(Relaxed), left.wrong.load(Relaxed));
        let mut now = [1u8; 64];
        left.look(0x1000, &now, 16);
        assert_eq!(seen(), (0, 0), "all of it was copied when it was made");
        now[..16].fill(2);
        left.look(0x1000, &now, 16);
        assert_eq!(seen(), (1, 0));
        now[20] = 3;
        left.look(0x1000, &now, 16);
        assert_eq!(seen(), (2, 1));
        left.look(0x1000, &now, 0);
        assert_eq!(seen(), (3, 1), "told once");
        left.look(0x1000, &now[..32], 0);
        assert_eq!(seen(), (3, 1), "another buffer there");
    }

    #[test]
    fn one_word_turns_it_off() {
        assert_eq!([None, Some(""), Some("1"), Some("0"), Some(" Off "), Some("check")].map(way_of), [Way::Parts, Way::Parts, Way::Parts, Way::Whole, Way::Whole, Way::Checked]);
    }
}
