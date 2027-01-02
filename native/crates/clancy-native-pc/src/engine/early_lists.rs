//! Lists that are done go to the card before the render thread waits for the next job.
//!
//! The jobs of a frame are recorded beside each other and sent in their order. For each in turn the render thread waits until it is done and puts its lists
//! into a group; a group goes on when it has [`USUAL`] lists, or with the last of a frame's part. So where the next job is not done yet, lists that are
//! done wait with it, and the card may have nothing to do meanwhile.
//!
//! Here a group of [`EARLY`] lists or more goes on if the job behind it is not done. Only the engine's own question for the group's size is another: it
//! counts, sends and tells of the group itself, as ever, and the order of the lists is the same. Fewer go together only as often as somebody would wait.
//! Whether the next job is done is read once, as a hint: a thread that ends it just then changes the size of a group at most.
//!
//! `CLANCY_NATIVE_EARLY_LISTS=0`: the engine's own size. (origin: NOTICE.md)
const SWITCH: &str = "CLANCY_NATIVE_EARLY_LISTS";

/// What the engine asks for, and what is enough where somebody would wait.
const USUAL: u32 = 32;
const EARLY: u32 = 8;

/// `cmp eax, 20h; setae al`: whether there are enough, behind the count. Only `al` is read behind it. No branch goes in between.
const ENOUGH: usize = 0x2A_451D;
const ASKS: [u8; 6] = [0x83, 0xF8, 0x20, 0x0F, 0x93, 0xC0];
/// Where the render thread's call comes back to that puts a job's lists into the group. There `r14` is the word of the job's turn, and `r12` how many jobs are
/// left with this one.
const ITS_TURN: usize = 0x43C_3D6E;
/// The code all this is known from: the render thread's loop; where a job is marked as not done and as done (32 bytes into its record); the jump to what
/// puts lists into a group; the beginning of that, which says where it keeps the two registers; the count; what follows the question; and the sending.
const KNOWN: [(usize, usize); 7] = [(0x43C_3D41, 50), (0x55C_C04D, 4), (0x4DE_B5B6, 4), (0x517_06A0, 5), (0x2A_42D0, 16), (0x2A_4500, 44), (0x2A_4576, 21)];
const IS: &str = "d1d5bed226698826f10cd601847d4b0f3d050973f4cbe65460fa443224cd0322";

/// In place of the question, called with the count in `eax` and where the render thread's call comes back to in `r10`. What puts lists into a group has 0x88
/// bytes of the stack behind its own return address, with `r12` and `r14` of its caller in them, and this call has eight more. The record of the next job
/// is 0x30 bytes on, the word of the turn is 0x28 into it and the mark that it is done 0x20.
#[unsafe(naked)]
unsafe extern "system" fn enough() {
    core::arch::naked_asm!(
        "cmp eax, {usual}",
        "jae 2f",
        "cmp eax, {early}",
        "jb 2f",
        "cmp [rsp + 0x90], r10", // (a recording thread that sends its own lists has the engine's size)
        "jne 2f",
        "cmp dword ptr [rsp + 0x70], 1", // (the last job has none behind it)
        "jbe 2f",
        "mov rcx, [rsp + 0x80]",
        "cmp byte ptr [rcx + 0x28], 0",
        "sete al",
        "ret",
        "2:",
        "cmp eax, {usual}",
        "setae al",
        "ret",
        usual = const USUAL,
        early = const EARLY,
    )
}

fn stub(base: usize) -> Vec<u8> {
    // mov r10, where the render thread's call comes back to; jmp [rip], and to where
    let mut code = vec![0x49, 0xBA];
    code.extend((base + ITS_TURN).to_le_bytes());
    code.extend([0xFF, 0x25, 0, 0, 0, 0]);
    code.extend((enough as *const () as usize).to_le_bytes());
    code
}

/// # Safety
/// The program is mapped at `base` and nothing of it runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    let mut all = blake3::Hasher::new();
    for (at, len) in KNOWN {
        // SAFETY: by contract: code of the program's.
        all.update(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) });
    }
    let is = all.finalize().to_hex();
    if is.as_str() != IS {
        return Err(format!("other code ({is})"));
    }
    // SAFETY: by contract; the code was just compared.
    unsafe { clancy_native_loader::call_stub(base + ENOUGH, &ASKS, &stub(base)) }.map_err(|e| e.to_string())
}

