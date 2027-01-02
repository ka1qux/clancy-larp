//! Two things of the title's that another thread can see half done (`CLANCY_PART_LIST`, `CLANCY_RESET_ORDER`).
//!
//! **A list of parts.** One list of records is made like another: its count is written first, then memory is asked for, and each record is made and
//! filled. Who reads the list meanwhile finds as many records as there will be, in memory that is not there yet or holds anything. Now the list is empty
//! until all its records are, and then has its count. Same records, same order; where the two lists are of one length already, the count stays all along.
//!
//! **A reset of the picture.** What begins a frame asks whether a reset is wanted. If so, the reset comes first and the frame is begun behind it; if not,
//! the frame is begun at once. But it asks again behind that, and a reset that another thread has wanted in between (a change of a setting or of the
//! picture's size) then works on what the begun frame uses. Now a frame that is begun stays, and the next one's first question finds the request: it is a
//! byte that the reset alone takes back.
//!
//! On by default. No picture is known to differ: what goes wrong without them was read in the title's code. Nothing is changed unless the
//! whole function is the one that was read, and of the first either all four places are changed or none.
//!
//! (Origin: native/NOTICE.md.)

use super::title_code::{Code, on_by_default};

/// So many bytes of the title's, and ours in their place.
pub(super) type Change = (usize, Code, &'static [u8]);

/// `(list, from)`: the records' address, 16 bits of how many, 16 bits of how many there is room for.
const LIST: (usize, Code) = (0x545_9260, Code::new(458, 0x4569_1fdb_7d2b_eaaf));
const LIST_CHANGES: [Change; 4] = [
    // The room alone is written down, and a count of 0 with it; without any records it goes on where it did.
    (
        0x545_9282,
        Code::new(28, 0x5592_03e4_0fc5_e17b),
        &[
            0xC1, 0xE0, 0x10, 0x89, 0x43, 0x08, 0x0F, 0x84, 0x93, 0x01, 0, 0, 0xB9, 0x08, 0, 0, 0,
            0xC1, 0xE8, 0x0B, 0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0,
        ],
    ),
    // How many to fill: of the other list, as this one says 0.
    (
        0x545_92CC,
        Code::new(7, 0xa7ef_b540_3668_c30c),
        &[0x0F, 0xB7, 0x4F, 0x08, 0x66, 0x85, 0xC9],
    ),
    // Eight bytes in one go instead of in three, which makes room for the end: back for the next record, or the count and out.
    (
        0x545_933E,
        Code::new(30, 0xa188_1c7b_adf0_f4df),
        &[
            0x4C, 0x8B, 0x54, 0x10, 0x78, 0x4C, 0x89, 0x54, 0x16, 0x78, 0xEB, 0x12, 0x75, 0xA5,
            0x0F, 0xB7, 0x4F, 0x08, 0x66, 0x89, 0x4B, 0x08, 0xE9, 0xB1, 0, 0, 0, 0x0F, 0x1F, 0,
        ],
    ),
    // The loop's end goes there.
    (
        0x545_9404,
        Code::new(6, 0x5355_6418_0d0a_02fa),
        &[0xE9, 0x41, 0xFF, 0xFF, 0xFF, 0x90],
    ),
];

/// What begins a frame, and its second question. `bl`: whether the frame is still to be begun.
const FRAME: (usize, Code) = (0x23C_F4C0, Code::new(219, 0xeecb_6424_a75c_59b8));
const FRAME_CHANGES: [Change; 1] = [(
    0x23C_F554,
    Code::new(20, 0x9d9d_3c0d_5b0e_f82b),
    // test bl, bl; jz to the end; mov al, [the request], as the question does
    &[
        0x84, 0xDB, 0x74, 0x3B, 0x8A, 0x05, 0xC2, 0xEE, 0x20, 0x05, 0x66, 0x2E, 0x0F, 0x1F, 0x84,
        0, 0, 0, 0, 0,
    ],
)];

/// Makes all of `changes` in the function that is `whole`, or none. `Err` with whether it is as it was.
///
/// # Safety
/// An image with `whole` is mapped at `base`, and no code of it runs.
pub(super) unsafe fn change(
    base: usize,
    whole: &(usize, Code),
    changes: &[Change],
) -> Result<(), (String, bool)> {
    // SAFETY: mapped, by contract.
    if !whole
        .1
        .is(unsafe { std::slice::from_raw_parts((base + whole.0) as *const u8, whole.1.len) })
    {
        return Err((format!("+{:#x} is other code", whole.0), true));
    }
    let mut done: Vec<(usize, Vec<u8>, &[u8])> = Vec::new();
    for (at, old, new) in changes {
        // SAFETY: as above; the bytes are compared.
        let was = unsafe { std::slice::from_raw_parts((base + at) as *const u8, old.len) }.to_vec();
        let written = if old.is(&was) {
            // SAFETY: as above.
            unsafe { clancy_native_loader::patch(base + at, &was, new) }.map(|()| done.push((base + at, was, *new))).map_err(|e| e.to_string())
        } else {
            Err("other code".to_owned())
        };
        if let Err(why) = written {
            // SAFETY: as above: what was written is there.
            let back = done
                .iter()
                .all(|(at, was, new)| unsafe { clancy_native_loader::patch(*at, *new, was) }.is_ok());
            return Err((format!("+{at:#x}: {why}"), back));
        }
    }
    Ok(())
}

/// Puts both in place. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) {
        return;
    }
    for (name, what, whole, changes) in [
        (
            "CLANCY_PART_LIST",
            "a list of parts has its count once its records are there",
            &LIST,
            &LIST_CHANGES[..],
        ),
        (
            "CLANCY_RESET_ORDER",
            "a frame that is begun is not reset",
            &FRAME,
            &FRAME_CHANGES[..],
        ),
    ] {
        if !on_by_default(name) {
            tracing::info!("half done: the title's own way ({name})");
            continue;
        }
        // SAFETY: this exact image (its hash), mapped at `base`, and no title code runs yet.
        match unsafe { change(base, whole, changes) } {
            Ok(()) => tracing::info!("hook: {what} ({name})"),
            Err((why, true)) => {
                tracing::warn!("half done: left as the title has it: {why} ({name})")
            }
            // (A part of four changed places would run wrong code.)
            Err((why, false)) => {
                panic!("half done: {why}, and what was changed could not be taken back ({name})")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, Register};

    fn ours(file: &[u8], whole: &(usize, Code), changes: &[Change]) -> Vec<u8> {
        let mut code = super::super::title_code::in_file(file, whole.0, whole.1.len)
            .expect("in the file")
            .to_vec();
        assert!(whole.1.is(&code));
        for (at, old, new) in changes {
            let there = &mut code[at - whole.0..][..new.len()];
            assert!(old.is(there), "+{at:#x}");
            there.copy_from_slice(new);
        }
        code
    }

    /// Each change is whole instructions of the same length, and nothing outside leads into the middle of one.
    #[test]
    fn the_changes_are_whole_instructions_nothing_jumps_into() {
        let Some(file) = super::super::title_code::player_copy() else {
            return;
        };
        for (whole, changes) in [(&LIST, &LIST_CHANGES[..]), (&FRAME, &FRAME_CHANGES[..])] {
            let (title, ours) = (ours(&file, whole, &[]), ours(&file, whole, changes));
            let read = |code: &[u8]| {
                Decoder::with_ip(64, code, whole.0 as u64, DecoderOptions::NONE)
                    .into_iter()
                    .collect::<Vec<_>>()
            };
            let (title, ours) = (read(&title), read(&ours));
            let begins: Vec<u64> = ours.iter().map(|i| i.ip()).collect();
            assert!(ours.iter().all(|i| i.mnemonic() != Mnemonic::INVALID));
            for (at, old, _) in changes {
                let ends = (at + old.len) as u64;
                assert!(
                    title.iter().any(|i| i.ip() == *at as u64)
                        && title.iter().any(|i| i.ip() == ends)
                );
                assert!(begins.contains(&(*at as u64)) && begins.contains(&ends));
            }
            let within = whole.0 as u64..(whole.0 + whole.1.len) as u64;
            assert!(ours.iter().all(|i| i.is_call_near()
                || !within.contains(&i.near_branch64())
                || begins.contains(&i.near_branch64())));
        }
    }

    /// The second question is gone where the frame is begun; where it is not, the same byte is read that the question reads.
    #[test]
    fn a_frame_that_is_begun_is_asked_nothing_more() {
        let Some(file) = super::super::title_code::player_copy() else {
            return;
        };
        let bytes = |at: usize, len: usize| {
            super::super::title_code::in_file(&file, at, len).expect("in the file")
        };
        let code = ours(&file, &FRAME, &FRAME_CHANGES);
        let (at, _, new) = FRAME_CHANGES[0];
        let is: Vec<_> = Decoder::with_ip(
            64,
            &code[at - FRAME.0..][..new.len()],
            at as u64,
            DecoderOptions::NONE,
        )
        .into_iter()
        .collect();
        assert_eq!(
            (is[0].mnemonic(), is[0].op0_register(), is[0].op1_register()),
            (Mnemonic::Test, Register::BL, Register::BL)
        );
        assert_eq!(
            (is[1].mnemonic(), is[1].near_branch64()),
            (Mnemonic::Je, 0x23C_F593),
            "the way out with nothing more to do"
        );
        // The object's table of functions: what the question at +0xa0 is, and what the title sets the request with.
        let function = |slot: usize| {
            u64::from_le_bytes(bytes(0x61E_CC90 + slot, 8).try_into().unwrap()) as usize
                - 0x1_4000_0000
        };
        let of = |slot| {
            Decoder::with_ip(
                64,
                bytes(function(slot), 8),
                function(slot) as u64,
                DecoderOptions::NONE,
            )
            .decode()
        };
        let (question, request) = (of(0xA0), of(0x98));
        assert_eq!(
            (
                is[2].mnemonic(),
                is[2].op0_register(),
                is[2].ip_rel_memory_address()
            ),
            (
                question.mnemonic(),
                question.op0_register(),
                question.ip_rel_memory_address()
            )
        );
        assert_eq!(
            (
                request.mnemonic(),
                request.ip_rel_memory_address(),
                request.immediate8()
            ),
            (Mnemonic::Mov, is[2].ip_rel_memory_address(), 1)
        );
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct List {
        records: usize,
        count: u16,
        room: u16,
    }

    const RECORD: usize = 0xA0;

    thread_local! {
        /// The list a call is at, the memory it gets, and the count another thread would have read at each call.
        static AT: std::cell::Cell<*const List> = const { std::cell::Cell::new(std::ptr::null()) };
        static MEMORY: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
        static SEEN: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn look() {
        // SAFETY: the test's own list.
        let count = unsafe { (&raw const (*AT.get()).count).read_volatile() };
        SEEN.with_borrow_mut(|seen| seen.push(count));
    }

    extern "system" fn allocate(align: usize, bytes: usize) -> usize {
        assert_eq!(align, 8);
        look();
        MEMORY.with_borrow_mut(|memory| {
            *memory = vec![u64::MAX; bytes / 8];
            memory.as_ptr() as usize
        })
    }

    extern "system" fn make(record: *mut u8) {
        look();
        // SAFETY: of the memory above.
        unsafe { record.write_bytes(0, RECORD) };
    }

    /// The title's function itself, from the player's copy, with and without the changes: the same records, and only ours says 0 until they are there.
    #[test]
    fn a_list_is_empty_until_its_records_are_there() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        let Some(file) = super::super::title_code::player_copy() else {
            return;
        };
        let mut results = Vec::new();
        for changes in [&[][..], &LIST_CHANGES[..]] {
            let mut code = ours(&file, &LIST, changes);
            // Its two calls go to ours, by way of two jumps behind it.
            for (call, to) in [
                (0x545_92A5_usize, allocate as *const () as usize),
                (0x545_92B8, make as *const () as usize),
            ] {
                let (by, jump) = (
                    (code.len() - (call - LIST.0 + 5)) as i32,
                    [&[0x48, 0xB8][..], &to.to_le_bytes(), &[0xFF, 0xE0]].concat(),
                );
                assert_eq!(code[call - LIST.0], 0xE8);
                code[call - LIST.0 + 1..][..4].copy_from_slice(&by.to_le_bytes());
                code.extend(jump);
            }
            // SAFETY: a page of the test's own with a whole function that touches the two lists and calls the two above.
            let (page, run) = unsafe {
                let page = VirtualAlloc(
                    std::ptr::null(),
                    code.len(),
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                );
                assert!(!page.is_null());
                std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
                (
                    page,
                    std::mem::transmute::<
                        *mut core::ffi::c_void,
                        unsafe extern "system" fn(*mut List, *const List),
                    >(page),
                )
            };
            for (had, count) in [(0_u16, 1_u16), (0, 7), (3, 2), (5, 0), (4, 4), (0, 0)] {
                let from: Vec<u64> = (0..u64::from(count) * RECORD as u64 / 8)
                    .map(|n| n.wrapping_mul(0x9E37_79B9_7F4A_7C15))
                    .collect();
                let mut before = vec![1_u64; usize::from(had) * RECORD / 8];
                let of = List {
                    records: from.as_ptr() as usize,
                    count,
                    room: count,
                };
                let mut list = List {
                    records: before.as_mut_ptr() as usize,
                    count: had,
                    room: had,
                };
                AT.set(&raw const list);
                SEEN.with_borrow_mut(Vec::clear);
                // SAFETY: as above; AVX is there wherever the title runs.
                unsafe { run(&raw mut list, &of) };
                let seen = SEEN.take();
                assert_eq!((list.count, list.room), (count, count));
                if had == count {
                    assert!(seen.is_empty());
                } else if count == 0 {
                    assert_eq!((list.records, seen.len()), (0, 0));
                } else {
                    let says = if changes.is_empty() { count } else { 0 };
                    assert_eq!(seen, vec![says; usize::from(count) + 1], "{had} -> {count}");
                }
                // SAFETY: so many records lie there.
                let there = if count == 0 {
                    Vec::new()
                } else {
                    unsafe {
                        std::slice::from_raw_parts(
                            list.records as *const u8,
                            usize::from(count) * RECORD,
                        )
                    }
                    .to_vec()
                };
                results.push(there);
            }
            // SAFETY: the page from above.
            unsafe { VirtualFree(page, 0, MEM_RELEASE) };
        }
        let (title, ours) = results.split_at(results.len() / 2);
        assert!(title == ours, "other records than the title's own");
        // (The title leaves out the record's last bytes, and so do ours.)
        assert!(ours[1].len() == 7 * RECORD && ours[1][..0x78].iter().any(|b| *b != 0));
    }

    /// All four or none: with one place that is another's, what was written is taken back.
    #[test]
    fn all_places_are_changed_or_none() {
        let mut code = [1_u8, 2, 3, 4, 5, 6];
        let whole = (0, Code::of(&code));
        let base = code.as_mut_ptr() as usize;
        // SAFETY: the test's own bytes.
        let change = |changes: &[Change]| unsafe { change(base, &whole, changes) };
        let (_, back) =
            change(&[(0, Code::of(&[1, 2]), &[9, 9]), (4, Code::of(&[7]), &[9])]).unwrap_err();
        // SAFETY: as above.
        let there = || unsafe { std::slice::from_raw_parts(base as *const u8, 6) }.to_vec();
        assert!(back && there() == [1, 2, 3, 4, 5, 6]);
        change(&[(0, Code::of(&[1, 2]), &[9, 9]), (4, Code::of(&[5]), &[8])]).unwrap();
        assert_eq!(there(), [9, 9, 3, 4, 8, 6]);
        assert!(
            change(&[(0, Code::of(&[9]), &[1])]).unwrap_err().1,
            "another function is left alone"
        );
    }
}
