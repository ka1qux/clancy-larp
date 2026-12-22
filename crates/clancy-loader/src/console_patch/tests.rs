use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic};
use std::sync::Once;
use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};

fn decode(bytes: &[u8], ip: u64) -> Vec<Instruction> {
    let mut decoder = Decoder::with_ip(64, bytes, ip, DecoderOptions::NONE);
    let mut all = Vec::new();
    while decoder.can_decode() {
        let ins = decoder.decode();
        assert!(!ins.is_invalid(), "{bytes:02x?} at {:#x}", ins.ip());
        all.push(ins);
    }
    all
}

#[test]
fn nops_fill_any_length_with_whole_nops() {
    for n in 0..=40 {
        let mut b = vec![0u8; n];
        nops(&mut b);
        let all = decode(&b, 0x1000);
        assert!(all.iter().all(|i| i.mnemonic() == Mnemonic::Nop), "{n}");
        assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), n);
        assert!(all.len() <= n.div_ceil(9), "as few as can be");
    }
}

#[test]
fn an_insertq_becomes_a_call_to_its_thunk_and_nops() {
    let rep = Replacement::Insertq { dst: 1, src: 2, len: 8, index: 4 };
    for len in [5, 6, 7, 9] {
        let at = 0x7ff6_1234_5678;
        let thunk = at - 0x1000_0000;
        let b = site_bytes(rep, at, len, thunk).unwrap();
        let all = decode(&b[..len], at);
        assert_eq!(all[0].mnemonic(), Mnemonic::Call);
        assert_eq!(all[0].near_branch_target(), thunk);
        assert_eq!(all[0].next_ip(), at + 5);
        assert!(all[1..].iter().all(|i| i.mnemonic() == Mnemonic::Nop));
        assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), len);
    }
    // Out of a call's reach, or no room for it.
    assert_eq!(site_bytes(rep, 0x1_0000_0000, 7, 0x1_0000_0000 + (3 << 30)), None);
    assert_eq!(site_bytes(rep, 0x1000, 4, 0x2000), None);
    assert_eq!(site_bytes(rep, 0x1000, 16, 0x2000), None);
}

#[test]
fn the_waits_become_a_nop_and_a_pause() {
    for len in [3, 4] {
        let b = site_bytes(Replacement::Monitorx, 0x1000, len, 0).unwrap();
        let all = decode(&b[..len], 0x1000);
        assert!(all.iter().all(|i| i.mnemonic() == Mnemonic::Nop));
        assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), len);
    }
    let b = site_bytes(Replacement::Mwaitx, 0x1000, 3, 0).unwrap();
    let all = decode(&b[..3], 0x1000);
    assert_eq!(all.iter().map(|i| i.mnemonic()).collect::<Vec<_>>(), [Mnemonic::Pause, Mnemonic::Nop]);
}

