//! Console instructions replaced where they first fault, on a processor that
//! lacks them (`CLANCY_CONSOLE_INSN_PATCH`, on unless `0` / `off`).
//!
//! `crate::console_insn` does the work of an instruction of the console's
//! processor that this one lacks in an exception, at every execution. Three
//! of them sit in code the title runs all through a frame: SSE4a's
//! `insertq`, and `monitorx` / `mwaitx` in its waits. Here, the first time
//! one faults at an address, the instruction there is replaced by code that
//! does the same without an exception:
//!
//! - `insertq xmm, xmm, len, index` (the immediate form, 6 or 7 bytes)
//!   becomes a 5-byte `call` to a thunk of SSE2 code, and a nop over the
//!   rest. The thunk leaves what the emulator leaves: the field of the
//!   destination's low quadword replaced by the source's low bits, its high
//!   quadword cleared, every other register (the upper halves of the YMM
//!   registers among them: legacy SSE encodings keep them, as `insertq`
//!   does) and the flags as they were. The register form (4 or 5 bytes, its
//!   field in the source's high quadword) and a field that runs past bit 63
//!   stay emulated.
//! - `monitorx` becomes a nop of its length; `mwaitx`, `pause` and a nop.
//!   That is what the emulator did: the wait is a hint, which the processor
//!   may end at once, and the caller's loop tests its condition again.
//!
//! A site is replaced only where it faults: the address is the start of an
//! instruction the processor ran, never one a scan of bytes guessed. Its
//! bytes are those the emulator decoded, read again and compared before
//! anything is written, and its pages must be executable code.
//!
//! Other threads may run the same code while it changes, and the instruction
//! may cross an 8- or 16-byte boundary, or a page. So no store has to hold
//! it whole: its first byte becomes `06` (invalid in 64-bit mode, so a
//! thread that runs it faults as on the old instruction), every processor
//! running a thread of the process is serialised (`FlushProcessWriteBuffers`
//! interrupts each), the other bytes are written, the processors serialised
//! again, then the first byte is written. A thread fetches the old
//! instruction, the `06` or the new one, never a mix; one that faulted on
//! the old or on the `06` finds the site in the table ([`resume`]) and goes
//! on at the same address, where it runs what is there by then. This is the
//! order Intel's manual asks for code that other processors may be running.
//!
//! A thunk has unwind data, so a stack walk that stops inside one (an
//! exception, a profiler, a crash report) finds the title's frame. Its runs
//! are counted in memory of ours, without a lock (two threads at once may
//! count one): the faults avoided, at least.
//!
//! Nothing changes on a processor that has the instruction: it never
//! faults there.

use anyhow::{Result, bail};
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    FlushInstructionCache, IMAGE_RUNTIME_FUNCTION_ENTRY, RtlAddFunctionTable,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::Threading::{FlushProcessWriteBuffers, GetCurrentProcess};

/// The switch.
const SWITCH: &str = "CLANCY_CONSOLE_INSN_PATCH";
/// The seconds between the counts in the log (`0` / `off`: none).
const REPORT_SWITCH: &str = "CLANCY_LOG_CONSOLE_FAULTS";
const REPORT_SECONDS: u64 = 60;

/// What a faulting instruction becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Replacement {
    /// `insertq xmm<dst>, xmm<src>, len, index`: a call to a thunk.
    Insertq { dst: u8, src: u8, len: u8, index: u8 },
    /// `monitorx`: a nop of its length.
    Monitorx,
    /// `mwaitx`: `pause`, and a nop over the rest.
    Mwaitx,
}

/// The kinds replaced, as [`Replacement::kind`] numbers them.
const KINDS: [&str; 3] = ["insertq", "monitorx", "mwaitx"];

impl Replacement {
    fn kind(self) -> usize {
        match self {
            Replacement::Insertq { .. } => 0,
            Replacement::Monitorx => 1,
            Replacement::Mwaitx => 2,
        }
    }
}

/// The first byte while a site changes: `push es`, invalid in 64-bit mode.
const GATE: u8 = 0x06;
/// The longest an instruction is.
const MAX_LEN: usize = 15;

