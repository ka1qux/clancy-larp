//! `CLANCY_TITLE_JOB_RING`: the title takes a place in its ring of job
//! dependencies (`+0x55AE4B0`, called by the put of every job node) by
//! moving the ring's cursor one on with `lock cmpxchg`, the next place
//! found as `(cursor + 1) % size` with a 32-bit `div` inside the exchange's
//! loop, twice in the function (its first try and its tries after a taken
//! place). A `div` costs tens of cycles on older processors, and the loop
//! is the ring's busiest. Here each `div` is code of ours: `cursor + 1`
//! below the size is itself, equal to it is 0, and anything else (a cursor
//! past the size, a size of 0) is the title's `div`. A size of 0 faults
//! there as in the title's code only because the cursor is read as 16 bits
//! (`movzx`): `cursor + 1` is never 0, so it is never below a size of 0;
//! with a cursor of 32 bits, 0xFFFFFFFF + 1 would wrap to 0 and give place 0
//! where the title's `div` faults. EDX
//! (the place) and EAX (the quotient) as the `div` leaves them; the flags,
//! which the `div` leaves undefined, are written again by the exchange that
//! follows before anything reads them.
//!
//! On by default; `CLANCY_TITLE_JOB_RING=0` leaves the title's divisions.

pub(super) const SWITCH: &str = "CLANCY_TITLE_JOB_RING";

/// The two divisions: where, the bytes (`xor edx, edx; lea eax, [x+1]; div
/// esi`) and the register `x` holds the cursor in (its number in ModRM).
pub(super) const SITES: [(usize, &[u8], u8); 2] = [
    (0x55A_E4C9, &[0x31, 0xD2, 0x41, 0x8D, 0x40, 0x01, 0xF7, 0xF6], 8), // x = r8d
    (0x55A_E562, &[0x31, 0xD2, 0x8D, 0x41, 0x01, 0xF7, 0xF6], 1),       // x = ecx
];
/// What follows each: `mov eax, x` (EAX written before it is read) and the
/// exchange.
const AFTER: [(usize, &[u8]); 2] = [(0x55A_E4D1, &[0x44, 0x89, 0xC0, 0x66, 0xF0, 0x0F, 0xB1]), (0x55A_E569, &[0x89, 0xC8, 0x66, 0xF0, 0x0F, 0xB1])];

/// `lea edx, [x+1]`.
fn lea_next(x: u8) -> Vec<u8> {
    let modrm = 0x50 | (x & 7);
    if x >= 8 { vec![0x41, 0x8D, modrm, 0x01] } else { vec![0x8D, modrm, 0x01] }
}

/// The code put in place of the division for the cursor in `x`, at `at`,
/// going on at `back`:
/// ```text
///       lea edx, [x+1]
///       xor eax, eax        ; the quotient below the size
///       cmp edx, esi
///       jb back
///       jne divide
///       inc eax             ; equal: quotient 1, place 0
///       xor edx, edx
///       jmp back
/// divide:
///       mov eax, edx
///       xor edx, edx
///       div esi
/// back: jmp <back>
/// ```
pub(super) fn stub(x: u8, at: usize, back: usize) -> Vec<u8> {
    let mut c = lea_next(x);
    c.extend([0x31, 0xC0, 0x39, 0xF2]); // xor eax, eax; cmp edx, esi
    let jb = c.len();
    c.extend([0x72, 0x00, 0x75, 0x00]); // jb back; jne divide
    c.extend([0xFF, 0xC0, 0x31, 0xD2, 0xEB, 0x00]); // inc eax; xor edx, edx; jmp back
    let jmp = c.len() - 2;
    let divide = c.len();
    c.extend([0x89, 0xD0, 0x31, 0xD2, 0xF7, 0xF6]); // mov eax, edx; xor edx, edx; div esi
    let out = c.len();
    let d = i32::try_from(back as i64 - (at + out + 5) as i64).expect("within a 32-bit jump");
    c.push(0xE9);
    c.extend(d.to_le_bytes());
    c[jb + 1] = (out - (jb + 2)) as u8;
    c[jb + 3] = (divide - (jb + 4)) as u8;
    c[jmp + 1] = (out - (jmp + 2)) as u8;
    c
}