/// # Safety
/// As [`super::install`], before anything of the engine's sending is changed.
pub(super) unsafe fn install(base: usize) {
    if !super::stays_on(SWITCH) {
        return tracing::info!("lists: a group goes on with {USUAL} of them ({SWITCH})");
    }
    // SAFETY: by contract.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("lists: a group of {EARLY} or more goes on where the next job is not done ({SWITCH})"),
        Err(why) => tracing::warn!("lists: a group goes on with {USUAL} of them: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::title_code::player_copy;
    use super::super::title_exe::laid_out;
    use super::*;

    /// The engine's code from the render thread's call to the question and back, without the lists: the beginning of what puts them into a group jumps to the
    /// count, and behind the question it gives its answer back. `other`: the same call from another place.
    type Puts = unsafe extern "system" fn(turn: usize, left: u32, at_once: u32) -> u8;
    struct Group {
        base: usize,
        in_turn: Puts,
        other: Puts,
    }

    /// The two ends of the engine's ring of lists.
    const ENDS: usize = 0x75E_5ED0;

    impl Group {
        fn new(file: &[u8], early: bool) -> Self {
            let base = laid_out(file);
            if early {
                // SAFETY: a program laid out for the test, of which nothing runs.
                unsafe { place(base) }.unwrap();
            }
            let put = |at: usize, code: &[u8]| {
                // SAFETY: as above.
                unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len()) }
            };
            let (begins, count) = (0x2A_42D0 + 16, 0x2A_4500);
            put(begins, &[0xE9]);
            put(begins + 1, &((count - begins - 5) as u32).to_le_bytes());
            // add rsp, 48h; the eight registers; ret
            put(ENOUGH + ASKS.len(), &[0x48, 0x83, 0xC4, 0x48, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3]);
            let caller = |back: usize| {
                // push r12, r14; room; r14 = turn, r12d = left, cl = at once
                let before = [0x41, 0x54, 0x41, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x49, 0x89, 0xCE, 0x41, 0x89, 0xD4, 0x44, 0x89, 0xC1];
                let begin = back - 5 - before.len();
                put(begin, &before);
                if back != ITS_TURN {
                    put(back - 5, &[0xE8]);
                    put(back - 4, &(0x517_06A0 - back as u32).to_le_bytes());
                }
                put(back, &[0x48, 0x83, 0xC4, 0x28, 0x41, 0x5E, 0x41, 0x5C, 0xC3]);
                // SAFETY: the function just written.
                unsafe { std::mem::transmute::<usize, Puts>(base + begin) }
            };
            Self { in_turn: caller(ITS_TURN), other: caller(ITS_TURN + 0x100), base }
        }

        fn holds(&self, first: u32, next: u32) {
            // SAFETY: two words of the program's data.
            unsafe { ((self.base + ENDS) as *mut [u32; 2]).write([first, next]) };
        }
    }

    #[test]
    fn a_group_goes_early_only_in_the_turn_of_a_job_whose_next_is_not_done() {
        let Some(file) = player_copy() else { return };
        let (ours, engines) = (Group::new(&file, true), Group::new(&file, false));
        let mut jobs = [0u8; 2 * 0x30];
        for first in 0..256u32 {
            for next in 0..256u32 {
                let many = (next + 256 - first) % 256;
                ours.holds(first, next);
                engines.holds(first, next);
                for done in [0, 1] {
                    jobs[0x30 + 0x20] = done;
                    let turn = jobs.as_ptr() as usize + 0x28;
                    // SAFETY: both records live through the calls. (Only the render thread's call may look at the next one.)
                    unsafe {
                        assert_eq!((ours.in_turn)(turn, 2, 0), u8::from(many >= if done == 0 { EARLY } else { USUAL }), "{first} {next} {done}");
                        assert_eq!((engines.in_turn)(turn, 2, 0), u8::from(many >= USUAL));
                    }
                }
                // SAFETY: nothing is at these turns, and nobody may look there.
                unsafe {
                    assert_eq!((ours.in_turn)(0, 1, 0), u8::from(many >= USUAL), "the last job");
                    assert_eq!((ours.other)(0, 86, 0), u8::from(many >= USUAL), "a recording thread");
                    assert_eq!((ours.in_turn)(0, 86, 1), 1, "it is to go at once");
                }
            }
        }
    }

    /// 86 jobs of a list each, of which the ninth and the last take long: how the lists go to the card.
    #[test]
    fn what_is_done_does_not_wait_with_a_long_job() {
        let Some(file) = player_copy() else { return };
        let sent = |early: bool| {
            let group = Group::new(&file, early);
            let mut jobs = [[0u8; 0x30]; 86];
            (0..86).for_each(|i| jobs[i][0x20] = u8::from(i != 8 && i != 85));
            let (mut first, mut groups) = (0, Vec::new());
            for i in 0..86u32 {
                jobs[i as usize][0x20] = 1;
                group.holds((250 + first) % 256, (251 + i) % 256);
                let turn = jobs.as_ptr() as usize + i as usize * 0x30 + 0x28;
                // SAFETY: all records live through the call, and so many are left.
                if unsafe { (group.in_turn)(turn, 86 - i, 0) } != 0 || i == 85 {
                    groups.push(first..i + 1);
                    first = i + 1;
                }
            }
            groups
        };
        assert_eq!(sent(false), [0..32, 32..64, 64..86]);
        assert_eq!(sent(true), [0..8, 8..40, 40..72, 72..85, 85..86]);
    }

    #[test]
    fn other_code_anywhere_stays_as_it_is() {
        let Some(file) = player_copy() else { return };
        let base = laid_out(&file);
        // SAFETY (all): a program laid out for the test, of which nothing runs.
        let now = || unsafe { ((base + ENOUGH) as *const [u8; 6]).read() };
        for (at, len) in KNOWN {
            for at in [at, at + len - 1] {
                let flip = || unsafe { *((base + at) as *mut u8) ^= 1 };
                flip();
                let was = now();
                assert!(unsafe { place(base) }.is_err(), "+{at:#x}");
                assert_eq!(now(), was);
                flip();
            }
        }
        assert_eq!(now(), ASKS);
    }
}