/// Fills `out` with nops, as few as can be.
fn nops(out: &mut [u8]) {
    const NOP: [&[u8]; 9] = [
        &[0x90],
        &[0x66, 0x90],
        &[0x0F, 0x1F, 0x00],
        &[0x0F, 0x1F, 0x40, 0x00],
        &[0x0F, 0x1F, 0x44, 0x00, 0x00],
        &[0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00],
        &[0x0F, 0x1F, 0x80, 0, 0, 0, 0],
        &[0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0],
        &[0x66, 0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0],
    ];
    let mut rest = out;
    while !rest.is_empty() {
        let n = rest.len().min(NOP.len());
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(n);
        head.copy_from_slice(NOP[n - 1]);
        rest = tail;
    }
}

/// The bytes that take the place of the `len`-byte instruction at `at`; for
/// `insertq` a call to the thunk at `thunk`. None when they do not fit in
/// its bytes or the thunk is out of a call's reach.
fn site_bytes(rep: Replacement, at: u64, len: usize, thunk: u64) -> Option<[u8; MAX_LEN]> {
    if !(1..=MAX_LEN).contains(&len) {
        return None;
    }
    let mut b = [0u8; MAX_LEN];
    match rep {
        Replacement::Insertq { .. } => {
            if len < 5 {
                return None;
            }
            let rel = i32::try_from(i128::from(thunk) - (i128::from(at) + 5)).ok()?;
            b[0] = 0xE8;
            b[1..5].copy_from_slice(&rel.to_le_bytes());
            nops(&mut b[5..len]);
        }
        Replacement::Monitorx => nops(&mut b[..len]),
        Replacement::Mwaitx => {
            if len < 2 {
                return None;
            }
            b[..2].copy_from_slice(&[0xF3, 0x90]);
            nops(&mut b[2..len]);
        }
    }
    Some(b)
}

/// The room a thunk takes: its code, its two constants.
const SLOT: usize = 128;
/// Where a thunk's `ret` is. The code before it is one function to the
/// unwinder (16 bytes allocated by its 5-byte prolog), the `ret` another
/// (nothing to undo).
const RET: usize = 88;
/// Where a thunk's constants are, 16-byte aligned as SSE memory operands
/// must be: the bits of the destination kept, and the count's step.
const KEEP: usize = 96;
const ONE: usize = 112;
/// `lea rsp, [rsp - 16]` and `lea rsp, [rsp + 16]`: the stack pointer
/// moved without touching the flags.
const PROLOG: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0xF0];
const EPILOG: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0x10];
/// The unwind data of a thunk's code before its `ret` (version 1, a 5-byte
/// prolog, one code: 16 bytes allocated at its end, `UWOP_ALLOC_SMALL`,
/// padded to an even count) and of its `ret` (none).
const UNWIND_BODY: [u8; 8] = [0x01, 5, 1, 0, 5, 0x12, 0, 0];
const UNWIND_RET: [u8; 4] = [0x01, 0, 0, 0];

/// Machine code being written at a known address.
struct Code {
    bytes: [u8; SLOT],
    len: usize,
    /// The address of `bytes[0]`.
    at: u64,
}

impl Code {
    fn push(&mut self, bytes: &[u8]) -> Option<()> {
        self.bytes.get_mut(self.len..self.len + bytes.len())?.copy_from_slice(bytes);
        self.len += bytes.len();
        Some(())
    }

    /// A REX prefix if a register number needs one: `reg` in ModRM.reg,
    /// `rm` in ModRM.rm.
    fn rex(&mut self, reg: u8, rm: u8) -> Option<()> {
        let rex = 0x40 | (reg >> 3) << 2 | rm >> 3;
        if rex != 0x40 { self.push(&[rex]) } else { Some(()) }
    }

    /// `prefix 0F op` on two XMM registers.
    fn regs(&mut self, prefix: u8, op: u8, reg: u8, rm: u8) -> Option<()> {
        self.push(&[prefix])?;
        self.rex(reg, rm)?;
        self.push(&[0x0F, op, 0xC0 | (reg & 7) << 3 | (rm & 7)])
    }

    /// `prefix 0F op` on an XMM register and the memory at `target`
    /// (RIP-relative).
    fn rip(&mut self, prefix: u8, op: u8, reg: u8, target: u64) -> Option<()> {
        self.push(&[prefix])?;
        self.rex(reg, 0)?;
        self.push(&[0x0F, op, (reg & 7) << 3 | 5])?;
        let end = i128::from(self.at) + self.len as i128 + 4;
        let disp = i32::try_from(i128::from(target) - end).ok()?;
        self.push(&disp.to_le_bytes())
    }