/// The planned instructions in their order, the constants where the
/// rip-relative operands look, the `ret` at its fixed place, for every pair
/// of registers.
#[test]
fn a_thunk_is_the_planned_code_for_every_pair_of_registers() {
    use Mnemonic::*;
    let at = 0x7ff6_0000_2000u64;
    let counter = at + 0x8000;
    for dst in 0..16 {
        for src in 0..16 {
            let t = scratch(dst, src);
            assert!(t < 6 && t != dst && t != src);
            let code = thunk(at, counter, dst, src, 13, 21).unwrap();
            let all = decode(&code[..=RET], at);
            let names: Vec<Mnemonic> = all.iter().map(|i| i.mnemonic()).filter(|&m| m != Nop).collect();
            assert_eq!(names, [Lea, Movdqu, Movq, Paddq, Movq, Movq, Psllq, Psrlq, Pand, Por, Movdqu, Lea, Ret]);
            let last = all.last().unwrap();
            assert_eq!(last.ip(), at + RET as u64, "the ret where the unwind data says");
            assert_eq!(all[all.len() - 2].len(), EPILOG.len());
            let targets: Vec<u64> =
                all.iter().filter(|i| i.is_ip_rel_memory_operand()).map(|i| i.ip_rel_memory_address()).collect();
            assert_eq!(targets, [counter, at + ONE as u64, counter, at + KEEP as u64]);
        }
    }
    let code = thunk(at, counter, 0, 1, 13, 21).unwrap();
    let field = ((1u64 << 13) - 1) << 21;
    assert_eq!(code[KEEP..KEEP + 8], (!field).to_le_bytes());
    assert_eq!(code[KEEP + 8..KEEP + 16], [0; 8], "the high quadword cleared");
    assert_eq!(code[ONE..ONE + 16], [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(KEEP % 16, 0);
    assert_eq!(ONE % 16, 0);
}

#[test]
fn a_field_past_bit_63_has_no_thunk() {
    assert!(thunk(0x1000, 0x2000, 0, 1, 0, 0).is_some(), "len 0 is 64");
    assert!(thunk(0x1000, 0x2000, 0, 1, 0, 1).is_none());
    assert!(thunk(0x1000, 0x2000, 0, 1, 32, 32).is_some());
    assert!(thunk(0x1000, 0x2000, 0, 1, 33, 32).is_none());
    // Only the low six bits of each immediate count, as in the emulator.
    assert!(thunk(0x1000, 0x2000, 0, 1, 0xC0 | 8, 0x40 | 56).is_some());
    assert!(thunk(0x1000, 0x2000, 16, 1, 8, 0).is_none());
}

#[test]
fn the_function_table_covers_each_thunk_in_two_and_in_order() {
    let table = function_table();
    assert_eq!(table.len(), 2 * SLOTS);
    assert!(TABLE_AT + table.len() * 12 <= HEADER);
    let mut end = THUNKS as u32;
    for (k, e) in table.iter().enumerate() {
        assert_eq!(e.BeginAddress, end, "contiguous, in order");
        // SAFETY: the union's only member here.
        let unwind = unsafe { e.Anonymous.UnwindInfoAddress } as usize;
        assert_eq!(unwind, if k % 2 == 0 { UNWIND_BODY_AT } else { UNWIND_RET_AT });
        end = e.EndAddress;
        if k % 2 == 1 {
            end = (THUNKS + (k / 2 + 1) * SLOT) as u32;
        }
    }
    assert_eq!(UNWIND_BODY[1] as usize, PROLOG.len());
    assert_eq!(UNWIND_BODY[4] as usize, PROLOG.len());
}

/// [`replace`], tried again while another test holds the lock (it then
/// leaves the site alone, for the emulator).
///
/// # Safety
/// As [`replace`].
unsafe fn replace_now(at: u64, original: &[u8], rep: Replacement) -> bool {
    loop {
        // SAFETY: forwarded.
        if unsafe { replace(at, original, rep) } {
            return true;
        }
        if find(at).is_some() {
            return false;
        }
        std::thread::yield_now();
    }
}

/// Takes the lock the table is written under.
fn locked<T>(f: impl FnOnce() -> T) -> T {
    while crate::console_insn::REPLACING.swap(true, Acquire) {
        std::hint::spin_loop();
    }
    let r = f();
    crate::console_insn::REPLACING.store(false, Release);
    r
}

#[test]
fn a_thread_resumes_at_a_site_being_or_already_replaced_only() {
    let (busy, done, refused, absent) = (0x5eed_0000_1000, 0x5eed_0000_2000, 0x5eed_0000_3000, 0x5eed_0000_4000);
    locked(|| {
        claim(busy).unwrap();
        claim(done).unwrap().state.store(DONE, Release);
        claim(refused).unwrap().state.store(REFUSED, Release);
    });
    assert!(resume(busy));
    assert!(resume(done));
    assert!(!resume(refused), "emulated");
    assert!(!resume(absent));
    assert_eq!(find(done).unwrap().at.load(Relaxed), done);
}

#[test]
fn the_report_says_rates_and_nothing_when_nothing_moved() {
    let before = Counts {
        faults: std::array::from_fn(|i| (["a", "b", "c", "d", "e", "f", "g", "h", "insertq", "j"][i], 0)),
        replaced: [0; 3],
        left: 0,
        resumed: 0,
        avoided: 0,
    };
    assert_eq!(describe(&before, &before, 10.0), None);
    let mut now = before.clone();
    now.faults[8].1 = 25_000;
    now.replaced = [12, 2, 2];
    now.avoided = 50_000;
    let line = describe(&before, &now, 10.0).unwrap();
    assert!(line.contains("faults a second: insertq 2500;"), "{line}");
    assert!(line.contains("insertq 12, monitorx 2, mwaitx 2, left emulated 0"), "{line}");
    assert!(line.contains("insertq runs without a fault 50000 (5000 a second)"), "{line}");
    let quiet = now.clone();
    let mut later = quiet.clone();
    later.avoided += 10;
    assert!(describe(&quiet, &later, 10.0).unwrap().contains("faults a second: none"));
}

// What runs on this processor.

/// Win64 code: saves XMM6-15 (the caller's), runs `body`, gives them back,
/// returns.
fn with_saved(body: &[u8]) -> Vec<u8> {
    let mut c = vec![0x48, 0x81, 0xEC, 0xA8, 0, 0, 0]; // sub rsp, 168
    for i in 0..10u8 {
        c.extend(movdqu_rsp(0x7F, 6 + i, 16 * u32::from(i)));
    }
    c.extend(body);
    for i in 0..10u8 {
        c.extend(movdqu_rsp(0x6F, 6 + i, 16 * u32::from(i)));
    }
    c.extend([0x48, 0x81, 0xC4, 0xA8, 0, 0, 0, 0xC3]); // add rsp, 168; ret
    c
}

/// `movdqu` (`7F` store, `6F` load) of XMM `reg` and `[rsp + disp]`.
fn movdqu_rsp(op: u8, reg: u8, disp: u32) -> Vec<u8> {
    let mut c = vec![0xF3];
    if reg >= 8 {
        c.push(0x44);
    }
    c.extend([0x0F, op, 0x84 | (reg & 7) << 3, 0x24]);
    c.extend(disp.to_le_bytes());
    c
}

/// `movdqu` (`7F` store, `6F` load) of XMM `reg` and `[rcx + disp]`.
fn movdqu_rcx(op: u8, reg: u8, disp: u32) -> Vec<u8> {
    let mut c = vec![0xF3];
    if reg >= 8 {
        c.push(0x44);
    }
    c.extend([0x0F, op, 0x81 | (reg & 7) << 3]);
    c.extend(disp.to_le_bytes());
    c
}

/// The XMM registers, and the flags before and after.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    xmm: [[u64; 2]; 16],
    flags_in: u64,
    flags_out: u64,
}

/// Code that loads every XMM register and the flags from the `State` at
/// RCX, calls `target`, and stores them back.
fn harness(target: u64) -> Vec<u8> {
    let mut body = vec![0x48, 0xB8];
    body.extend(target.to_le_bytes()); // mov rax, target
    for i in 0..16u8 {
        body.extend(movdqu_rcx(0x6F, i, 16 * u32::from(i)));
    }
    body.extend([0xFF, 0xB1, 0, 1, 0, 0, 0x9D]); // push qword [rcx + 256]; popfq
    body.extend([0xFF, 0xD0]); // call rax
    body.extend([0x9C, 0x8F, 0x81, 8, 1, 0, 0]); // pushfq; pop qword [rcx + 264]
    for i in 0..16u8 {
        body.extend(movdqu_rcx(0x7F, i, 16 * u32::from(i)));
    }
    with_saved(&body)
}

/// A page of ours that may be written and run, freed when dropped.
struct Page(usize);

impl Page {
    fn new() -> Self {
        // SAFETY: a fresh allocation.
        let p = unsafe { VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
        assert!(!p.is_null());
        Page(p as usize)
    }

    fn put(&self, offset: usize, code: &[u8]) {
        assert!(offset + code.len() <= 4096);
        // SAFETY: our page, within its bounds.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), (self.0 + offset) as *mut u8, code.len());
            FlushInstructionCache(GetCurrentProcess(), (self.0 + offset) as _, code.len());
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: made by `new`, freed once.
        unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
    }
}

/// A little generator of test values.
fn values(seed: u64) -> impl FnMut() -> u64 {
    let mut x = seed | 1;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    }
}

/// Every pair of registers and fields at the edges, flags set and clear:
/// the thunk leaves what the emulator does in the destination, every other
/// register and the flags as they were, and counts the run.
#[test]
fn a_thunk_does_what_the_emulator_does() {
    let page = Page::new();
    let (harness_at, thunk_at, counter_at) = (0, 1024, 2048);
    page.put(harness_at, &harness((page.0 + thunk_at) as u64));
    // SAFETY: the harness: a Win64 routine of one pointer argument.
    let run: extern "C" fn(*mut State) = unsafe { std::mem::transmute(page.0 + harness_at) };
    let counter = (page.0 + counter_at) as *const u64;
    let mut next = values(0x1234_5678_9abc_def1);
    let fields = [(13u8, 21u8), (0, 0), (1, 63), (63, 1), (32, 32), (64 + 8, 0x40 | 56), (5, 0)];
    let mut runs = 0;
    for dst in 0..16u8 {
        for src in 0..16u8 {
            for (k, &(len, index)) in fields.iter().enumerate() {
                if (dst + src) as usize % fields.len() != k && k != 0 {
                    continue;
                }
                let code = thunk((page.0 + thunk_at) as u64, counter as u64, dst, src, len, index).unwrap();
                page.put(thunk_at, &code);
                for flags in [0x202u64, 0x202 | 0x8D5] {
                    let mut state = State { xmm: [[0; 2]; 16], flags_in: flags, flags_out: 0 };
                    for x in &mut state.xmm {
                        *x = [next(), next()];
                    }
                    let mut expected = state.xmm;
                    let (d, s) = (state.xmm[dst as usize], state.xmm[src as usize]);
                    expected[dst as usize] = [crate::console_insn::insertq(d[0], s[0], len, index), 0];
                    run(&mut state);
                    runs += 1;
                    assert_eq!(state.xmm, expected, "insertq xmm{dst}, xmm{src}, {len}, {index}");
                    assert_eq!(state.flags_out & 0xCD5, flags & 0xCD5, "flags kept");
                    // SAFETY: our page's counter, which the thunk wrote.
                    assert_eq!(unsafe { counter.read_volatile() }, runs);
                }
            }
        }
    }
}

/// The block of thunks near this test binary, and the replacements on.
fn ready() -> usize {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let block = make_block(ready as *const () as usize, 0).unwrap();
        BLOCK.store(block, Release);
        INSERTQ.store(true, Relaxed);
        WAITS.store(true, Relaxed);
    });
    BLOCK.load(Acquire)
}

