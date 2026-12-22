//! An entry of a pack whose type none of the title's three tables has,
//! build 1.0.2.1 only: the title's own "no type" for an answer, in place of
//! a read of address 0xe that ends the run.
//!
//! The getter at `0x56ED70` gives the type (a byte) of a pack's entry. It
//! asks three tables in turn. The first two answers are compared with null;
//! the third (the call at `0x56EDA6`) is read unchecked, `mov al, [rax +
//! 0Eh]` at `0x56EDAB`. A pack whose third table is missing or damaged
//! stops the title there, at the same pack in every run.
//!
//! What each reader of the type does with 0xFF, the title's own "none":
//!
//! - `0x258E220` (registers an entry) and `0x258FB20` (lists the entries of
//!   a pack) pass it to the module lookup at `0x55AEC90`, whose first
//!   compare is with 0xFF and whose answer then is null. On null the first
//!   stores 0x0FFFFFFF as the handle and leaves, the second takes the next
//!   entry.
//! - `0x56EC70` and `0x56F130` look for an entry by name and type and
//!   compare it with the type asked for: no match.
//! - `0x28CD5B0` (search by text) has a case of its own for 0xFF, and the
//!   two tables of 256 bytes it is an index into hold it.
//! - `0x3E5BA20` compares it with 0x46 and 0x66.
//!
//! A second reader of the same lookup, `0x28CDE50` (an entry's size, by
//! its name), reads the record's byte +0Fh unchecked too (`0x28CDEBD`): its
//! call (`0x28CDEB8`) gets the same answer. The record of ours has 0 there,
//! and for a record with 0 there the function answers 0, its own "nothing",
//! as it does for the first two tables.
//!
//! Zero would not do: it is the first real type, and the entry would go to
//! that type's module.
//!
//! **The one caller 0xFF would not serve.** Three calls reach `0x258E220`
//! with a pack being opened. The two that walk the entries inside it
//! (`0x1DEF353`, `0x1DEF3CE`) skip a handle of 0x0FFFFFFF or do not look at
//! it. The one that registers the pack itself (`0x1DEEAEA`) makes an array
//! index of whatever comes back and writes there, so "none" would become a
//! write outside the array. For that call the null goes back as it came and
//! the title stops where it did, with the same line in `crashes.log`.
//!
//! `CLANCY_ENTRY_TYPE_GUARD=0` leaves the title's code as it is.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_ENTRY_TYPE_GUARD";

/// `call 0x28CD220`, the third table's lookup, and the getter's end behind
/// it: `mov al, [rax+0Eh]; movzx eax, al`.
const THIRD_CALL: usize = 0x56_EDA6;
const THIRD_CALL_BYTES: [u8; 5] = [0xE8, 0x75, 0xE4, 0x35, 0x02];
const GETTER_END: usize = 0x56_EDAB;
const GETTER_END_BYTES: [u8; 6] = [0x8A, 0x40, 0x0E, 0x0F, 0xB6, 0xC0];
/// `call 0x28CD220` in the size reader, and behind it `cmp byte [rax+0Fh], 0;
/// jne +9; xor eax, eax`.
const SIZE_CALL: usize = 0x28C_DEB8;
const SIZE_CALL_BYTES: [u8; 5] = [0xE8, 0x63, 0xF3, 0xFF, 0xFF];
const SIZE_READ: usize = 0x28C_DEBD;
const SIZE_READ_BYTES: [u8; 8] = [0x80, 0x78, 0x0F, 0x00, 0x75, 0x09, 0x31, 0xC0];
/// The module lookup's start: `cmp ecx, 0FFh; je +0Fh` (to `xor eax, eax; ret`).
const MODULE_OF: usize = 0x55A_EC90;
const MODULE_OF_BYTES: [u8; 8] = [0x81, 0xF9, 0xFF, 0x00, 0x00, 0x00, 0x74, 0x0F];
/// `call 0x258E220` for the pack itself.
const OWN_CALL: usize = 0x1DE_EAEA;
const OWN_CALL_BYTES: [u8; 5] = [0xE8, 0x31, 0xF7, 0x79, 0x00];

/// Where the getter reads the type in the third table's record.
const TYPE_AT: usize = 0x0E;
/// The title's own "no type".
const NO_TYPE: u8 = 0xFF;
/// Where the size reader reads whether the record has a size.
const SIZED_AT: usize = 0x0F;
/// A record that says "no type" (and, at [`SIZED_AT`], no size), for the
/// readers to read.
static NONE: [u8; 16] = {
    let mut record = [0; 16];
    record[TYPE_AT] = NO_TYPE;
    record[SIZED_AT] = 0;
    record
};