    /// `prefix 0F op` on an XMM register and `[rsp]`.
    fn stack(&mut self, prefix: u8, op: u8, reg: u8) -> Option<()> {
        self.push(&[prefix])?;
        self.rex(reg, 0)?;
        self.push(&[0x0F, op, (reg & 7) << 3 | 4, 0x24])
    }

    /// `psllq` (`ext` 6) or `psrlq` (2) of an XMM register by `by`.
    fn shift(&mut self, ext: u8, reg: u8, by: u8) -> Option<()> {
        self.push(&[0x66])?;
        self.rex(0, reg)?;
        self.push(&[0x0F, 0x73, 0xC0 | ext << 3 | (reg & 7), by])
    }
}

/// The scratch register of a thunk: a volatile one (XMM0 to XMM5) that is
/// neither `dst` nor `src`, so that no unwind data has to say where a
/// non-volatile one was kept.
fn scratch(dst: u8, src: u8) -> u8 {
    (0..6).find(|&r| r != dst && r != src).unwrap_or(0)
}

/// The thunk at `at` for `insertq xmm<dst>, xmm<src>, len, index`, which
/// counts its runs at `counter` (8 bytes of ours):
///
/// ```text
/// lea rsp, [rsp - 16]; movdqu [rsp], xmmT       ; T: scratch
/// movq xmmT, [counter]; paddq xmmT, [one]; movq [counter], xmmT
/// movq xmmT, xmmSRC                             ; the low quadword, the high one cleared
/// psllq xmmT, 64 - len; psrlq xmmT, 64 - len - index
/// pand xmmDST, [keep]; por xmmDST, xmmT         ; keep: the bits outside the field
/// movdqu xmmT, [rsp]; nops; lea rsp, [rsp + 16]; ret
/// ```
///
/// None for a field that runs past bit 63, or a register past XMM15.
fn thunk(at: u64, counter: u64, dst: u8, src: u8, len: u8, index: u8) -> Option<[u8; SLOT]> {
    let len = match len & 63 {
        0 => 64,
        n => n,
    };
    let index = index & 63;
    if dst > 15 || src > 15 || len + index > 64 {
        return None;
    }
    let t = scratch(dst, src);
    let mut c = Code { bytes: [0xCC; SLOT], len: 0, at };
    c.push(&PROLOG)?;
    c.stack(0xF3, 0x7F, t)?; // movdqu [rsp], xmmT
    c.rip(0xF3, 0x7E, t, counter)?; // movq xmmT, [counter]
    c.rip(0x66, 0xD4, t, at + ONE as u64)?; // paddq xmmT, [one]
    c.rip(0x66, 0xD6, t, counter)?; // movq [counter], xmmT
    c.regs(0xF3, 0x7E, t, src)?; // movq xmmT, xmmSRC
    c.shift(6, t, 64 - len)?; // psllq
    c.shift(2, t, 64 - len - index)?; // psrlq
    c.rip(0x66, 0xDB, dst, at + KEEP as u64)?; // pand xmmDST, [keep]
    c.regs(0x66, 0xEB, dst, t)?; // por xmmDST, xmmT
    c.stack(0xF3, 0x6F, t)?; // movdqu xmmT, [rsp]
    let pad = (RET - EPILOG.len()).checked_sub(c.len)?;
    let mut fill = [0u8; RET];
    nops(&mut fill[..pad]);
    c.push(&fill[..pad])?;
    c.push(&EPILOG)?;
    c.push(&[0xC3])?;
    let field = if len == 64 { u64::MAX } else { ((1u64 << len) - 1) << index };
    c.bytes[KEEP..KEEP + 8].copy_from_slice(&(!field).to_le_bytes());
    c.bytes[KEEP + 8..KEEP + 16].copy_from_slice(&0u64.to_le_bytes());
    c.bytes[ONE..ONE + 8].copy_from_slice(&1u64.to_le_bytes());
    c.bytes[ONE + 8..ONE + 16].copy_from_slice(&0u64.to_le_bytes());
    Some(c.bytes)
}