/// Two pages of code near the block, executable and not writable, as the
/// title's. Never freed: the table of sites keeps its addresses for the
/// run, as it does the title's, and a test given the same address again
/// would find another test's site there (a busy one: it waited for ever).
struct Code2(usize);

impl Code2 {
    fn new(code: &[(usize, Vec<u8>)]) -> Self {
        ready();
        let at = crate::tls::near_block(ready as *const () as usize, 0, 8192).unwrap() as usize;
        for (offset, bytes) in code {
            // SAFETY: our fresh block, within its bounds.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (at + offset) as *mut u8, bytes.len()) };
        }
        let mut old = 0;
        // SAFETY: our block.
        unsafe {
            VirtualProtect(at as _, 8192, PAGE_EXECUTE_READ, &mut old);
            FlushInstructionCache(GetCurrentProcess(), at as _, 8192);
        }
        Code2(at)
    }
}

/// `insertq xmm<dst>, xmm<src>, len, index`.
fn insertq_bytes(dst: u8, src: u8, len: u8, index: u8) -> Vec<u8> {
    let mut c = vec![0xF2];
    let rex = 0x40 | (dst >> 3) << 2 | src >> 3;
    if rex != 0x40 {
        c.push(rex);
    }
    c.extend([0x0F, 0x78, 0xC0 | (dst & 7) << 3 | (src & 7), len, index]);
    c
}

