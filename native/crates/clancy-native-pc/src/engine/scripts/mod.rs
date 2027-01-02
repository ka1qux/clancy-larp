//! Mistakes in the game's own scripts, put right in memory each time the game loads one (`CLANCY_SCRIPT_FIXES`).
//!
//! The game reads a script, unpacks it and links it itself; the last step is one call, and nothing can run the script before that call is back. What
//! stands in for the call puts a few bytes of the script's code in the place of as many others ([`table`]), so nothing is longer or slower after it.
//! A script is only touched where its length is the known one and the whole function around the change has the known hash: one that a mod or an update
//! brought stays as it is, and the log says so.
//!
//! What is put right, each with a switch of its own ([`Group`]):
//!
//! * `CLANCY_SCRIPT_STUNT_JUMPS`: after one mission stunt jumps stayed off when its car was left at the wrong moment.
//! * `CLANCY_SCRIPT_LOST_LINES`: spoken lines that were never heard, and a few that came again without end.
//! * `CLANCY_SCRIPT_MISSION_MIXUPS`: orders in missions that went to another person, car or lift than the one meant.
//! * `CLANCY_SCRIPT_MINIGAME_CONTROLS`: the arcade shooter with two sticks did not aim straight up and down.
//! * `CLANCY_SCRIPT_FULL_PICKS`: a pick by chance never gave the last of its list. (The range ends before its second number already, and the script took
//!   one off that number as well.)
//! * `CLANCY_SCRIPT_STUCK_MOMENTS`: trains that stayed away after one mission, and a partner who was called and did not come.
//! * `CLANCY_SCRIPT_TIME`: waits, prompts and steps that count frames and were made for thirty of them a second ([`time`]).
//!
//! All are on. `CLANCY_SCRIPT_FIXES=0` leaves every script, and the game's code, as they are. (Origin: native/NOTICE.md.)
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};

mod clock;
mod rows;
mod table;
mod time;

use rows::{Group, Row};

/// `call` of what links a script's program, in the function that puts it into the store: the program, and what it is loaded from.
const LINKS: (usize, [u8; 5]) = (0x299_4ACF, [0xE8, 0xEC, 0x46, 0x47, 0x01]);
const LINK: usize = 0x3E0_91C0;
const _: () = assert!(LINKS.0 + 5 + 0x147_46EC == LINK);

/// In a program: the hash of its name (u32), its code, and how many bytes that has (u32).
const NAME: usize = 0x10;
const CODE: usize = 0xE8;
const CODE_LEN: usize = 0xF8;

type Link = extern "system" fn(*mut u8, usize) -> *mut u8;
static ENGINES: AtomicUsize = AtomicUsize::new(0);
/// Which groups are on.
static ON: [AtomicBool; Group::ALL.len()] = [const { AtomicBool::new(false) }; Group::ALL.len()];
/// What came of a row is in the log. (A script is loaded many times.)
static TOLD: [AtomicBool; table::ROWS.len()] = [const { AtomicBool::new(false) }; table::ROWS.len()];

/// In the place of [`LINKS`].
extern "system" fn linked(program: *mut u8, from: usize) -> *mut u8 {
    // SAFETY: the function the call was for (`install`), with its own arguments.
    let link: Link = unsafe { std::mem::transmute(ENGINES.load(Acquire)) };
    let made = link(program, from);
    // SAFETY: the program it has just put together; nobody has it before this is back.
    unsafe { put_right(program, table::ROWS, |row| ON[row.group as usize].load(Relaxed), tell) };
    made
}

fn tell(n: usize, row: &Row, fits: bool) {
    if TOLD[n].swap(true, Relaxed) {
        return;
    }
    let (script, at, switch) = (row.script, row.function.0, row.group.switch());
    if fits {
        tracing::info!("the game's scripts: {script:#010x}, the function at {at:#x} put right ({switch})");
    } else {
        tracing::warn!("the game's scripts: {script:#010x} is another version, a mod's perhaps: its function at {at:#x} stays as it is ({switch})");
    }
}

/// Changes the script `program` by those of `rows` that are `on`.
///
/// # Safety
/// `program` is a whole program nobody else uses yet.
unsafe fn put_right(program: *mut u8, rows: &[Row], on: impl Fn(&Row) -> bool, told: impl FnMut(usize, &Row, bool)) {
    // SAFETY: by contract; its code is one piece, for the interpreter goes on and jumps by adding to an address.
    unsafe {
        let script = program.add(NAME).cast::<u32>().read();
        let of = rows::of(rows, script);
        let code = program.add(CODE).cast::<*mut u8>().read();
        if of.is_empty() || code.is_null() {
            return;
        }
        let len = program.add(CODE_LEN).cast::<u32>().read() as usize;
        rows::apply(&rows[of.clone()], of.start, std::slice::from_raw_parts_mut(code, len), on, told);
    }
}

/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: in the mapped program.
    if unsafe { ((base + LINKS.0) as *const [u8; 5]).read() } != LINKS.1 {
        return Err(format!("other code at +{:#x}", LINKS.0));
    }
    if ON[Group::Time as usize].load(Relaxed) {
        // (First: until a script with such an instruction is loaded, what it puts in does nothing.)
        // SAFETY: by contract.
        if let Err(why) = unsafe { time::install(base, table::SLOTS) } {
            ON[Group::Time as usize].store(false, Relaxed);
            tracing::warn!("the game's scripts: their waits go by frames, as the game has them: {why}");
        }
    }
    ENGINES.store(base + LINK, Release);
    // SAFETY: by contract; the bytes are compared, and ours has the signature of what is called there.
    unsafe { clancy_native_loader::call_site(base + LINKS.0, &LINKS.1, linked as *const () as usize) }.map_err(|e| e.to_string())
}