/// The lookup and the registration as the title has them.
static THIRD: AtomicUsize = AtomicUsize::new(0);
static REGISTER: AtomicUsize = AtomicUsize::new(0);
/// Entries answered with [`NONE`].
static ANSWERED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// This thread registers a pack itself ([`OWN_CALL`]).
    static OWN: Cell<bool> = const { Cell::new(false) };
}

/// The record the getter reads: the title's, or [`NONE`] when there is none
/// and "none" is an answer the caller can take.
fn answer(found: usize, own: bool) -> usize {
    if found != 0 || own { found } else { NONE.as_ptr() as usize }
}

/// In place of the third table's lookup, `(pack, entry) -> record or null`.
extern "system" fn third_table(pack: usize, entry: u32) -> usize {
    // SAFETY: the function the title's call named, with its two arguments.
    let original: extern "system" fn(usize, u32) -> usize = unsafe { std::mem::transmute(THIRD.load(Ordering::Acquire)) };
    let found = original(pack, entry);
    if found == 0 {
        missing(entry, OWN.get());
    }
    answer(found, OWN.get())
}

#[cold]
fn missing(entry: u32, own: bool) {
    if own {
        tracing::error!(
            "game files: a pack of the game has no type in the pack that holds it (entry {entry}); the game cannot go on from here. A damaged or changed file of the game is the likely cause: check the game's files"
        );
        return;
    }
    let n = ANSWERED.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::warn!(
            "game files: entry {entry} of a pack has no type in any of the game's tables; it is passed over, where the game would have stopped (time {n}). A damaged or changed file of the game is the likely cause: check the game's files ({SWITCH}=0 lets the game stop)"
        );
    }
}

/// In place of the registration of the pack itself, `(handle out, entry)`.
extern "system" fn register_own(out: usize, entry: u32) -> usize {
    // SAFETY: the function the title's call named, with its two arguments.
    let original: extern "system" fn(usize, u32) -> usize = unsafe { std::mem::transmute(REGISTER.load(Ordering::Acquire)) };
    let before = OWN.replace(true);
    let result = original(out, entry);
    OWN.set(before);
    result
}

/// Where the direct call `bytes` at `at` goes.
fn callee(at: usize, bytes: &[u8; 5]) -> usize {
    (at + 5).wrapping_add_signed(i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as isize)
}