/// A Win64 routine of one pointer, `[dst, src]` (two XMM values): runs
/// `insertq` on them at `site` (an offset of the routine's block, after the
/// loads; `with_saved`'s code is before them), stores both back.
fn insertq_routine(dst: u8, src: u8, len: u8, index: u8, start: usize, site: usize) -> (Vec<u8>, usize) {
    let head_len = 7 + (0..10u8).map(|i| movdqu_rsp(0x7F, 6 + i, 16 * u32::from(i)).len()).sum::<usize>();
    let mut body = movdqu_rcx(0x6F, dst, 0);
    body.extend(movdqu_rcx(0x6F, src, 16));
    let pad = site.checked_sub(start + head_len + body.len()).expect("room for the loads");
    let mut fill = vec![0u8; pad];
    nops(&mut fill);
    body.extend(fill);
    body.extend(insertq_bytes(dst, src, len, index));
    body.extend(movdqu_rcx(0x7F, dst, 0));
    body.extend(movdqu_rcx(0x7F, src, 16));
    let code = with_saved(&body);
    assert!(code[site - start..].starts_with(&insertq_bytes(dst, src, len, index)));
    (code, site)
}

/// The routine at `at`, run on `[dst, src]`.
fn run_routine(at: usize, dst: [u64; 2], src: [u64; 2]) -> ([u64; 2], [u64; 2]) {
    #[repr(C, align(16))]
    struct Pair([[u64; 2]; 2]);
    let mut pair = Pair([dst, src]);
    // SAFETY: a Win64 routine of one pointer argument, of ours.
    let f: extern "C" fn(*mut Pair) = unsafe { std::mem::transmute(at) };
    f(&mut pair);
    (pair.0[0], pair.0[1])
}

