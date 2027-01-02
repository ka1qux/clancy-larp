//! What a row of [`super::table`] is, and what it does to a script's code.
use std::ops::Range;

use super::clock::Rule;

/// What belongs together, with one switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    StuntJumps,
    LostLines,
    MissionMixups,
    MinigameControls,
    FullPicks,
    StuckMoments,
    Time,
}

impl Group {
    pub(super) const ALL: [Group; 7] =
        [Group::StuntJumps, Group::LostLines, Group::MissionMixups, Group::MinigameControls, Group::FullPicks, Group::StuckMoments, Group::Time];

    pub(super) const fn switch(self) -> &'static str {
        match self {
            Group::StuntJumps => "CLANCY_SCRIPT_STUNT_JUMPS",
            Group::LostLines => "CLANCY_SCRIPT_LOST_LINES",
            Group::MissionMixups => "CLANCY_SCRIPT_MISSION_MIXUPS",
            Group::MinigameControls => "CLANCY_SCRIPT_MINIGAME_CONTROLS",
            Group::FullPicks => "CLANCY_SCRIPT_FULL_PICKS",
            Group::StuckMoments => "CLANCY_SCRIPT_STUCK_MOMENTS",
            Group::Time => "CLANCY_SCRIPT_TIME",
        }
    }
}

/// Bytes in the place of as many others.
pub(super) struct Edit {
    pub(super) at: usize,
    pub(super) from: &'static [u8],
    pub(super) to: &'static [u8],
    /// Which of the numbers that follow the length of a frame the new instruction reads.
    pub(super) slot: Option<u8>,
}

/// What changes in one function of one script.
pub(super) struct Row {
    pub(super) group: Group,
    /// The hash of the script's name.
    pub(super) script: u32,
    pub(super) code_len: usize,
    /// Where the function begins, and its bytes.
    pub(super) function: (usize, usize),
    /// BLAKE3 of the whole function, as the game has it.
    pub(super) digest: &'static str,
    pub(super) edits: &'static [Edit],
}

/// A number that follows the length of a frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Slot {
    pub(super) number: u8,
    pub(super) rule: Rule,
    /// What the script has at thirty frames a second.
    pub(super) constant: f32,
}

/// Which instruction begins with these bytes: the interpreter multiplies the first two before it looks into its table.
#[cfg(test)]
pub(super) fn code(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]]).wrapping_mul(0x3315)
}

/// Where the rows of `script` are in `rows`, which are sorted by script.
pub(super) fn of(rows: &[Row], script: u32) -> Range<usize> {
    rows.partition_point(|row| row.script < script)..rows.partition_point(|row| row.script <= script)
}

impl Row {
    /// Whether `code` is that of the script the row was made for.
    fn fits(&self, code: &[u8]) -> bool {
        let (at, len) = self.function;
        code.len() == self.code_len
            && code.get(at..at + len).is_some_and(|function| blake3::hash(function).to_hex().as_str() == self.digest)
            && self.edits.iter().all(|edit| code.get(edit.at..edit.at + edit.from.len()) == Some(edit.from))
    }
}

/// Writes those of `rows` that are `on`, all of one script and the first of them number `first`, into its `code`. Each is compared with the code as the
/// game loaded it before the first is written, for two can be of one function; one that does not fit writes nothing.
pub(super) fn apply(rows: &[Row], first: usize, code: &mut [u8], on: impl Fn(&Row) -> bool, mut told: impl FnMut(usize, &Row, bool)) {
    let found: Vec<_> = rows.iter().enumerate().filter(|(_, row)| on(row)).map(|(n, row)| (n, row, row.fits(code))).collect();
    for (n, row, fits) in found {
        if fits {
            for edit in row.edits {
                code[edit.at..edit.at + edit.to.len()].copy_from_slice(edit.to);
                if let Some(slot) = edit.slot {
                    super::time::read_from_now_on(slot);
                }
            }
        }
        told(first + n, row, fits);
    }
}

#[cfg(test)]
mod tests {
    use super::super::table::{ROWS, SLOTS};
    use super::*;