/// The block of thunks: a header (the unwind data and the function table),
/// the thunks, then their counters, one cache line each.
const SLOTS: usize = 256;
const HEADER: usize = 0x2000;
const THUNKS: usize = HEADER;
const COUNTERS: usize = THUNKS + SLOTS * SLOT;
const COUNTER: usize = 64;
const BLOCK_LEN: usize = COUNTERS + SLOTS * COUNTER;
/// In the header: the two unwind records, then the table.
const UNWIND_BODY_AT: usize = 0;
const UNWIND_RET_AT: usize = 8;
const TABLE_AT: usize = 16;

/// The function table of the block: for each thunk, its code before the
/// `ret`, then its `ret`.
fn function_table() -> Vec<IMAGE_RUNTIME_FUNCTION_ENTRY> {
    let mut table = Vec::with_capacity(2 * SLOTS);
    for slot in 0..SLOTS {
        let start = (THUNKS + slot * SLOT) as u32;
        let ret = start + RET as u32;
        for (begin, end, unwind) in [(start, ret, UNWIND_BODY_AT), (ret, ret + 1, UNWIND_RET_AT)] {
            let mut entry = IMAGE_RUNTIME_FUNCTION_ENTRY { BeginAddress: begin, EndAddress: end, ..Default::default() };
            entry.Anonymous.UnwindInfoAddress = unwind as u32;
            table.push(entry);
        }
    }
    table
}

/// The block's address (0: none), and its next free thunk.
static BLOCK: AtomicUsize = AtomicUsize::new(0);
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);
/// What is replaced: `insertq`; `monitorx` and `mwaitx`.
static INSERTQ: AtomicBool = AtomicBool::new(false);
static WAITS: AtomicBool = AtomicBool::new(false);

/// The sites tried, by address: open addressing, only added to, by one
/// thread at a time (under `crate::console_insn::REPLACING`).
struct Site {
    /// 0: free.
    at: AtomicU64,
    state: AtomicU8,
}
/// A site's state: being replaced, replaced, left emulated.
const BUSY: u8 = 1;
const DONE: u8 = 2;
const REFUSED: u8 = 3;
const TABLE: usize = 1024;
/// At most half the table taken, so that a search ends soon.
const MOST_SITES: usize = TABLE / 2;
static SITES: [Site; TABLE] = [const { Site { at: AtomicU64::new(0), state: AtomicU8::new(0) } }; TABLE];
static SITES_USED: AtomicUsize = AtomicUsize::new(0);
/// A site is in the table: [`resume`] has something to look for.
static ANY: AtomicBool = AtomicBool::new(false);

/// Counts: sites replaced by kind, left emulated, and faults on a site
/// being (or already) replaced.
static REPLACED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LEFT: AtomicU64 = AtomicU64::new(0);
static RESUMED: AtomicU64 = AtomicU64::new(0);

/// The table's slots for `at`, in the order searched.
fn probe(at: u64) -> impl Iterator<Item = &'static Site> {
    let start = (at.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 54) as usize;
    (0..TABLE).map(move |k| &SITES[(start + k) % TABLE])
}

fn find(at: u64) -> Option<&'static Site> {
    for site in probe(at) {
        match site.at.load(Acquire) {
            0 => return None,
            a if a == at => return Some(site),
            _ => {}
        }
    }
    None
}

/// A free slot of the table taken for `at`, as being replaced. Only under
/// the lock.
fn claim(at: u64) -> Option<&'static Site> {
    if SITES_USED.load(Relaxed) >= MOST_SITES {
        return None;
    }
    let site = probe(at).find(|s| s.at.load(Relaxed) == 0)?;
    site.state.store(BUSY, Relaxed);
    site.at.store(at, Release);
    SITES_USED.fetch_add(1, Relaxed);
    ANY.store(true, Release);
    Some(site)
}

/// Whether a thread that faulted at `at` is to go on there unchanged: the
/// site is being replaced or was (its fault was on the old instruction or
/// on the gate, and what is there now does the work). Called by the
/// handler after it read the bytes at `at`: the bytes never go back, so a
/// site not found here faulted on the bytes read.
pub(crate) fn resume(at: u64) -> bool {
    if !ANY.load(Acquire) {
        return false;
    }
    match find(at).map(|s| s.state.load(Acquire)) {
        Some(BUSY) => {
            RESUMED.fetch_add(1, Relaxed);
            std::hint::spin_loop();
            true
        }
        Some(DONE) => {
            RESUMED.fetch_add(1, Relaxed);
            true
        }
        _ => false,
    }
}

