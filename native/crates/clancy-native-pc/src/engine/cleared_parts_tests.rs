//! The loader's guards `cleared` and `list` ([`clancy_native_loader::enable_title_faults`]) with the title's own functions, whole, from the player's copy
//! (`CLANCY_GAME_DIR`; skipped without): they really read through nothing and really go on, through the handler the game runs with.
use crate::title::BUILD;

/// The object with the 36 parts: where they are, and a number for each that says what its place is for (12h: nothing).
const PARTS: usize = 0x508;
const KINDS: usize = 0x360;
const SIZE: usize = 0x900;

/// What the calls below leave of an object with the part `part` in every place.
fn object(part: u64) -> Box<[u64; SIZE / 8]> {
    let mut object = Box::new([0u64; SIZE / 8]);
    object[PARTS / 8..PARTS / 8 + 36].fill(part);
    object
}

#[test]
fn what_is_not_there_is_passed_over_by_the_titles_own_code() {
    let Some(file) = super::title_code::player_copy() else { return };
    if !super::title_exe::alone() {
        return;
    }
    let base = super::title_exe::laid_out(&file);
    clancy_native_loader::taken_for_own_program();
    clancy_native_loader::report_crashes();
    assert!(clancy_native_loader::enable_title_faults(BUILD, base, "").0);
    let said = |name: &str, at: usize, times: u32| {
        let all = clancy_native_loader::title_fault_notice().expect("something to say");
        assert!(all.contains(&format!("({name}, title+{at:#x}, {times} times)")), "{at:#x} {times}: {all}");
    };
    let none = [0u64; 0x60];
    let none = none.as_ptr() as u64;

    // Whether all are done: they are, with 36 that have been cleared.
    // SAFETY (here and below): the title's functions with objects of this test's own, as large as what they read.
    let done: extern "system" fn(*const u64) -> u8 = unsafe { std::mem::transmute(base + 0x4E5_97A0) };
    assert_eq!((done(object(0).as_ptr()), done(object(none).as_ptr())), (1, 1));
    said("cleared", 0x4E5_984B, 36);

    // One is updated: the function that does it comes back.
    let update: extern "system" fn(u64, usize) = unsafe { std::mem::transmute(base + 0x4E5_9BC0) };
    update(none, 0);
    said("cleared", 0x4E5_9BCA, 1);

    // One is taken out: its place is empty and is for nothing.
    let mut whole = object(none);
    let out: extern "system" fn(*mut u64, i32, u8) = unsafe { std::mem::transmute(base + 0x7_ACD0) };
    out(whole.as_mut_ptr(), 5, 1);
    assert_eq!((whole[PARTS / 8 + 4], whole[PARTS / 8 + 5], whole[PARTS / 8 + 6]), (none, 0, none));
    assert_eq!(whole[KINDS / 8 + 2] >> 32, 0x12);
    said("cleared", 0x7_ACF6, 1);

    // Commands: with a number, with a whole one, with many of each, and with data. Nothing of the object changes.
    let command: extern "system" fn(*mut u64, *const u32) = unsafe { std::mem::transmute(base + 0x4EE_E490) };
    for (kind, slot, how, at) in [
        (4, 3, 0, 0x4EE_E4EC),
        (3, 3, 0, 0x4EE_E543),
        (5, 1, 1, 0x4EE_E65A),
        (5, 1, 0, 0x4EE_E682),
        (6, 2, 0, 0x4EE_E6ED),
    ] {
        let mut words = [0u32; 32];
        words[0] = kind << 3;
        words[slot] = 7;
        if kind == 5 {
            // (The place, how many, and a bit for each that says it is no whole number.)
            (words[1], words[2]) = (7 | 2 << 8, how);
        }
        let mut whole = object(none);
        command(whole.as_mut_ptr(), words.as_ptr());
        assert_eq!(whole, object(none), "{at:#x}");
        said("cleared", at, 1);
    }

    // A list gets three entries: with storage they are in it, without it stays as long as it was. The same by way of a filter that lets all pass.
    extern "system" fn passes() -> u8 {
        1
    }
    let filter = [passes as *const () as usize; 8];
    let filter = [filter.as_ptr() as usize];
    let add: extern "system" fn(*const u64) -> u8 = unsafe { std::mem::transmute(base + 0x4DB_9A80) };
    let entries: [u8; 36] = std::array::from_fn(|i| i as u8);
    for (filter, at) in [(0, 0x4DB_9AD6), (filter.as_ptr() as u64, 0x4DB_9B52)] {
        for there in [true, false] {
            let mut storage = [0u32; 64];
            let mut list = [0u64; 8];
            list[0] = if there { storage.as_mut_ptr() as u64 } else { 0 };
            list[6] = 2;
            let owner = [0, list.as_mut_ptr() as u64, filter, 0, 0, 0, 3, entries.as_ptr() as u64];
            add(owner.as_ptr());
            // SAFETY: the list and its storage above.
            let (count, first) = unsafe { (list.as_ptr().add(6).read_volatile(), storage.as_ptr().add(2 * 3).read_volatile()) };
            assert_eq!((count, first != 0), if there { (5, true) } else { (2, false) }, "{at:#x}");
        }
        said("list", at, 3);
    }
}