/// Replaced sites inside 8 bytes, across 8, across 16 and across a page,
/// with and without a REX prefix: each is a call to a thunk and gives the
/// emulator's answer, on any processor.
#[test]
fn an_insertq_replaced_anywhere_runs_its_thunk() {
    // (start of the routine, the site, dst, src): 6 bytes at 0 mod 8, 7 at
    // 6 mod 8, 6 at 13 mod 16, 7 across the page.
    let cases = [(0usize, 0x200usize, 1u8, 2u8), (0x400, 0x606, 9, 3), (0x800, 0x90D, 4, 0), (0xF00, 0xFFD, 11, 12)];
    let routines: Vec<(usize, Vec<u8>)> = cases
        .iter()
        .map(|&(start, site, dst, src)| (start, insertq_routine(dst, src, 17, 9, start, site).0))
        .collect();
    let code = Code2::new(&routines);
    let mut next = values(77);
    for &(start, site, dst, src) in &cases {
        let at = (code.0 + site) as u64;
        let original = insertq_bytes(dst, src, 17, 9);
        let rep = Replacement::Insertq { dst, src, len: 17, index: 9 };
        // SAFETY: our routine, which no thread runs.
        assert!(unsafe { replace_now(at, &original, rep) }, "site {site:#x}");
        // SAFETY: our code.
        let now = unsafe { std::slice::from_raw_parts(at as *const u8, original.len()) };
        let call = decode(&now[..5], at);
        assert_eq!(call[0].mnemonic(), Mnemonic::Call);
        assert!(call[0].near_branch_target() >= ready() as u64);
        assert_eq!(find(at).unwrap().state.load(Acquire), DONE);
        for _ in 0..50 {
            let (d, s) = ([next(), next()], [next(), next()]);
            let (d2, s2) = run_routine(code.0 + start, d, s);
            assert_eq!(d2, [crate::console_insn::insertq(d[0], s[0], 17, 9), 0], "site {site:#x}");
            assert_eq!(s2, s);
        }
    }
}

#[test]
fn bytes_that_are_not_the_decoded_ones_are_left_alone() {
    let (routine, site) = insertq_routine(2, 3, 8, 8, 0, 0x100);
    let code = Code2::new(&[(0, routine)]);
    let at = (code.0 + site) as u64;
    let mut wrong = insertq_bytes(2, 3, 8, 8);
    wrong[4] = 9; // another field
    let rep = Replacement::Insertq { dst: 2, src: 3, len: 9, index: 8 };
    // SAFETY: our routine, which no thread runs.
    assert!(!unsafe { replace_now(at, &wrong, rep) });
    // SAFETY: our code.
    let now = unsafe { std::slice::from_raw_parts(at as *const u8, 6) };
    assert_eq!(now, insertq_bytes(2, 3, 8, 8));
    assert_eq!(find(at).unwrap().state.load(Acquire), REFUSED);
    assert!(!resume(at), "left to the emulator");
    // Not tried again.
    // SAFETY: as above.
    assert!(!unsafe { replace(at, &insertq_bytes(2, 3, 8, 8), Replacement::Insertq { dst: 2, src: 3, len: 8, index: 8 }) });
}

/// `monitorx` (RAX: an address), `mwaitx`, `ret`.
const WAIT_ROUTINE: [u8; 7] = [0x0F, 0x01, 0xFA, 0x0F, 0x01, 0xFB, 0xC3];

#[test]
fn the_waits_replaced_run_as_a_nop_and_a_pause() {
    let code = Code2::new(&[(0xFFE, WAIT_ROUTINE.to_vec())]);
    let (monitorx, mwaitx) = ((code.0 + 0xFFE) as u64, (code.0 + 0x1001) as u64);
    // SAFETY: our routine, which no thread runs (the monitorx across the page).
    unsafe {
        assert!(replace_now(monitorx, &WAIT_ROUTINE[..3], Replacement::Monitorx));
        assert!(replace_now(mwaitx, &WAIT_ROUTINE[3..6], Replacement::Mwaitx));
    }
    // SAFETY: our code.
    let now = unsafe { std::slice::from_raw_parts(monitorx as *const u8, 7) };
    assert_eq!(now, [0x0F, 0x1F, 0x00, 0xF3, 0x90, 0x90, 0xC3]);
    // SAFETY: a routine of no arguments, of ours.
    let f: extern "C" fn() = unsafe { std::mem::transmute(monitorx) };
    f();
}