/// Places both, or neither.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    for (rva, bytes) in SITES.iter().map(|&(r, b, _)| (r, b)).chain(AFTER) {
        // SAFETY: inside the mapped image, by contract.
        if !unsafe { super::holds(base, rva, bytes) } {
            return Err(format!("title+{rva:#x} is not the code read"));
        }
    }
    let mut placed = Vec::new();
    for &(rva, old, x) in &SITES {
        let back = base + rva + old.len();
        // SAFETY: whole instructions compared above, entered only at their
        // first (the loops go back to the read of the cursor before them;
        // the tests read every branch of the image); no title code runs.
        match unsafe { clancy_loader::jump_stub(base + rva, old, |at| stub(x, at, back)) } {
            Ok(_) => placed.push((rva, old)),
            Err(e) => {
                for (rva, old) in placed {
                    // SAFETY: the jump just written over `old`, given back.
                    let mut now = vec![0u8; old.len()];
                    unsafe { std::ptr::copy_nonoverlapping((base + rva) as *const u8, now.as_mut_ptr(), old.len()) };
                    let _ = unsafe { clancy_loader::patch(base + rva, &now, old) };
                }
                return Err(format!("title+{rva:#x}: {e}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::run::{Ctx, Prepared};
    use super::*;
    use iced_x86::Register;

    fn cursor_register(x: u8) -> Register {
        if x == 8 { Register::R8 } else { Register::RCX }
    }

    #[test]
    fn the_stub_divides_as_the_title_s_div() {
        for &(_, old, x) in &SITES {
            let title = Prepared::new(old);
            let ours = Prepared::made(|at, back| stub(x, at, back));
            for size in [1u32, 2, 3, 7, 0x400, 0x1000, 0xFFFF, 0x1_0000, 0x7FFF_FFFF, 0xFFFF_FFFF] {
                for cursor in [0u32, 1, 2, size.wrapping_sub(2), size.wrapping_sub(1), size, size.wrapping_add(1), 0x1234, 0xFFFF, 0x1_0000, 0xFFFF_FFFE] {
                    let mut a = Ctx::filled(u64::from(cursor) << 7);
                    a.set(Register::RSI, u64::from(size) | 0xDEAD_0000_0000_0000);
                    a.set(cursor_register(x), u64::from(cursor) | 0xBEEF_0000_0000_0000);
                    let mut b = a.clone();
                    title.run(&mut a);
                    ours.run(&mut b);
                    assert_eq!(a.regs, b.regs, "x {x} size {size:#x} cursor {cursor:#x}");
                }
            }
        }
    }

    #[test]
    fn the_stub_is_whole_and_goes_back_once() {
        for &(rva, old, x) in &SITES {
            let at = 0x7FF0_0000_0000usize;
            let back = at - 0x1000 + rva % 0x100 + old.len();
            let code = stub(x, at, back);
            let all: Vec<iced_x86::Instruction> = iced_x86::Decoder::with_ip(64, &code, at as u64, 0).into_iter().collect();
            assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), code.len());
            let out: Vec<u64> = all.iter().filter(|i| i.is_jmp_near()).map(|i| i.near_branch_target()).collect();
            assert_eq!(out, [back as u64]);
            for i in all.iter().filter(|i| i.is_jcc_short() || i.is_jmp_short()) {
                assert!((at as u64..(at + code.len()) as u64).contains(&i.near_branch_target()), "{:#x}", i.ip());
            }
        }
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_divisions_are_the_build_s() {
        let base = crate::title_exe::mapped();
        for (rva, bytes) in SITES.iter().map(|&(r, b, _)| (r, b)).chain(AFTER) {
            // SAFETY: bytes of the copy.
            assert!(unsafe { super::super::holds(base, rva, bytes) }, "{rva:#x}");
        }
        // Run the function's divisions in the copy itself against the stub.
        for &(rva, old, x) in &SITES {
            let title = Prepared::new(old);
            // SAFETY: bytes of the copy.
            assert_eq!(unsafe { std::slice::from_raw_parts((base + rva) as *const u8, old.len()) }, old);
            let ours = Prepared::made(|at, back| stub(x, at, back));
            let mut a = Ctx::filled(5);
            a.set(Register::RSI, 0x800);
            a.set(cursor_register(x), 0x7FF);
            let mut b = a.clone();
            title.run(&mut a);
            ours.run(&mut b);
            assert_eq!((a.get(Register::RAX), a.get(Register::RDX)), (1, 0));
            assert_eq!(a.regs, b.regs);
        }
    }
}