/// Replaces the instruction at `at`, whose bytes the handler read and
/// decoded as `original`, by `rep`. True when it did: the faulting thread
/// goes on at `at`, where the new code now does the work. False when it
/// was not asked, another thread is replacing one, or it cannot be done:
/// the instruction is as it was, and the caller does its work.
///
/// # Safety
/// `at` is where an instruction faulted, and `original` its bytes.
pub(crate) unsafe fn replace(at: u64, original: &[u8], rep: Replacement) -> bool {
    let on = match rep {
        Replacement::Insertq { .. } => &INSERTQ,
        Replacement::Monitorx | Replacement::Mwaitx => &WAITS,
    };
    if !on.load(Relaxed) || find(at).is_some() {
        return false;
    }
    // One thread changes code at a time, so that each gives a page back the
    // protection it found; another that faults meanwhile emulates.
    if crate::console_insn::REPLACING.swap(true, Acquire) {
        return false;
    }
    // Another thread may have tried it since the look above.
    let site = if find(at).is_some() { None } else { claim(at) };
    let outcome = site.map(|site| {
        // SAFETY: forwarded from the caller.
        let result = unsafe { write_site(at, original, rep) };
        site.state.store(if result.is_ok() { DONE } else { REFUSED }, Release);
        result
    });
    crate::console_insn::REPLACING.store(false, Release);
    let name = KINDS[rep.kind()];
    match outcome {
        Some(Ok(())) => {
            REPLACED[rep.kind()].fetch_add(1, Relaxed);
            tracing::debug!(at = format_args!("{at:#x}"), "console instructions: {name} replaced");
            true
        }
        Some(Err(why)) => {
            LEFT.fetch_add(1, Relaxed);
            tracing::info!("console instructions: the {name} at {at:#x} stays emulated: {why}");
            false
        }
        None => false,
    }
}

/// Writes `rep` over `original` at `at` (see the module).
///
/// # Safety
/// As [`replace`], under its lock.
unsafe fn write_site(at: u64, original: &[u8], rep: Replacement) -> Result<(), &'static str> {
    let len = original.len();
    let thunk_at = match rep {
        Replacement::Insertq { dst, src, len: bits, index } => {
            let block = BLOCK.load(Acquire);
            let slot = NEXT_SLOT.load(Relaxed);
            if block == 0 {
                return Err("no block of thunks");
            }
            if slot >= SLOTS {
                return Err("the block of thunks is full");
            }
            let thunk_at = (block + THUNKS + slot * SLOT) as u64;
            if site_bytes(rep, at, len, thunk_at).is_none() {
                return Err("the thunks are out of a call's reach");
            }
            let counter = (block + COUNTERS + slot * COUNTER) as u64;
            let code = thunk(thunk_at, counter, dst, src, bits, index).ok_or("a field past bit 63")?;
            // SAFETY: a free slot of our block.
            unsafe { write_ours(thunk_at as usize, &code)? };
            NEXT_SLOT.store(slot + 1, Relaxed);
            thunk_at
        }
        Replacement::Monitorx | Replacement::Mwaitx => 0,
    };
    let new = site_bytes(rep, at, len, thunk_at).ok_or("no room for its replacement")?;
    let pages = pages_of(at, len);
    if !pages.iter().flatten().all(|&page| executable(page)) {
        return Err("not executable code");
    }
    // SAFETY: the instruction's bytes, in pages just found committed.
    let found = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
    if found != original {
        return Err("its bytes changed");
    }
    let mut old = [0u32; 2];
    for (k, page) in pages.iter().enumerate() {
        let Some(page) = page else { continue };
        // SAFETY: a page of code, made writable while executable.
        if unsafe { VirtualProtect(*page as _, 1, PAGE_EXECUTE_READWRITE, &mut old[k]) } == 0 {
            // SAFETY: the pages changed before, given back.
            unsafe { give_back(&pages[..k], &old) };
            return Err("its page cannot be written");
        }
    }
    // SAFETY: the pages are writable; each byte is written once, and the
    // processors running our threads are serialised between the steps (see
    // the module).
    let gated = unsafe {
        let first = AtomicU8::from_ptr(at as *mut u8);
        let gated = first.compare_exchange(original[0], GATE, Release, Relaxed).is_ok();
        if gated {
            FlushProcessWriteBuffers();
            for (k, &b) in new.iter().enumerate().take(len).skip(1) {
                AtomicU8::from_ptr((at + k as u64) as *mut u8).store(b, Relaxed);
            }
            FlushProcessWriteBuffers();
            first.store(new[0], Release);
            FlushProcessWriteBuffers();
            FlushInstructionCache(GetCurrentProcess(), at as _, len);
        }
        give_back(&pages, &old);
        gated
    };
    if gated { Ok(()) } else { Err("its bytes changed") }
}