/// A stack walk inside a thunk finds the frame that called it: inside its
/// body (16 bytes of its own, then the return address), at its epilog's
/// `lea`, and at its `ret`.
#[test]
fn a_stack_walk_inside_a_thunk_finds_its_caller() {
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, RtlLookupFunctionEntry, RtlVirtualUnwind};
    let block = ready() as u64;
    // The last slot, which no other test reaches.
    let thunk = block + (THUNKS + (SLOTS - 1) * SLOT) as u64;
    let counter = block + (COUNTERS + (SLOTS - 1) * COUNTER) as u64;
    // SAFETY: a slot of our block that no thread runs.
    unsafe { write_ours(thunk as usize, &super::thunk(thunk, counter, 3, 7, 8, 8).unwrap()).unwrap() };
    let stack = [0u64, 0, 0x7ff6_1234_5678, 0];
    let top = stack.as_ptr() as u64;
    for (pc, rsp, unwound_rsp) in [
        (thunk + 20, top, top + 24),
        (thunk + (RET - EPILOG.len()) as u64, top, top + 24),
        (thunk + RET as u64, top + 16, top + 24),
    ] {
        let mut base = 0;
        // SAFETY: looks up an address of our block, into a local.
        let entry = unsafe { RtlLookupFunctionEntry(pc, &mut base, std::ptr::null_mut()) };
        assert!(!entry.is_null(), "{pc:#x}");
        assert_eq!(base, block);
        // SAFETY: plain data; aligned as the system's contexts are.
        let mut aligned = crate::crash::Aligned16(unsafe { std::mem::zeroed::<CONTEXT>() });
        let ctx = &mut aligned.0;
        ctx.Rip = pc;
        ctx.Rsp = rsp;
        let (mut data, mut frame) = (std::ptr::null_mut(), 0);
        // SAFETY: the entry just found; the context's stack is `stack`, which
        // the unwinder reads.
        unsafe { RtlVirtualUnwind(0, base, pc, entry, ctx, &mut data, &mut frame, std::ptr::null_mut()) };
        assert_eq!(ctx.Rip, 0x7ff6_1234_5678, "{pc:#x}");
        assert_eq!(ctx.Rsp, unwound_rsp, "{pc:#x}");
    }
}

/// The pages of `ranges`' VEH: faults there go to the handler, as the
/// crate's own handler sends them.
static FAULT_PAGES: AtomicU64 = AtomicU64::new(0);
static FAULTS_SEEN: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn handler(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows_sys::Win32::Foundation::EXCEPTION_ILLEGAL_INSTRUCTION;
    // SAFETY: the system's pointers, for the exception being dispatched.
    unsafe {
        let code = (*(*info).ExceptionRecord).ExceptionCode;
        let ctx = &mut *(*info).ContextRecord;
        let pages = FAULT_PAGES.load(Acquire);
        if code == EXCEPTION_ILLEGAL_INSTRUCTION && pages != 0 && (pages..pages + 8192).contains(&ctx.Rip) {
            FAULTS_SEEN.fetch_add(1, Relaxed);
            return crate::console_insn::emulate(ctx);
        }
    }
    0
}

