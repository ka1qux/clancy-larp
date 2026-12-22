//! For the tests: what the copy of the executable (`crate::title_exe`)
//! holds, read with the decoder: its functions, their branches, and the
//! instructions that address a range of its data.

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction};

fn u32_at(base: usize, at: usize) -> usize {
    // SAFETY: inside the mapped copy.
    unsafe { ((base + at) as *const u32).read_unaligned() as usize }
}

/// The functions `.pdata` lists: start and end.
pub fn functions(base: usize) -> Vec<(usize, usize)> {
    let optional = u32_at(base, 0x3C) + 24;
    let (at, len) = (u32_at(base, optional + 112 + 3 * 8), u32_at(base, optional + 112 + 3 * 8 + 4));
    (at..at + len).step_by(12).map(|e| (u32_at(base, e), u32_at(base, e + 4))).take_while(|&(b, e)| b != 0 || e != 0).filter(|&(b, e)| e > b).collect()
}

/// Every instruction of every function, with the function's start.
pub fn each(base: usize, mut f: impl FnMut(usize, &Instruction)) {
    for (start, end) in functions(base) {
        // SAFETY: the function's bytes in the copy.
        let code = unsafe { std::slice::from_raw_parts((base + start) as *const u8, end - start) };
        for i in Decoder::with_ip(64, code, start as u64, DecoderOptions::NONE) {
            if i.is_invalid() {
                break;
            }
            f(start, &i);
        }
    }
}

/// What lands strictly inside one of `spans` (start, end, and the one
/// branch from inside it that may land there: a loop's own `jne`): a
/// function's start or end, or a direct branch or call. Only the code of
/// the functions `.pdata` lists is read: leaf functions without an entry
/// there are not (for build 1.0.2.1 a raw search of every branch encoding
/// over `.text` found none; another build is refused by its hash first).
pub fn entered(base: usize, spans: &[(usize, usize, Option<usize>)]) -> Vec<String> {
    let inside = |t: usize| spans.iter().find(|&&(s, e, _)| s < t && t < e);
    let mut found = Vec::new();
    for (b, e) in functions(base) {
        for t in [b, e] {
            if let Some(s) = inside(t) {
                found.push(format!("a function's bound {t:#x} inside {s:x?}"));
            }
        }
    }
    each(base, |_, i| {
        if matches!(i.flow_control(), FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch | FlowControl::Call)
            && let Some(&s) = inside(i.near_branch_target() as usize)
            && s.2 != Some(i.ip() as usize)
        {
            found.push(format!("{:#x} branches to {:#x} inside {s:x?}", i.ip(), i.near_branch_target()));
        }
    });
    found
}

/// The functions with an instruction that addresses `lo..hi` RIP-relative.
pub fn addressing(base: usize, lo: usize, hi: usize) -> Vec<usize> {
    let mut found = Vec::new();
    each(base, |start, i| {
        if i.is_ip_rel_memory_operand() && (lo..hi).contains(&(i.ip_rel_memory_address() as usize)) && found.last() != Some(&start) {
            found.push(start);
        }
    });
    found
}

/// The `jne` of every loop in the code that adds or takes away the count's
/// step by `lock cmpxchg` (as `super::cas::is_loop` reads it).
pub fn cas_loops(base: usize) -> Vec<usize> {
    let mut found = Vec::new();
    each(base, |_, i| {
        if i.mnemonic() == iced_x86::Mnemonic::Cmpxchg && i.has_lock_prefix() {
            for back in [8usize, 9] {
                let lea = i.ip() as usize - back;
                // SAFETY: inside the copy's code.
                let bytes = unsafe { std::slice::from_raw_parts((base + lea) as *const u8, 40) };
                let core: Vec<Instruction> = Decoder::with_ip(64, bytes, lea as u64, DecoderOptions::NONE).into_iter().take(6).collect();
                if core.len() == 6 && core[2].ip() == i.ip() {
                    let end = core[5].next_ip() as usize;
                    if super::cas::is_loop(lea, &bytes[..end - lea]) {
                        found.push(core[5].ip() as usize);
                    }
                }
            }
        }
    });
    found.sort_unstable();
    found
}