/// The pages the `len` bytes at `at` lie in: one, or two.
fn pages_of(at: u64, len: usize) -> [Option<u64>; 2] {
    let first = at & !0xFFF;
    let last = (at + len.max(1) as u64 - 1) & !0xFFF;
    [Some(first), (last != first).then_some(last)]
}

/// Gives the pages their protection back.
///
/// # Safety
/// The pages, and the protections they had.
unsafe fn give_back(pages: &[Option<u64>], old: &[u32; 2]) {
    for (k, page) in pages.iter().enumerate() {
        if let Some(page) = page {
            let mut was = 0;
            // SAFETY: the caller's page, given what it had.
            unsafe { VirtualProtect(*page as _, 1, old[k], &mut was) };
        }
    }
}

/// Whether the page at `page` is committed executable code.
fn executable(page: u64) -> bool {
    // SAFETY: plain data, which VirtualQuery fills.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
    // SAFETY: asks about an address, into a local.
    let asked = unsafe { VirtualQuery(page as *const _, &mut info, size) } != 0;
    let code = [PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY];
    asked && info.State == MEM_COMMIT && info.Protect & PAGE_GUARD == 0 && code.contains(&(info.Protect & 0xFF))
}

/// Writes a thunk into its slot of our block; the page stays executable
/// while it changes (other thunks in it may be running).
///
/// # Safety
/// `at` is a free slot of the block.
unsafe fn write_ours(at: usize, code: &[u8]) -> Result<(), &'static str> {
    let mut old = 0;
    // SAFETY: our block.
    unsafe {
        if VirtualProtect(at as _, code.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err("the block of thunks cannot be written");
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
        VirtualProtect(at as _, code.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at as _, code.len());
    }
    Ok(())
}

/// Makes the block of thunks within a call's reach of `[base, base + size)`:
/// the header and the empty thunks executable, the counters writable, the
/// table given to the unwinder.
fn make_block(base: usize, size: usize) -> Result<usize> {
    let block = crate::tls::near_block(base, size, BLOCK_LEN)? as usize;
    let table = function_table();
    // SAFETY: our fresh writable block, laid out as the constants say.
    unsafe {
        let at = |offset: usize| (block + offset) as *mut u8;
        std::ptr::copy_nonoverlapping(UNWIND_BODY.as_ptr(), at(UNWIND_BODY_AT), UNWIND_BODY.len());
        std::ptr::copy_nonoverlapping(UNWIND_RET.as_ptr(), at(UNWIND_RET_AT), UNWIND_RET.len());
        std::ptr::copy_nonoverlapping(table.as_ptr(), at(TABLE_AT).cast(), table.len());
        std::ptr::write_bytes(at(THUNKS), 0xCC, SLOTS * SLOT);
        let mut old = 0;
        if VirtualProtect(block as _, COUNTERS, PAGE_EXECUTE_READ, &mut old) == 0 {
            bail!("VirtualProtect(thunks) failed: {}", std::io::Error::last_os_error());
        }
        FlushInstructionCache(GetCurrentProcess(), block as _, COUNTERS);
        if !RtlAddFunctionTable(at(TABLE_AT).cast(), table.len() as u32, block as u64) {
            tracing::warn!("console instructions: the thunks' unwind data was refused; a stack walk inside one stops there");
        }
    }
    Ok(block)
}

/// The runs of the thunks made: faults avoided, at least (counted without a
/// lock).
fn thunk_runs() -> u64 {
    let block = BLOCK.load(Acquire);
    if block == 0 {
        return 0;
    }
    (0..NEXT_SLOT.load(Relaxed).min(SLOTS))
        .map(|slot| {
            // SAFETY: a counter of our block, aligned, which the thunks write.
            unsafe { AtomicU64::from_ptr((block + COUNTERS + slot * COUNTER) as *mut u64) }.load(Relaxed)
        })
        .sum()
}