/// Puts it in the game of build `blake3_hex` at `base`, unless the switches have turned it off. Call before the game runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    let all = super::stays_on("CLANCY_SCRIPT_FIXES");
    for group in Group::ALL {
        ON[group as usize].store(all && super::stays_on(group.switch()), Relaxed);
    }
    if Group::ALL.iter().all(|&group| !ON[group as usize].load(Relaxed)) {
        tracing::info!("the game's scripts: all as the game has them (CLANCY_SCRIPT_FIXES)");
        return;
    }
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) {
        return;
    }
    // SAFETY: this build's program, mapped at `base`, of which nothing runs yet.
    match unsafe { place(base) } {
        Ok(()) => {
            let left: Vec<_> = Group::ALL.into_iter().filter(|&group| !ON[group as usize].load(Relaxed)).map(Group::switch).collect();
            tracing::info!("hook: known mistakes of the game's scripts are put right as they are loaded (CLANCY_SCRIPT_FIXES); left out: {left:?}");
        }
        Err(why) => tracing::warn!("the game's scripts: left as the game has them: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_known_by_its_name_and_changed_in_its_code() {
        let original: Vec<u8> = (0..0x200usize).map(|i| (i * 7 + i / 256) as u8).collect();
        let digest: &'static str = blake3::hash(&original[0x40..0x80]).to_hex().to_string().leak();
        let from: &'static [u8] = original[0x50..0x52].to_vec().leak();
        let edits: &'static [rows::Edit] = vec![rows::Edit { at: 0x50, from, to: &[0xA1, 0xA2], slot: None }].leak();
        let row = Row { group: Group::FullPicks, script: 0x1234_5678, code_len: 0x200, function: (0x40, 0x40), digest, edits };
        let run = |name: u32, code: &mut [u8], on: bool| {
            let mut program = [0u64; 0x28];
            program[NAME / 8] = name.into();
            program[CODE / 8] = code.as_mut_ptr() as u64;
            // (What lies behind the count is not its.)
            program[CODE_LEN / 8] = 0xFFFF_FFFF_0000_0000 | code.len() as u64;
            let mut told = Vec::new();
            // SAFETY: a program of this test's own.
            unsafe { put_right(program.as_mut_ptr().cast(), std::slice::from_ref(&row), |_| on, |n, _, fits| told.push((n, fits))) };
            told
        };
        let mut code = original.clone();
        assert_eq!(run(0x1234_5679, &mut code, true), []);
        assert_eq!(run(0x1234_5678, &mut code, false), []);
        assert!(code == original);
        assert_eq!(run(0x1234_5678, &mut code, true), [(0, true)]);
        assert_eq!(code[0x4F..0x53], [original[0x4F], 0xA1, 0xA2, original[0x52]]);
        assert_eq!(run(0x1234_5678, &mut code, true), [(0, false)], "never twice");
    }

    /// With the player's own copy at `CLANCY_GAME_DIR`; skipped without. It is only read.
    #[test]
    fn the_places_are_the_games() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        let there = |at, len| super::super::title_code::in_file(&file, at, len).expect("in the file");
        assert_eq!(there(LINKS.0, 5), LINKS.1);
        for (at, bytes) in time::PLACES {
            assert_eq!(there(*at, bytes.len()), *bytes, "{at:#x}");
        }
    }

    /// What every change turns into what, by the game's own interpreter. With the player's own copy at `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn what_is_put_in_are_instructions_of_the_games() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        let base = super::super::title_exe::laid_out(&file);
        // SAFETY: the interpreter's table, in the program laid out.
        let does = |code: u16| unsafe { ((base + time::TABLE) as *const usize).add(code.into()).read() } - base;
        // mov rax, [r13]; dec dword [rax-8]
        let dec = super::super::title_code::in_file(&file, does(rows::code(&[0x25, 0xE3])), 7).unwrap();
        assert_eq!(dec, [0x49, 0x8B, 0x45, 0x00, 0xFF, 0x48, 0xF8]);
        for row in table::ROWS {
            for edit in row.edits {
                let (from, to) = (rows::code(edit.from), rows::code(edit.to));
                assert!(usize::from(from.max(to)) < time::CODES, "{:#x} {:#x}", row.script, edit.at);
                match row.group {
                    // (One less, and nothing in its place; or the list's end itself one higher: 33 to 41 put -1 to 7 there.)
                    Group::FullPicks => assert!((from, to) == (265, 0) || (33..41).contains(&from) && to == from + 1, "{from} {to}"),
                    // (A number of one byte, and one of four, as the game itself has them.)
                    Group::Time if edit.to.len() == 3 => assert_eq!((does(from), to), (time::NUMBER_OF_3, time::SPARE[0].0)),
                    Group::Time => assert_eq!((does(from), to), (time::NUMBER_OF_6, time::SPARE[1].0)),
                    _ => {}
                }
            }
        }
    }
}