/// Places both hooks in the image at `base`, if it is the build they are
/// for and its bytes are the ones read. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if std::env::var_os(SWITCH).is_some() && !clancy_core::switch::on(SWITCH) {
        tracing::info!("entry types: a pack's entry with no type stops the game, as the title has it ({SWITCH}=0)");
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::warn!("entry types: none for this build; a pack's entry with no type stops the game");
        return;
    }
    for (at, bytes) in [(GETTER_END, &GETTER_END_BYTES[..]), (MODULE_OF, &MODULE_OF_BYTES[..]), (SIZE_READ, &SIZE_READ_BYTES[..])] {
        // SAFETY: code of the retail image (its hash), mapped at `base`; read only.
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) };
        if found != bytes {
            tracing::warn!("entry types: the code at title+{at:#x} is {found:02x?}, not the code read; nothing placed");
            return;
        }
    }
    // The pack's own registration first: without it "none" must not be told.
    for (at, bytes, hook, original) in [
        (OWN_CALL, &OWN_CALL_BYTES, register_own as *const () as usize, &REGISTER),
        (THIRD_CALL, &THIRD_CALL_BYTES, third_table as *const () as usize, &THIRD),
        (SIZE_CALL, &SIZE_CALL_BYTES, third_table as *const () as usize, &THIRD),
    ] {
        original.store(callee(base + at, bytes), Ordering::Release);
        // SAFETY: a direct call of the retail image (`call_site` compares its bytes) to a
        // function of the hook's signature, which the hook calls; no title code runs yet.
        if let Err(e) = unsafe { clancy_loader::call_site(base + at, bytes, hook) } {
            tracing::warn!("entry types: the call at title+{at:#x} not changed: {e}; a pack's entry with no type stops the game");
            return;
        }
    }
    tracing::info!("entry types: a pack's entry that no table has a type for is passed over ({SWITCH}=0 leaves it to stop the game)");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that set the originals, one at a time.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_getter_reads_no_type_only_where_the_title_found_none() {
        // SAFETY: the record of ours, read where the getter reads it.
        let read = |record: usize| unsafe { *((record + TYPE_AT) as *const u8) };
        assert_eq!(read(answer(0, false)), NO_TYPE);
        let mut record = [0u8; 16];
        record[TYPE_AT] = 0x2A;
        let found = record.as_ptr() as usize;
        assert_eq!(answer(found, false), found);
        assert_eq!(read(answer(found, true)), 0x2A);
        // The pack itself: the title's null, so that it stops and does not
        // write at the index "none" makes.
        assert_eq!(answer(0, true), 0);
    }

    #[test]
    fn the_calls_name_the_functions_the_notes_say() {
        assert_eq!(callee(THIRD_CALL, &THIRD_CALL_BYTES), 0x28C_D220);
        assert_eq!(callee(OWN_CALL, &OWN_CALL_BYTES), 0x258_E220);
        assert_eq!(THIRD_CALL + 5, GETTER_END);
        assert_eq!(callee(SIZE_CALL, &SIZE_CALL_BYTES), 0x28C_D220);
        assert_eq!(SIZE_CALL + 5, SIZE_READ);
        assert_eq!(SIZE_READ_BYTES[2] as usize, SIZED_AT);
        assert_eq!(NONE[SIZED_AT], 0);
        assert_eq!(GETTER_END_BYTES[2] as usize, TYPE_AT);
    }

    extern "system" fn no_record(_: usize, _: u32) -> usize {
        0
    }

    extern "system" fn registers(out: usize, entry: u32) -> usize {
        // The registration asks for the type on the same thread.
        // SAFETY: the test's own word.
        unsafe { *(out as *mut usize) = third_table(0x1000, entry) };
        7
    }

    #[test]
    fn only_the_packs_own_registration_gets_the_null() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        THIRD.store(no_record as *const () as usize, Ordering::Release);
        REGISTER.store(registers as *const () as usize, Ordering::Release);
        let none = NONE.as_ptr() as usize;
        assert_eq!(third_table(0x1000, 12), none);
        let mut out = usize::MAX;
        assert_eq!(register_own(&raw mut out as usize, 12), 7);
        assert_eq!(out, 0);
        // And back to "none" once it has returned.
        assert_eq!(third_table(0x1000, 12), none);
    }

    /// The title's own getter, on a pack whose three tables hold nothing:
    /// it read address 0xe, and gives "no type" with the hook. Its module
    /// lookup then gives null.
    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_titles_getter_gives_no_type_for_empty_tables() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let base = crate::title_exe::mapped();
        install(RETAIL_BUILD, base);
        assert_eq!(THIRD.load(Ordering::Acquire), base + 0x28C_D220);
        assert_eq!(REGISTER.load(Ordering::Acquire), base + 0x258_E220);
        let nothing = [0u64; 16];
        let mut pack = [0u64; 16];
        // The header (its counts are 0) and the arrays.
        for at in [1, 4, 6, 8] {
            pack[at] = nothing.as_ptr() as u64;
        }
        // SAFETY: the copy's code, which calls no import on this way.
        unsafe {
            let getter: extern "system" fn(*const u64, u32) -> u32 = std::mem::transmute(base + 0x56_ED70);
            assert_eq!(getter(pack.as_ptr(), 12), NO_TYPE as u32);
            let module_of: extern "system" fn(u32) -> usize = std::mem::transmute(base + MODULE_OF);
            assert_eq!(module_of(NO_TYPE as u32), 0);
            // The size reader, on an object whose pack (at +28h) is the
            // same: the name finds no entry (its table's count at +78h is
            // above the name's length) and the three tables none. The name's
            // length is the one import on the way: bound here to ours.
            extern "C" fn length(name: *const u8) -> usize {
                // SAFETY: the test's own text, ended by a zero.
                unsafe { std::ffi::CStr::from_ptr(name.cast()).to_bytes().len() }
            }
            ((base + 0x679_4830) as *mut usize).write(length as *const () as usize);
            let mut object = [0u64; 32];
            object[5..21].copy_from_slice(&pack);
            object[15] = 100;
            let size_of: extern "system" fn(*const u64, *const u8) -> u64 = std::mem::transmute(base + 0x28C_DE50);
            assert_eq!(size_of(object.as_ptr(), b"x\0".as_ptr()), 0);
        }
    }
}