/// Whether the host has SSE4a and MONITORX (CPUID 8000_0001h ECX bits 6
/// and 29).
fn host() -> (bool, bool) {
    use std::arch::x86_64::__cpuid;
    // The leaf is asked only where the extended range reaches it.
    let ecx = if __cpuid(0x8000_0000).eax >= 0x8000_0001 { __cpuid(0x8000_0001).ecx } else { 0 };
    (ecx & 1 << 6 != 0, ecx & 1 << 29 != 0)
}

/// What [`install`] turned on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub insertq: bool,
    pub waits: bool,
    /// Why `insertq` stays emulated on a host without it.
    pub insertq_refused: Option<String>,
}

/// Turns the replacement on for what the host lacks, unless
/// `CLANCY_CONSOLE_INSN_PATCH` is `0` / `off`; for `insertq`, the block of
/// thunks is made within a call's reach of the image at `[base, base +
/// size)`. Before the title runs.
pub fn install(base: usize, size: usize) -> Installed {
    let asked = std::env::var(SWITCH)
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .is_none_or(|v| v != "0" && v != "off");
    let (sse4a, monitorx) = host();
    let mut done = Installed::default();
    if !asked {
        return done;
    }
    done.waits = !monitorx;
    WAITS.store(done.waits, Relaxed);
    if !sse4a {
        match make_block(base, size) {
            Ok(block) => {
                BLOCK.store(block, Release);
                INSERTQ.store(true, Relaxed);
                done.insertq = true;
            }
            Err(e) => done.insertq_refused = Some(e.to_string()),
        }
    }
    done
}

/// The counts of the console instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    /// Faults handled, by kind.
    pub faults: [(&'static str, u64); 10],
    /// Sites replaced, by [`KINDS`].
    pub replaced: [u64; 3],
    /// Sites left emulated.
    pub left: u64,
    /// Faults on a site being (or already) replaced.
    pub resumed: u64,
    /// Runs of the `insertq` thunks: faults avoided, at least.
    pub avoided: u64,
}

pub fn counts() -> Counts {
    Counts {
        faults: crate::console_insn::faults(),
        replaced: REPLACED.each_ref().map(|n| n.load(Relaxed)),
        left: LEFT.load(Relaxed),
        resumed: RESUMED.load(Relaxed),
        avoided: thunk_runs(),
    }
}

/// The log line of the counts from `before` to `now`, `secs` apart; None
/// when nothing moved.
fn describe(before: &Counts, now: &Counts, secs: f64) -> Option<String> {
    if now == before {
        return None;
    }
    let rate = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs.max(0.001);
    let faults: Vec<String> = now
        .faults
        .iter()
        .zip(&before.faults)
        .filter(|(n, b)| n.1 > b.1)
        .map(|(n, b)| format!("{} {:.0}", n.0, rate(b.1, n.1)))
        .collect();
    let faults = if faults.is_empty() { "none".to_owned() } else { faults.join(", ") };
    let [insertq, monitorx, mwaitx] = now.replaced;
    Some(format!(
        "{secs:.0} s: faults a second: {faults}; sites replaced: insertq {insertq}, monitorx {monitorx}, mwaitx {mwaitx}, left emulated {}; \
         insertq runs without a fault {} ({:.0} a second); faults on a replaced site {}",
        now.left,
        now.avoided,
        rate(before.avoided, now.avoided),
        now.resumed,
    ))
}

/// Logs the counts every `CLANCY_LOG_CONSOLE_FAULTS` seconds (60 unless
/// set; `0` / `off`: never) when they moved, on a thread of its own.
pub fn start_report() {
    let secs = match std::env::var(REPORT_SWITCH).map(|v| v.trim().to_ascii_lowercase()) {
        Ok(v) if v == "0" || v == "off" => return,
        Ok(v) => v.parse::<u64>().ok().filter(|&s| s > 0).unwrap_or(REPORT_SECONDS),
        Err(_) => REPORT_SECONDS,
    };
    let spawned = std::thread::Builder::new().name("console instructions".into()).spawn(move || {
        let mut before = counts();
        let mut since = std::time::Instant::now();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            let now = counts();
            if let Some(line) = describe(&before, &now, since.elapsed().as_secs_f64()) {
                tracing::info!("console instructions: {line}");
            }
            before = now;
            since = std::time::Instant::now();
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("console instructions: no thread for the counts: {e}");
    }
}

#[cfg(test)]
mod tests;