/// On a processor without SSE4a and MONITORX, the whole path: threads run
/// the same `insertq` and waits at once, the first fault replaces each, the
/// others resume or emulate, every answer is the emulator's, and from then
/// on nothing faults.
#[test]
fn threads_that_fault_at_once_all_get_the_right_answer() {
    use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, RemoveVectoredExceptionHandler};
    let (sse4a, monitorx) = host();
    eprintln!("this processor: sse4a {sse4a}, monitorx {monitorx}");
    if sse4a && monitorx {
        return;
    }
    // The insertq across the page (7 bytes from 0xFFD).
    let (routine, site) = insertq_routine(5, 13, 20, 40, 0xF00, 0xFFD);
    let code = Code2::new(&[(0xF00, routine), (0x1800, WAIT_ROUTINE.to_vec())]);
    FAULT_PAGES.store(code.0 as u64, Release);
    // SAFETY: a handler of ours, removed below.
    let veh = unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    assert!(!veh.is_null());
    let wait_at = code.0 + 0x1800;
    // SAFETY: a routine of no arguments, of ours; run only where its waits
    // fault (a processor's own would watch whatever RAX holds).
    let wait: extern "C" fn() = unsafe { std::mem::transmute(wait_at) };
    let threads: Vec<_> = (0..8u64)
        .map(|k| {
            let at = code.0 + 0xF00;
            std::thread::spawn(move || {
                let mut next = values(k + 5);
                for _ in 0..2000 {
                    let (d, s) = ([next(), next()], [next(), next()]);
                    let (d2, s2) = run_routine(at, d, s);
                    assert_eq!(d2, [crate::console_insn::insertq(d[0], s[0], 20, 40), 0]);
                    assert_eq!(s2, s);
                    if !monitorx {
                        wait();
                    }
                }
            })
        })
        .collect();
    let joined: Vec<_> = threads.into_iter().map(|t| t.join()).collect();
    let before = FAULTS_SEEN.load(Relaxed);
    let _ = run_routine(code.0 + 0xF00, [1, 2], [3, 4]);
    if !monitorx {
        wait();
    }
    let after = FAULTS_SEEN.load(Relaxed);
    // SAFETY: the handler added above.
    unsafe { RemoveVectoredExceptionHandler(veh) };
    FAULT_PAGES.store(0, Release);
    assert!(joined.iter().all(|j| j.is_ok()), "a thread failed");
    assert_eq!(after, before, "nothing faults once replaced");
    if !sse4a {
        assert_eq!(find((code.0 + site) as u64).unwrap().state.load(Acquire), DONE);
    }
    if !monitorx {
        assert_eq!(find(wait_at as u64).unwrap().state.load(Acquire), DONE);
        assert_eq!(find(wait_at as u64 + 3).unwrap().state.load(Acquire), DONE);
    }
    eprintln!("faults: {before}, sites resumed: {}", RESUMED.load(Relaxed));
    assert!(before > 0, "the path was taken");
    assert!(before < 8 * 2000 * 3 / 4, "a few faults, not one a run: {before}");
}

/// An `insertq` across a page whose first bytes the handler read before
/// another thread began to replace it, and the rest after that thread wrote
/// the gate: the handler finds the site and resumes, instead of taking the
/// gate (or a mix of old and new bytes) for the instruction.
#[test]
fn a_site_across_a_page_replaced_between_the_handlers_reads_resumes() {
    use crate::console_insn::tests::{BETWEEN, BETWEEN_AT};
    use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;
    let (routine, site) = insertq_routine(11, 12, 6, 3, 0xF00, 0xFFD);
    let code = Code2::new(&[(0xF00, routine)]);
    let at = (code.0 + site) as u64;
    // What another thread does meanwhile: the site taken, its gate written.
    fn another_thread_gates(at: u64) {
        locked(|| claim(at).map(|_| ())).unwrap();
        let mut old = 0;
        // SAFETY: the test's code, made writable for the byte.
        unsafe {
            VirtualProtect(at as _, 1, PAGE_EXECUTE_READWRITE, &mut old);
            (at as *mut u8).write_volatile(GATE);
            VirtualProtect(at as _, 1, old, &mut old);
        }
    }
    *BETWEEN.lock().unwrap() = Some(another_thread_gates);
    BETWEEN_AT.store(at, Release);
    // SAFETY: plain data; aligned as the system's contexts are.
    let mut aligned = crate::crash::Aligned16(unsafe { std::mem::zeroed::<CONTEXT>() });
    let ctx = &mut aligned.0;
    ctx.Rip = at;
    // SAFETY: a context as one faulting at `at` has it.
    let r = unsafe { crate::console_insn::emulate(ctx) };
    BETWEEN_AT.store(0, Release);
    *BETWEEN.lock().unwrap() = None;
    assert_eq!(find(at).map(|s| s.state.load(Acquire)), Some(BUSY), "the step ran");
    assert_eq!(r, -1, "resumed, not left to the caller as an unknown instruction");
    assert_eq!(ctx.Rip, at, "at the same address");
    // SAFETY: the union's registers, untouched.
    assert!(unsafe { ctx.Anonymous.FltSave.XmmRegisters }.iter().all(|x| x.Low == 0 && x.High == 0));
}