    #[test]
    fn every_row_is_whole_and_none_meets_another() {
        assert!(ROWS.is_sorted_by_key(|row| row.script));
        let count = |group| ROWS.iter().filter(|row| row.group == group).count();
        assert_eq!(Group::ALL.map(count), [1, 18, 18, 2, 31, 2, 42]);
        let mut all = Vec::new();
        for row in ROWS {
            let (start, end) = (row.function.0, row.function.0 + row.function.1);
            assert!(end <= row.code_len && !row.edits.is_empty() && row.digest.len() == 64, "{:#x}", row.script);
            for edit in row.edits {
                assert!(edit.from.len() == edit.to.len() && edit.from != edit.to, "{:#x} {:#x}", row.script, edit.at);
                assert!(edit.at >= start && edit.at + edit.to.len() <= end, "{:#x} {:#x}", row.script, edit.at);
                assert_eq!(edit.slot.is_some(), row.group == Group::Time);
                all.push((row.script, edit.at, edit.at + edit.to.len()));
            }
        }
        all.sort_unstable();
        assert!(all.windows(2).all(|two| two[0].0 != two[1].0 || two[0].2 <= two[1].1));
    }

    #[test]
    fn every_number_is_read_and_has_one_byte_of_its_own() {
        // (The game mixes the byte by its place alone, so one number looks the same everywhere.)
        let mut pairs: Vec<_> = ROWS.iter().flat_map(|row| row.edits).filter_map(|edit| Some((edit.slot?, edit.to[2]))).collect();
        pairs.sort_unstable();
        pairs.dedup();
        assert!(pairs.iter().map(|pair| pair.0).eq(SLOTS.iter().map(|slot| slot.number)));
        let mut bytes: Vec<_> = pairs.iter().map(|pair| pair.1).collect();
        bytes.sort_unstable();
        bytes.dedup();
        assert_eq!(bytes.len(), pairs.len());
        assert!(SLOTS.iter().all(|slot| slot.rule.admits(slot.constant)));
    }

    const ORIGINAL: [u8; 0x100] = {
        let mut code = [0; 0x100];
        let mut i = 0;
        while i < code.len() {
            code[i] = (i * 7) as u8;
            i += 1;
        }
        code
    };

    fn row(group: Group, at: usize, to: &'static [u8]) -> Row {
        let digest = blake3::hash(&ORIGINAL[0x40..0xC0]).to_hex().to_string().leak();
        let edits = vec![Edit { at, from: &ORIGINAL[at..at + to.len()], to, slot: None }].leak();
        Row { group, script: 1, code_len: 0x100, function: (0x40, 0x80), digest, edits }
    }

    fn run(rows: &[Row], code: &mut [u8], on: impl Fn(&Row) -> bool) -> Vec<(usize, bool)> {
        let mut told = Vec::new();
        apply(rows, 5, code, on, |n, _, fits| told.push((n, fits)));
        told
    }

    #[test]
    fn two_of_one_function_do_not_get_in_each_others_way() {
        let rows = [row(Group::FullPicks, 0x50, &[0xA1, 0xA2]), row(Group::LostLines, 0x52, &[0xB1])];
        let mut code = ORIGINAL;
        assert_eq!(run(&rows, &mut code, |_| true), [(5, true), (6, true)]);
        assert_eq!(code[0x50..0x54], [0xA1, 0xA2, 0xB1, ORIGINAL[0x53]]);
        let mut code = ORIGINAL;
        assert_eq!(run(&rows, &mut code, |row| row.group == Group::LostLines), [(6, true)]);
        assert_eq!(code[0x50..0x54], [ORIGINAL[0x50], ORIGINAL[0x51], 0xB1, ORIGINAL[0x53]]);
    }

    #[test]
    fn another_version_of_a_script_stays_as_it_is() {
        let rows = [row(Group::FullPicks, 0x50, &[0xA1, 0xA2])];
        let mut elsewhere_in_the_function = ORIGINAL.to_vec();
        elsewhere_in_the_function[0xBF] ^= 1;
        let longer = [&ORIGINAL[..], &[0]].concat();
        for other in [elsewhere_in_the_function, longer, ORIGINAL[..0x80].to_vec(), Vec::new()] {
            let mut code = other.clone();
            assert_eq!(run(&rows, &mut code, |_| true), [(5, false)]);
            assert!(code == other);
        }
    }

    #[test]
    fn the_rows_of_a_script_are_found() {
        let first = ROWS[0].script;
        assert_eq!(of(ROWS, first).start, 0);
        assert!(of(ROWS, 0).is_empty() && of(ROWS, u32::MAX).is_empty());
        for row in ROWS {
            assert!(ROWS[of(ROWS, row.script)].iter().all(|other| other.script == row.script));
        }
        assert_eq!(of(ROWS, 0x359b_4f78).len(), ROWS.iter().filter(|row| row.script == 0x359b_4f78).count());
    }
}
