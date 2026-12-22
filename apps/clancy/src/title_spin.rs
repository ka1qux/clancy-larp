//! Spinning and contention in four hot places of the title's own code,
//! build 1.0.2.1 only (`CLANCY_TITLE_SPIN`, all four on by default since
//! 2.0; `0` leaves the title's code as it is). Each place is compared byte for byte with what was read in
//! the executable first and left as it is, with a line in the log, when
//! anything differs; each goes in on its own.
//!
//! - `lock`: the title's recursive lock (`+0x4B40`). While another thread
//!   holds it, its spin (`+0x4B8A..+0x4BAB`) tries a locked exchange on the
//!   owner word on every turn, so every waiting core takes the cache line
//!   for itself, and calls a leaf that only pauses between turns. Here the
//!   spin is a jump to code of ours that reads the owner word first and
//!   tries the exchange only when it reads the lock free, pauses in line,
//!   and turns at most [`LOCK_SPIN_MOST`] times (the title's locks ask for
//!   1000) before the title's own slow wait (`+0x4BAB`). The function's
//!   entry, its reading of the thread, its slow wait and its store of the
//!   count keep their bytes, and the registers they read are left as the
//!   title's spin leaves them.
//! - `pop`: the take of the title's job queue of 2048 places (`+0x4D9DA60`)
//!   tries again at once when another thread took the place first or the
//!   place is not filled yet. Rewritten in its own 80 bytes with a `pause`
//!   before each new try; the order and every answer are the title's.
//! - `heap`: the title's frame heap (`+0x31E30`) divides twice in 64 bits
//!   (the least common multiple of two alignments) and once or twice more
//!   (the alignment of the offset) on every allocation. Here the multiple
//!   is found without a division for the alignments the title uses (powers
//!   of two and 0x30), the offset with a mask for a power of two, and the
//!   heap's state word moves by the same locked exchange the title makes;
//!   what does not fit, or anything unusual, goes to the title's function,
//!   which deals with it as it always did.
//! - `bit`: the setting of a streaming bit (`+0x4D9EDF0`) is a locked `or`
//!   every time, though the bit is nearly always set already, and so every
//!   caller takes the cache line for itself. Rewritten in its own 96 bytes
//!   to read first and lock only when the bit is clear, with `mfence` after
//!   either way, so that the caller keeps the full barrier the locked `or`
//!   gave it. A set bit stays set, a clear one is set atomically as before.
//!
//! - `CLANCY_TITLE_DIV`, apart from the four (its own switch, on by default
//!   on a weak processor only, `clancy_core::processors::weak`): an upload
//!   of the title's (`+0x4D9F200`) divides its size by four with a 64-bit
//!   `div`, the divisor read from a constant table through a call every
//!   time. Here the quotient is a shift and the remainder a mask, the
//!   registers left as the `div` leaves them ([`div`]).
//!
//! Measured: with `CLANCY_AB=<seconds>,CLANCY_TITLE_SPIN` the parts asked
//! (all four when the variable is unset) turn on and off by phases in one
//! run. Then `lock`, `pop` and `bit` are placed as code of ours that reads
//! the phase's bit and runs the new code or the title's as it was, so both
//! sides go the same way in; `heap` calls the title's function when off,
//! which costs that side the detour's few instructions.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_TITLE_SPIN";

/// The most turns the lock spins before the title's slow wait, whatever the
/// lock's own count (`[lock+0x1C]`).
const LOCK_SPIN_MOST: u32 = 1024;
/// The owner word of a free lock.
const LOCK_FREE: u64 = 0xFFFF_FFFF_0000_0000;

/// The spin, RSI the lock, R15 the owner word wanted, EBP the lock's count:
/// `test ebp, ebp; je slow; mov r14, FREE; spin: mov rax, r14; lock cmpxchg
/// [rsi], r15; je acquired; call pause; dec ebp; jne spin`.
const LOCK_SPIN_AT: usize = 0x4B8A;
const LOCK_SPIN: [u8; 33] = [
    0x85, 0xED, 0x74, 0x1D, 0x49, 0xBE, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x4C, 0x89, 0xF0, 0xF0, 0x4C, 0x0F, 0xB1, 0x3E, 0x74,
    0x3D, 0xE8, 0x79, 0x6A, 0xF4, 0x04, 0xFF, 0xCD, 0x75, 0xED,
];
/// Where the spin goes on: the slow wait when it ran out (`mov r14, FREE;
/// cmp rbx, r14`, so R14 and RAX are set again before they are read), the
/// count's store when it took the lock (`mov dword [rsi+10h], 1`).
const LOCK_SLOW: usize = 0x4BAB;
const LOCK_SLOW_BYTES: [u8; 13] = [0x49, 0xBE, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x4C, 0x39, 0xF3];
const LOCK_ACQUIRED: usize = 0x4BDF;
const LOCK_ACQUIRED_BYTES: [u8; 7] = [0xC7, 0x46, 0x10, 0x01, 0x00, 0x00, 0x00];
/// The leaf the spin calls between turns: `pause; ret`.
const PAUSE_LEAF: usize = 0x4F4_B620;
const PAUSE_LEAF_BYTES: [u8; 3] = [0xF3, 0x90, 0xC3];

/// The take of the queue of 2048 places, and the `int3`s after it up to the
/// lock's release (`+0x4D9DAB0`).
const POP_AT: usize = 0x4D9_DA60;
const POP: [u8; 80] = [
    0x8B, 0x41, 0x04, 0x41, 0x89, 0xC0, 0x89, 0xC2, 0x41, 0x81, 0xE0, 0xFF, 0x07, 0x00, 0x00, 0x8D, 0x42, 0x01, 0x46, 0x8B, 0x4C, 0x81, 0x08,
    0x41, 0x39, 0xC1, 0x75, 0x20, 0x89, 0xD0, 0xF0, 0x44, 0x0F, 0xB1, 0x49, 0x04, 0x39, 0xC2, 0x75, 0xDB, 0x4A, 0x8B, 0x84, 0xC1, 0x08, 0x20,
    0x00, 0x00, 0x81, 0xC2, 0x00, 0x08, 0x00, 0x00, 0x42, 0x89, 0x54, 0x81, 0x08, 0xC3, 0x79, 0xC2, 0x31, 0xC0, 0xC3, 0xCC, 0xCC, 0xCC, 0xCC,
    0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];
/// The same take, its two new tries after a `pause`:
/// ```text
/// 00 reload:  mov eax, [rcx+4]
/// 03 retry:   mov r8d, eax; mov edx, eax; and r8d, 7FFh; lea eax, [rdx+1]
/// 12          mov r9d, [rcx+r8*4+8]; cmp r9d, eax; jne unready
/// 1C          mov eax, edx; lock cmpxchg [rcx+4], r9d; cmp edx, eax; jne lost
/// 28          mov rax, [rcx+r8*8+2008h]; add edx, 800h; mov [rcx+r8*4+8], edx; ret
/// 3C unready: js empty; pause; jmp reload
/// 42 lost:    pause; jmp retry        ; EAX holds what the exchange found, as before
/// 46 empty:   xor eax, eax; ret
/// ```
const POP_PAUSED: [u8; 80] = [
    0x8B, 0x41, 0x04, 0x41, 0x89, 0xC0, 0x89, 0xC2, 0x41, 0x81, 0xE0, 0xFF, 0x07, 0x00, 0x00, 0x8D, 0x42, 0x01, 0x46, 0x8B, 0x4C, 0x81, 0x08,
    0x41, 0x39, 0xC1, 0x75, 0x20, 0x89, 0xD0, 0xF0, 0x44, 0x0F, 0xB1, 0x49, 0x04, 0x39, 0xC2, 0x75, 0x1A, 0x4A, 0x8B, 0x84, 0xC1, 0x08, 0x20,
    0x00, 0x00, 0x81, 0xC2, 0x00, 0x08, 0x00, 0x00, 0x42, 0x89, 0x54, 0x81, 0x08, 0xC3, 0x78, 0x08, 0xF3, 0x90, 0xEB, 0xBE, 0xF3, 0x90, 0xEB,
    0xBD, 0x31, 0xC0, 0xC3, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];

/// The frame heap's allocation `(size, reverse, class, align, heap) -> address`:
/// `push r15..rbx` (eight registers); `sub rsp, 38h`.
const HEAP_AT: usize = 0x3_1E30;
const HEAP_ENTRY: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38];
/// What its body reads, each by a RIP-relative `lea` (where, the bytes, the
/// table it names): the alignment of each class (u64), and of each heap the
/// bias (u32), the base (u64), the buffer (u64 at the start of 0x18 bytes)
/// and the state word (u64: the forward top in the low half, the reverse
/// bottom in the high).
const HEAP_LEAS: [(usize, [u8; 7], usize); 5] = [
    (0x3_1E45, [0x48, 0x8D, 0x15, 0x74, 0x67, 0x1D, 0x06], 0x620_85C0),
    (0x3_1EB2, [0x48, 0x8D, 0x0D, 0xE7, 0xC3, 0x77, 0x07], 0x77A_E2A0),
    (0x3_1EB9, [0x48, 0x8D, 0x35, 0x50, 0xC4, 0x77, 0x07], 0x77A_E310),
    (0x3_1ECE, [0x48, 0x8D, 0x0D, 0xFB, 0xC2, 0x77, 0x07], 0x77A_E1D0),
    (0x3_1EE0, [0x48, 0x8D, 0x05, 0x59, 0xC4, 0x77, 0x07], 0x77A_E340),
];
const HEAP_BUFFER_STRIDE: usize = 0x18;
/// The body's two placements, read to be sure the hook does what they do:
/// the reverse one (`and ecx, 0FFFFFF80h; call align_down; cmp r14d, r15d;
/// jle`) and the forward one (`call align_up; mov esi, r15d; add esi,
/// size; cmp esi, ebp; jle`).
const HEAP_REVERSE_AT: usize = 0x3_1F13;
const HEAP_REVERSE: [u8; 17] = [0x83, 0xE1, 0x80, 0xE8, 0xE5, 0xEC, 0x57, 0x05, 0x49, 0x89, 0xC7, 0x45, 0x39, 0xFE, 0x0F, 0x8E, 0x80];
const HEAP_FORWARD_AT: usize = 0x3_1FE8;
const HEAP_FORWARD: [u8; 19] =
    [0xE8, 0xA3, 0xE8, 0x57, 0x05, 0x49, 0x89, 0xC7, 0x44, 0x89, 0xFE, 0x03, 0x74, 0x24, 0x20, 0x39, 0xEE, 0x0F, 0x8E];

/// The streaming bit's setter `(entity, handle)`, 96 bytes with its `int3`s.
const BIT_AT: usize = 0x4D9_EDF0;
const BIT: [u8; 96] = [
    0x81, 0xE2, 0xFF, 0xFF, 0xFF, 0x0F, 0x81, 0xFA, 0xFF, 0xFF, 0xFF, 0x0F, 0x74, 0x3C, 0x89, 0xD0, 0x48, 0x69, 0xC0, 0xCD, 0x49, 0x49, 0x10,
    0x49, 0x89, 0xC0, 0x48, 0xC1, 0xE8, 0x2A, 0x49, 0xC1, 0xE8, 0x25, 0x45, 0x69, 0xC8, 0xF7, 0x01, 0x00, 0x00, 0x44, 0x29, 0xCA, 0x41, 0xB9,
    0x01, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x14, 0x92, 0xC4, 0x42, 0x39, 0xF7, 0xC1, 0x48, 0xC1, 0xE2, 0x05, 0x48, 0x8B, 0x4C, 0x11, 0x58, 0xF0,
    0x44, 0x09, 0x04, 0x81, 0xC3, 0x48, 0x8B, 0x81, 0x78, 0x76, 0x00, 0x00, 0xF0, 0x81, 0x88, 0x48, 0x49, 0x10, 0x00, 0x00, 0x40, 0x00, 0x00,
    0xC3, 0xCC, 0xCC, 0xCC,
];
/// The same, the bit read first: `test [rcx+rax*4], r9d; jne fence`, the
/// locked `or` only when it is clear, then `mfence` either way, so that a
/// caller keeps the full barrier the locked `or` gave it while the bit's
/// cache line is only read. The room is made by `imul rax, rdx, ...` in
/// place of `mov eax, edx; imul rax, rax, ...` (RDX's high half is zero
/// after `and edx`) and by `xor r9d, r9d; bts r9d, r8d` in place of `mov
/// r9d, 1; shlx r8d, r9d, r8d` (the shift and `bts` both take the count
/// modulo 32); the whole-entity path three bytes on, with its `je`.
const BIT_TESTED: [u8; 96] = [
    0x81, 0xE2, 0xFF, 0xFF, 0xFF, 0x0F, 0x81, 0xFA, 0xFF, 0xFF, 0xFF, 0x0F, 0x74, 0x3F, 0x48, 0x69, 0xC2, 0xCD, 0x49, 0x49, 0x10, 0x49,
    0x89, 0xC0, 0x48, 0xC1, 0xE8, 0x2A, 0x49, 0xC1, 0xE8, 0x25, 0x45, 0x69, 0xC8, 0xF7, 0x01, 0x00, 0x00, 0x44, 0x29, 0xCA, 0x45, 0x31,
    0xC9, 0x45, 0x0F, 0xAB, 0xC1, 0x48, 0x8D, 0x14, 0x92, 0x48, 0xC1, 0xE2, 0x05, 0x48, 0x8B, 0x4C, 0x11, 0x58, 0x44, 0x85, 0x0C, 0x81,
    0x75, 0x05, 0xF0, 0x44, 0x09, 0x0C, 0x81, 0x0F, 0xAE, 0xF0, 0xC3, 0x48, 0x8B, 0x81, 0x78, 0x76, 0x00, 0x00, 0xF0, 0x81, 0x88, 0x48,
    0x49, 0x10, 0x00, 0x00, 0x40, 0x00, 0x00, 0xC3,
];

/// The four places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Lock,
    Pop,
    Heap,
    Bit,
}

const PARTS: [Part; 4] = [Part::Lock, Part::Pop, Part::Heap, Part::Bit];

impl Part {
    fn word(self) -> &'static str {
        match self {
            Part::Lock => "lock",
            Part::Pop => "pop",
            Part::Heap => "heap",
            Part::Bit => "bit",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Part::Lock => "the lock's spin reads before it exchanges (title+0x4b8a)",
            Part::Pop => "the job queue's take pauses before it tries again (title+0x4d9da60)",
            Part::Heap => "the frame heap places without dividing (title+0x31e30)",
            Part::Bit => "the streaming bit is locked only when clear (title+0x4d9edf0)",
        }
    }
}

/// The parts `value` asks for, and the words in it that name none.
fn asked(value: Option<&str>) -> (Vec<Part>, Vec<String>) {
    let Some(value) = value.map(str::trim) else {
        return (PARTS.to_vec(), Vec::new());
    };
    if value.is_empty() || value == "0" || ["off", "false", "no"].iter().any(|w| value.eq_ignore_ascii_case(w)) {
        return (Vec::new(), Vec::new());
    }
    if value == "1" || value.eq_ignore_ascii_case("on") || value.eq_ignore_ascii_case("all") {
        return (PARTS.to_vec(), Vec::new());
    }
    let (mut parts, mut others) = (Vec::new(), Vec::new());
    for word in value.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        match PARTS.iter().find(|p| p.word().eq_ignore_ascii_case(word)) {
            Some(&p) if !parts.contains(&p) => parts.push(p),
            Some(_) => {}
            None => others.push(word.to_string()),
        }
    }
    (parts, others)
}

/// Where the run's phase bits are and the mask of this switch's, when it
/// turns on and off by phases (`CLANCY_AB`).
#[derive(Clone, Copy, Debug)]
struct Phases {
    bits: usize,
    mask: u32,
}

/// The addresses the lock's spin goes on to.
#[derive(Clone, Copy, Debug)]
struct LockExits {
    slow: usize,
    acquired: usize,
    pause: usize,
}

/// `E9`/`E8` and the 32-bit displacement from the end of the instruction at
/// `at` to `to`.
fn rel32(op: u8, at: usize, to: usize) -> [u8; 5] {
    let d = i32::try_from(to as i64 - (at as i64 + 5)).expect("within a 32-bit jump");
    let mut b = [op; 5];
    b[1..].copy_from_slice(&d.to_le_bytes());
    b
}

/// Code to run in place of the lock's spin, at `at`. With `phases`, it
/// first reads the phase's bit and, when off, runs the title's spin as it
/// was (with its jumps of 32 bits and the call of its pause leaf).
fn lock_stub(at: usize, exits: LockExits, phases: Option<Phases>) -> Vec<u8> {
    let mut c = Vec::with_capacity(160);
    let mut to_title = None;
    if let Some(p) = phases {
        c.extend([0x48, 0xB8]); // mov rax, bits
        c.extend((p.bits as u64).to_le_bytes());
        c.extend([0xF7, 0x00]); // test dword [rax], mask
        c.extend(p.mask.to_le_bytes());
        c.extend([0x0F, 0x84, 0, 0, 0, 0]); // jz title
        to_title = Some(c.len() - 4);
    }
    // Ours: read the owner word, exchange only when it reads free.
    c.extend([0x85, 0xED, 0x74, 0x00]); // test ebp, ebp; jz exhausted
    let to_exhausted = c.len() - 1;
    c.push(0xB8); // mov eax, MOST
    c.extend(LOCK_SPIN_MOST.to_le_bytes());
    c.extend([0x39, 0xC5, 0x0F, 0x47, 0xE8]); // cmp ebp, eax; cmova ebp, eax
    c.extend([0x49, 0xBE]); // mov r14, FREE
    c.extend(LOCK_FREE.to_le_bytes());
    let spin = c.len();
    c.extend([0x48, 0x8B, 0x06]); // mov rax, [rsi]
    c.extend([0x4C, 0x39, 0xF0, 0x75, 0x07]); // cmp rax, r14; jne turn
    c.extend([0xF0, 0x4C, 0x0F, 0xB1, 0x3E]); // lock cmpxchg [rsi], r15
    c.extend([0x74, 0x00]); // je acquired
    let to_acquired = c.len() - 1;
    c.extend([0xF3, 0x90, 0xFF, 0xCD, 0x75]); // turn: pause; dec ebp; jnz spin
    c.push((spin as isize - (c.len() as isize + 1)) as i8 as u8);
    let exhausted = c.len();
    c.extend(rel32(0xE9, at + c.len(), exits.slow));
    let acquired = c.len();
    c.extend(rel32(0xE9, at + c.len(), exits.acquired));
    c[to_exhausted] = u8::try_from(exhausted - (to_exhausted + 1)).expect("a short jump");
    c[to_acquired] = u8::try_from(acquired - (to_acquired + 1)).expect("a short jump");
    if let Some(field) = to_title {
        let title = i32::try_from(c.len() - (field + 4)).expect("near");
        c[field..field + 4].copy_from_slice(&title.to_le_bytes());
        // The title's spin as it was.
        c.extend([0x85, 0xED, 0x0F, 0x84]); // test ebp, ebp; jz slow
        let field = c.len();
        c.extend([0; 4]);
        let d = i32::try_from(exits.slow as i64 - (at + field + 4) as i64).expect("within a 32-bit jump");
        c[field..field + 4].copy_from_slice(&d.to_le_bytes());
        c.extend([0x49, 0xBE]); // mov r14, FREE
        c.extend(LOCK_FREE.to_le_bytes());
        let turn = c.len();
        c.extend([0x4C, 0x89, 0xF0]); // mov rax, r14
        c.extend([0xF0, 0x4C, 0x0F, 0xB1, 0x3E]); // lock cmpxchg [rsi], r15
        c.extend([0x0F, 0x84]); // je acquired
        let field = c.len();
        c.extend([0; 4]);
        let d = i32::try_from(exits.acquired as i64 - (at + field + 4) as i64).expect("within a 32-bit jump");
        c[field..field + 4].copy_from_slice(&d.to_le_bytes());
        c.extend(rel32(0xE8, at + c.len(), exits.pause)); // call pause
        c.extend([0xFF, 0xCD, 0x0F, 0x85]); // dec ebp; jnz turn
        let field = c.len();
        c.extend([0; 4]);
        let d = i32::try_from(turn as i64 - (field + 4) as i64).expect("near");
        c[field..field + 4].copy_from_slice(&d.to_le_bytes());
        c.extend(rel32(0xE9, at + c.len(), exits.slow));
    }
    c
}

/// Code that runs `ours` when the phase's bit is on and `title` when off.
/// Both are whole leaves that branch only inside themselves; RAX and the
/// flags are free at their entry.
fn by_phases(p: Phases, ours: &[u8], title: &[u8]) -> Vec<u8> {
    let mut c = vec![0x48, 0xB8]; // mov rax, bits
    c.extend((p.bits as u64).to_le_bytes());
    c.extend([0xF7, 0x00]); // test dword [rax], mask
    c.extend(p.mask.to_le_bytes());
    c.extend([0x0F, 0x84]); // jz title
    c.extend(i32::try_from(ours.len()).expect("short").to_le_bytes());
    c.extend(ours);
    c.extend(title);
    c
}

/// Whether the bytes at `rva` of the image at `base` are `expected`.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base`.
unsafe fn holds(base: usize, rva: usize, expected: &[u8]) -> bool {
    // SAFETY: inside the mapped image, by contract (the offsets are its own).
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

/// Places one part; what went wrong, if anything.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
unsafe fn place(base: usize, part: Part, phases: Option<Phases>) -> Result<(), String> {
    let differs = |rva: usize| format!("title+{rva:#x} is not the code read");
    let placed = |e: clancy_loader::DetourError| e.to_string();
    // SAFETY: the caller's promise, for every read and write below; each
    // write replaces whole instructions it compares first.
    unsafe {
        match part {
            Part::Lock => {
                for (rva, bytes) in [
                    (LOCK_SPIN_AT, &LOCK_SPIN[..]),
                    (LOCK_SLOW, &LOCK_SLOW_BYTES[..]),
                    (LOCK_ACQUIRED, &LOCK_ACQUIRED_BYTES[..]),
                    (PAUSE_LEAF, &PAUSE_LEAF_BYTES[..]),
                ] {
                    if !holds(base, rva, bytes) {
                        return Err(differs(rva));
                    }
                }
                let exits = LockExits { slow: base + LOCK_SLOW, acquired: base + LOCK_ACQUIRED, pause: base + PAUSE_LEAF };
                clancy_loader::jump_stub(base + LOCK_SPIN_AT, &LOCK_SPIN, |at| lock_stub(at, exits, phases)).map(drop).map_err(placed)
            }
            Part::Pop | Part::Bit => {
                let (rva, title, ours) =
                    if part == Part::Pop { (POP_AT, &POP[..], &POP_PAUSED[..]) } else { (BIT_AT, &BIT[..], &BIT_TESTED[..]) };
                if !holds(base, rva, title) {
                    return Err(differs(rva));
                }
                match phases {
                    None => clancy_loader::patch(base + rva, title, ours).map_err(placed),
                    Some(p) => clancy_loader::jump_stub(base + rva, title, |_| by_phases(p, ours, title)).map(drop).map_err(placed),
                }
            }
            Part::Heap => {
                if !holds(base, HEAP_AT, &HEAP_ENTRY) {
                    return Err(differs(HEAP_AT));
                }
                for (rva, bytes) in [(HEAP_REVERSE_AT, &HEAP_REVERSE[..]), (HEAP_FORWARD_AT, &HEAP_FORWARD[..])] {
                    if !holds(base, rva, bytes) {
                        return Err(differs(rva));
                    }
                }
                for (rva, lea, _) in &HEAP_LEAS {
                    if !holds(base, *rva, lea) {
                        return Err(differs(*rva));
                    }
                }
                for (slot, (_, _, table)) in heap::TABLES.iter().zip(&HEAP_LEAS) {
                    slot.store(base + table, Ordering::Relaxed);
                }
                heap::PHASE.store(phases.map_or(u32::MAX, |p| p.mask.trailing_zeros()), Ordering::Relaxed);
                clancy_loader::detour(base + HEAP_AT, &HEAP_ENTRY, &[], heap::alloc as *const () as usize, &heap::ORIGINAL).map_err(placed)
            }
        }
    }
}

/// Places the parts `CLANCY_TITLE_SPIN` asks for (all four when it is
/// unset, by phases when `CLANCY_AB` names it) in the image at `base`, if it
/// is build 1.0.2.1. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if blake3_hex == RETAIL_BUILD {
        div::install(base);
    }
    let value = std::env::var(SWITCH).ok();
    let (mut parts, others) = asked(value.as_deref());
    for word in others {
        tracing::warn!("title spin: {SWITCH}: {word} is none of lock, pop, heap, bit");
    }
    let phases = clancy_gpu::ab_switch_bit(SWITCH).map(|bit| Phases { bits: clancy_gpu::ab_bits_at(), mask: 1 << bit });
    if phases.is_some() && parts.is_empty() {
        parts = PARTS.to_vec();
    }
    if parts.is_empty() {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::info!("title spin: none for this build ({SWITCH})");
        return;
    }
    for part in parts {
        // SAFETY: the retail image (its hash), mapped at `base`; no title code runs yet.
        match unsafe { place(base, part, phases) } {
            Ok(()) if phases.is_some() => {
                tracing::info!(by_phases = true, "title spin: {} ({SWITCH}, on and off by phases)", part.what())
            }
            Ok(()) => tracing::info!("title spin: {} ({SWITCH})", part.what()),
            Err(e) => tracing::warn!("title spin: {} not placed: {e}; left as it is", part.word()),
        }
    }
}

/// The division by four of `+0x4D9F200` ([`DIV_SWITCH`]).
///
/// The title reads the divisor through a leaf (`+0x4D9F3C0`, `cl` = 0x27:
/// entry 0x26 of a constant table, 32), shifts it right by three (4) and
/// divides the size (`R14`) by it in 64 bits: `RAX` the quotient, `RDX` the
/// remainder, `RCX` 4. Here, in the same 50 bytes: `mov edx, r14d; and
/// edx, 3` where the leaf's call and `mov ecx, eax` were, `mov rax, r14;
/// shr rax, 2` where `mov rax, r14; xor edx, edx; shr ecx, 3` were, and a
/// three-byte `nop` for the `div`. `RAX` and `RDX` hold what the `div` gave
/// them for every size; `RCX` is written again (`movabs rcx`) before it is
/// read, and the flags (which `div` leaves undefined) by the `cmp` after.
/// The leaf only reads the table and writes `RAX`, `RCX`, `RDX`. The bytes
/// around are compared first: the leaf, its argument, the stores between
/// and the code after, and the table's entry, in the mapped image.
mod div {
    /// Its switch.
    pub(super) const DIV_SWITCH: &str = "CLANCY_TITLE_DIV";
    /// Where the 50 bytes begin.
    pub(super) const AT: usize = 0x4D9_F2C9;
    /// `call +0x4D9F3C0; mov ecx, eax; movabs r8, 0x100000027; mov rax,
    /// r14; xor edx, edx; shr ecx, 3; mov [rsp+20h], r8; mov dword
    /// [rsp+28h], 1688h; mov qword [rsp+30h], 0; div rcx`.
    pub(super) const TITLE: [u8; 50] = [
        0xE8, 0xF2, 0x00, 0x00, 0x00, 0x89, 0xC1, 0x49, 0xB8, 0x27, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x89, 0xF0,
        0x31, 0xD2, 0xC1, 0xE9, 0x03, 0x4C, 0x89, 0x44, 0x24, 0x20, 0xC7, 0x44, 0x24, 0x28, 0x88, 0x16, 0x00, 0x00, 0x48, 0xC7,
        0x44, 0x24, 0x30, 0x00, 0x00, 0x00, 0x00, 0x48, 0xF7, 0xF1,
    ];
    /// `mov edx, r14d; and edx, 3; nop; movabs r8, ...; mov rax, r14; shr
    /// rax, 2; nop; ` the three stores`; nop dword [rax]`.
    pub(super) const OURS: [u8; 50] = [
        0x44, 0x89, 0xF2, 0x83, 0xE2, 0x03, 0x90, 0x49, 0xB8, 0x27, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x89, 0xF0,
        0x48, 0xC1, 0xE8, 0x02, 0x90, 0x4C, 0x89, 0x44, 0x24, 0x20, 0xC7, 0x44, 0x24, 0x28, 0x88, 0x16, 0x00, 0x00, 0x48, 0xC7,
        0x44, 0x24, 0x30, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x00,
    ];
    /// The leaf's argument before it: `mov cl, 27h`.
    pub(super) const ARGUMENT_AT: usize = 0x4D9_F28E;
    pub(super) const ARGUMENT: [u8; 2] = [0xB1, 0x27];
    /// The leaf: `test cl, cl; jle zero; dec cl; lea rdx, [table]; movzx
    /// eax, cl; mov eax, [rdx+rax*4]; ret; zero: xor eax, eax; ret`.
    pub(super) const LEAF_AT: usize = 0x4D9_F3C0;
    pub(super) const LEAF: [u8; 23] = [
        0x84, 0xC9, 0x7E, 0x10, 0xFE, 0xC9, 0x48, 0x8D, 0x15, 0xEB, 0xE1, 0x44, 0x01, 0x0F, 0xB6, 0xC1, 0x8B, 0x04, 0x82, 0xC3, 0x31,
        0xC0, 0xC3,
    ];
    /// The table's entry the leaf reads (`.rdata`), and what it holds.
    pub(super) const ENTRY_AT: usize = 0x61E_D5B8 + 0x26 * 4;
    pub(super) const ENTRY: u32 = 32;
    /// After the `div`: `movabs rcx, 0x100000000; mov [rsp+38h], eax; mov
    /// rax, [rip+...]; mov [rsp+3Ch], rcx; cmp rax, rbx`.
    pub(super) const AFTER_AT: usize = 0x4D9_F2FB;
    pub(super) const AFTER: [u8; 29] = [
        0x48, 0xB9, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x89, 0x44, 0x24, 0x38, 0x48, 0x8B, 0x05, 0xB0, 0xE7, 0x07,
        0x05, 0x48, 0x89, 0x4C, 0x24, 0x3C, 0x48, 0x39, 0xD8,
    ];

    /// Places it; what went wrong, if anything.
    ///
    /// # Safety
    /// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
    pub(super) unsafe fn place(base: usize) -> Result<(), String> {
        // SAFETY: the caller's promise, for every read below and the write.
        unsafe {
            for (rva, bytes) in [(ARGUMENT_AT, &ARGUMENT[..]), (LEAF_AT, &LEAF[..]), (AFTER_AT, &AFTER[..])] {
                if !super::holds(base, rva, bytes) {
                    return Err(format!("title+{rva:#x} is not the code read"));
                }
            }
            let entry = ((base + ENTRY_AT) as *const u32).read_unaligned();
            if entry != ENTRY {
                return Err(format!("the divisor's entry (title+{ENTRY_AT:#x}) is {entry}, not {ENTRY}"));
            }
            clancy_loader::patch(base + AT, &TITLE, &OURS).map_err(|e| e.to_string())
        }
    }

    /// Places it on build 1.0.2.1, if [`DIV_SWITCH`] says so (on by default
    /// on a weak processor only), with a line in the log either way.
    pub(super) fn install(base: usize) {
        if !clancy_core::processors::on_when_weak(DIV_SWITCH) {
            return;
        }
        // SAFETY: the caller's build (its hash) is mapped at `base`; no title code runs yet.
        match unsafe { place(base) } {
            Ok(()) => tracing::info!("title spin: an upload's division by four is a shift (title+0x4d9f2c9, {DIV_SWITCH})"),
            Err(e) => tracing::warn!("title spin: the division by four not placed: {e}; left as it is ({DIV_SWITCH})"),
        }
    }
}

/// The frame heap's allocation in place of the title's.
mod heap {
    use super::*;

    pub(super) static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    /// The tables [`HEAP_LEAS`] names, as addresses: alignments, biases,
    /// bases, buffers, states.
    pub(super) static TABLES: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
    /// The phase bit when it turns on and off by phases, else `u32::MAX`.
    pub(super) static PHASE: AtomicU32 = AtomicU32::new(u32::MAX);

    type Alloc = extern "win64" fn(u64, u64, u64, u64, u64) -> u64;

    /// The greatest common divisor, by shifts and subtractions.
    pub(super) fn gcd(mut a: u64, mut b: u64) -> u64 {
        if a == 0 || b == 0 {
            return a | b;
        }
        let twos = (a | b).trailing_zeros();
        a >>= a.trailing_zeros();
        loop {
            b >>= b.trailing_zeros();
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            b -= a;
            if b == 0 {
                return a << twos;
            }
        }
    }

    /// The alignment the title computes, `class * asked / gcd` with its
    /// product wrapping as `imul` does; `None` when it would divide by zero
    /// or come to zero (the title's function then runs).
    pub(super) fn multiple(class: u64, asked: u64) -> Option<u64> {
        if class == 0 || asked == 0 {
            return None;
        }
        if class.is_power_of_two() && asked.is_power_of_two() && class.trailing_zeros() + asked.trailing_zeros() < 64 {
            return Some(class.max(asked));
        }
        if class == 0x30 && asked.is_power_of_two() && asked <= 1 << 57 {
            return Some(if asked <= 0x10 { 0x30 } else { asked * 3 });
        }
        let m = class.wrapping_mul(asked) / gcd(class, asked);
        (m != 0).then_some(m)
    }

    fn rem(x: u64, align: u64) -> u64 {
        if align.is_power_of_two() { x & (align - 1) } else { x % align }
    }

    /// The title's `+0x55B0890`: the first offset from `off` whose address
    /// (`delta + off`) is aligned.
    pub(super) fn align_up(off: u64, delta: u64, align: u64) -> u64 {
        let at = delta.wrapping_add(off);
        if rem(at, align) == 0 {
            return off;
        }
        align.wrapping_add(off).wrapping_sub(1).wrapping_sub(rem(align.wrapping_add(at).wrapping_sub(1), align))
    }

    /// The title's `+0x55B0C00`: the last aligned offset at or below `off`.
    pub(super) fn align_down(off: u64, delta: u64, align: u64) -> u64 {
        off.wrapping_sub(rem(delta.wrapping_add(off), align))
    }

    /// The title's move of a heap's state word for `size` bytes, forward
    /// (from the low half up) or reverse (from the high half down, 128-byte
    /// steps): the offset placed, or `None` when it does not fit, or
    /// anything is outside the signed 32 bits the title compares in (its
    /// function then runs and decides).
    pub(super) fn bump(state: &AtomicU64, size: u32, reverse: bool, delta: u64, align: u64) -> Option<u32> {
        const MOST: u32 = i32::MAX as u32;
        if size > MOST || align == 0 || align > u64::from(MOST) {
            return None;
        }
        let mut seen = state.load(Ordering::Relaxed);
        loop {
            let (low, high) = (seen as u32, (seen >> 32) as u32);
            if low > MOST || high > MOST || low > high {
                return None;
            }
            let (placed, next) = if reverse {
                let top = high.checked_sub(size)? & 0xFFFF_FF80;
                let aligned = align_down(u64::from(top), delta, align);
                if aligned > u64::from(top) {
                    return None;
                }
                let placed = u32::try_from(aligned).ok()?;
                if placed < low {
                    return None;
                }
                (placed, u64::from(low) | (u64::from(placed) << 32))
            } else {
                let aligned = align_up(u64::from(low), delta, align);
                if aligned < u64::from(low) {
                    return None;
                }
                let placed = u32::try_from(aligned).ok()?;
                let end = placed.checked_add(size)?;
                if end > MOST || end > high {
                    return None;
                }
                (placed, u64::from(end) | (u64::from(high) << 32))
            };
            match state.compare_exchange(seen, next, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some(placed),
                Err(now) => {
                    std::hint::spin_loop();
                    seen = now;
                }
            }
        }
    }

    /// The calls that went to the title's function (for the tests).
    #[cfg(test)]
    pub(super) static TO_TITLE: AtomicU64 = AtomicU64::new(0);

    #[cold]
    #[inline(never)]
    fn title(size: u64, reverse: u64, class: u64, align: u64, heap: u64) -> u64 {
        #[cfg(test)]
        TO_TITLE.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the detour stored the function as it was before the hook
        // could be reached; same signature.
        let original = unsafe { std::mem::transmute::<usize, Alloc>(ORIGINAL.load(Ordering::Acquire)) };
        original(size, reverse, class, align, heap)
    }

    /// In place of the title's allocation (`size` low 32 bits, `reverse`
    /// low 8, `class` and `heap` low 32, as its body reads them).
    pub(super) extern "win64" fn alloc(size: u64, reverse: u64, class: u64, align: u64, heap: u64) -> u64 {
        let phase = PHASE.load(Ordering::Relaxed);
        if phase != u32::MAX && !clancy_gpu::ab_switch_on(phase) {
            return title(size, reverse, class, align, heap);
        }
        let [aligns, biases, bases, buffers, states] = TABLES.each_ref().map(|t| t.load(Ordering::Relaxed));
        // SAFETY: the title's table of alignments, at the class it passes,
        // as its body reads it.
        let class_align = unsafe { *((aligns + (class as u32 as usize) * 8) as *const u64) };
        let Some(m) = multiple(class_align, align) else {
            return title(size, reverse, class, align, heap);
        };
        let at = heap as u32 as usize;
        // SAFETY: the title's arrays of each heap, at the heap it passes, as
        // its body reads them; the state word is changed only by locked
        // exchanges, the title's and this one.
        let (delta, heap_base, state) = unsafe {
            let bias = u64::from(*((biases + at * 4) as *const u32));
            let heap_base = *((bases + at * 8) as *const u64);
            let buffer = *((buffers + at * HEAP_BUFFER_STRIDE) as *const u64);
            (bias.wrapping_add(heap_base).wrapping_sub(buffer), heap_base, AtomicU64::from_ptr((states + at * 8) as *mut u64))
        };
        match bump(state, size as u32, reverse as u8 != 0, delta, m) {
            Some(placed) => u64::from(placed).wrapping_add(heap_base),
            None => title(size, reverse, class, align, heap),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::heap::{align_down, align_up, bump, gcd, multiple};
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_division_s_bytes_change_only_where_said() {
        use super::div::{OURS, TITLE};
        let changed: Vec<usize> = (0..TITLE.len()).filter(|&i| TITLE[i] != OURS[i]).collect();
        // The leaf's call and `mov ecx, eax`; `xor edx, edx; shr ecx, 3`; the `div`.
        assert!(changed.iter().all(|&i| i < 7 || (20..25).contains(&i) || i >= 47), "{changed:?}");
    }

    #[test]
    fn the_division_decodes_as_said() {
        use super::div::{AT, OURS, TITLE};
        use iced_x86::{Mnemonic as M, Register as R};
        let decoded = |bytes: &[u8]| -> Vec<iced_x86::Instruction> {
            let all: Vec<_> = iced_x86::Decoder::with_ip(64, bytes, AT as u64, 0).into_iter().collect();
            assert!(all.iter().all(|i| !i.is_invalid()));
            all
        };
        let title = decoded(&TITLE);
        let ours = decoded(&OURS);
        let last = title.last().expect("code");
        assert_eq!((last.mnemonic(), last.op0_register()), (M::Div, R::RCX));
        let said: Vec<(M, R, u32)> = ours.iter().map(|i| (i.mnemonic(), i.op0_register(), i.len() as u32)).collect();
        assert_eq!(said[0], (M::Mov, R::EDX, 3));
        assert_eq!((said[1].0, said[1].1), (M::And, R::EDX));
        assert_eq!(ours[1].immediate(1), 3);
        assert_eq!(said[2].0, M::Nop);
        assert_eq!((said[4].0, said[4].1, ours[4].op1_register()), (M::Mov, R::RAX, R::R14));
        assert_eq!((said[5].0, said[5].1, ours[5].immediate(1)), (M::Shr, R::RAX, 2));
        assert_eq!(said[6].0, M::Nop);
        assert_eq!(said.last().map(|l| l.0), Some(M::Nop));
        // The `movabs r8` and the three stores between are the title's, at the same places.
        for (t, o) in [(&title[2], &ours[3]), (&title[6], &ours[7]), (&title[7], &ours[8]), (&title[8], &ours[9])] {
            assert_eq!((t.ip(), t.code()), (o.ip(), o.code()));
        }
    }

    #[test]
    fn a_shift_and_a_mask_give_what_the_division_by_four_gives() {
        for size in [0u64, 1, 3, 4, 0x80, 0x1688, u32::MAX as u64, 1 << 32, (1 << 34) + 7, u64::MAX] {
            assert_eq!((size >> 2, (size as u32 & 3) as u64), (size / 4, size % 4), "{size:#x}");
        }
    }

    #[test]
    fn the_parts_asked_are_read() {
        assert_eq!(asked(None), (PARTS.to_vec(), vec![]), "all four by default");
        assert_eq!(asked(Some("0")), (vec![], vec![]));
        assert_eq!(asked(Some("No")), (vec![], vec![]));
        assert_eq!(asked(Some(" off ")), (vec![], vec![]));
        assert_eq!(asked(Some("1")).0, PARTS.to_vec());
        assert_eq!(asked(Some("all")).0, PARTS.to_vec());
        assert_eq!(asked(Some("heap, Lock,heap")), (vec![Part::Heap, Part::Lock], vec![]));
        assert_eq!(asked(Some("pop,spin")), (vec![Part::Pop], vec!["spin".to_string()]));
    }

    #[test]
    fn the_title_spin_is_the_one_compared() {
        let all: Vec<_> = iced_x86::Decoder::with_ip(64, &LOCK_SPIN, LOCK_SPIN_AT as u64, 0).into_iter().collect();
        assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), LOCK_SPIN.len());
        let jumps: Vec<usize> = all.iter().filter(|i| i.is_jcc_short_or_near()).map(|i| i.near_branch_target() as usize).collect();
        assert_eq!(jumps, [LOCK_SLOW, LOCK_ACQUIRED, LOCK_SPIN_AT + 14]);
        let call = all.iter().find(|i| i.mnemonic() == iced_x86::Mnemonic::Call).expect("a call");
        assert_eq!(call.near_branch_target() as usize, PAUSE_LEAF);
        assert_eq!(LOCK_SPIN_AT + LOCK_SPIN.len(), LOCK_SLOW);
    }

    /// Branches of a leaf all land inside it, and it is whole instructions.
    fn self_contained(at: usize, code: &[u8], end: usize) {
        let all: Vec<_> = iced_x86::Decoder::with_ip(64, &code[..end], at as u64, 0).into_iter().collect();
        assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), end);
        assert!(all.iter().all(|i| !i.is_invalid()));
        for i in all.iter().filter(|i| i.is_jcc_short_or_near() || i.is_jmp_short_or_near()) {
            let to = i.near_branch_target() as usize;
            assert!((at..at + end).contains(&to), "{:#x} leaves the leaf", i.ip());
        }
        assert!(code[end..].iter().all(|&b| b == 0xCC));
    }

    #[test]
    fn the_rewritten_leaves_branch_only_inside_themselves() {
        self_contained(POP_AT, &POP, 0x41);
        self_contained(POP_AT, &POP_PAUSED, 0x49);
        self_contained(BIT_AT, &BIT, 0x5D);
        self_contained(BIT_AT, &BIT_TESTED, 0x60);
    }

    // ---- the code run: a block of our own, readable, writable and executable.

    fn block(len: usize) -> usize {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        // SAFETY: a new block, kept for the test process's life.
        let at = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(at, 0);
        at
    }

    fn put(at: usize, code: &[u8]) {
        // SAFETY: inside a block of ours.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
    }

    /// The stub over a block whose slow wait answers 1, whose store of the
    /// count answers 2, and whose pause leaf counts its calls in `pauses`;
    /// with `phases`, bit 3 of it is the phase's.
    fn lock_code(phases: Option<&'static AtomicU32>, pauses: &'static AtomicU32) -> usize {
        let b = block(0x1000);
        let exits = LockExits { slow: b, acquired: b + 0x10, pause: b + 0x20 };
        put(exits.slow, &[0xB8, 1, 0, 0, 0, 0xC3]);
        put(exits.acquired, &[0xB8, 2, 0, 0, 0, 0xC3]);
        // mov rax, &PAUSES; lock inc dword [rax]; pause; ret (RAX is free there).
        let mut pause = vec![0x48, 0xB8];
        pause.extend((pauses.as_ptr() as u64).to_le_bytes());
        pause.extend([0xF0, 0xFF, 0x00, 0xF3, 0x90, 0xC3]);
        put(exits.pause, &pause);
        let phases = phases.map(|bits| Phases { bits: bits.as_ptr() as usize, mask: 1 << 3 });
        let at = b + 0x100;
        put(at, &lock_stub(at, exits, phases));
        at
    }

    /// Runs the stub as the title's spin: RSI the lock, R15 the owner word
    /// wanted, EBP the count. Which way it left (1 slow, 2 acquired) and
    /// what EBP was then.
    fn spin(stub: usize, lock: &AtomicU64, want: u64, count: u32) -> (u64, u32) {
        let way: u64;
        let left: u64;
        // SAFETY: the stub reads and writes RAX, R14, EBP, the flags and
        // the lock, and leaves by a jump to code that returns to the call;
        // RBP is kept around it.
        unsafe {
            std::arch::asm!(
                "push rbp",
                "mov ebp, {count:e}",
                "call {stub}",
                "mov {left}, rbp",
                "pop rbp",
                stub = in(reg) stub,
                count = in(reg) count,
                left = out(reg) left,
                in("rsi") lock.as_ptr(),
                in("r15") want,
                out("rax") way,
                out("r14") _,
            );
        }
        (way, left as u32)
    }

    const HELD: u64 = (9 << 32) | 1;
    const WANT: u64 = (7 << 32) | 1;

    #[test]
    fn a_free_lock_is_taken_at_once_and_a_held_one_goes_to_the_slow_wait_unwritten() {
        static BITS: AtomicU32 = AtomicU32::new(1 << 3);
        static PAUSES: AtomicU32 = AtomicU32::new(0);
        for phases in [None, Some(&BITS)] {
            let stub = lock_code(phases, &PAUSES);
            let lock = AtomicU64::new(LOCK_FREE);
            assert_eq!(spin(stub, &lock, WANT, 1000), (2, 1000));
            assert_eq!(lock.load(Ordering::Relaxed), WANT);
            let lock = AtomicU64::new(HELD);
            for count in [0, 1, 1000, LOCK_SPIN_MOST, 100_000] {
                assert_eq!(spin(stub, &lock, WANT, count), (1, 0), "count {count}");
                assert_eq!(lock.load(Ordering::Relaxed), HELD);
            }
        }
    }

    #[test]
    fn with_its_phase_off_the_title_spin_runs_as_it_was() {
        static BITS: AtomicU32 = AtomicU32::new(0);
        static PAUSES: AtomicU32 = AtomicU32::new(0);
        let stub = lock_code(Some(&BITS), &PAUSES);
        let lock = AtomicU64::new(LOCK_FREE);
        assert_eq!(spin(stub, &lock, WANT, 1000), (2, 1000));
        assert_eq!(lock.load(Ordering::Relaxed), WANT);
        // A held lock: every turn calls the pause leaf, with no cap on the count.
        let lock = AtomicU64::new(HELD);
        let before = PAUSES.load(Ordering::Relaxed);
        assert_eq!(spin(stub, &lock, WANT, 5000), (1, 0));
        assert_eq!(PAUSES.load(Ordering::Relaxed) - before, 5000);
        assert_eq!(spin(stub, &lock, WANT, 0), (1, 0));
        assert_eq!(PAUSES.load(Ordering::Relaxed) - before, 5000);
        // Ours does not call the leaf.
        BITS.store(1 << 3, Ordering::Relaxed);
        assert_eq!(spin(stub, &lock, WANT, 5000), (1, 0));
        assert_eq!(PAUSES.load(Ordering::Relaxed) - before, 5000);
    }

    #[test]
    fn a_lock_freed_while_spinning_is_taken() {
        static PAUSES: AtomicU32 = AtomicU32::new(0);
        let stub = lock_code(None, &PAUSES);
        let lock = Arc::new(AtomicU64::new(HELD));
        let mut seen = false;
        for attempt in 0..256u32 {
            lock.store(HELD, Ordering::Release);
            let ready = Arc::new(std::sync::Barrier::new(2));
            let freeing = {
                let (lock, ready) = (lock.clone(), ready.clone());
                std::thread::spawn(move || {
                    ready.wait();
                    for _ in 0..(attempt % 16) * 32 + 16 {
                        std::hint::spin_loop();
                    }
                    lock.store(LOCK_FREE, Ordering::Release);
                })
            };
            ready.wait();
            let (way, left) = spin(stub, &lock, WANT, LOCK_SPIN_MOST);
            freeing.join().unwrap();
            if way == 2 && left < LOCK_SPIN_MOST {
                assert_eq!(lock.load(Ordering::Relaxed), WANT);
                seen = true;
                break;
            }
        }
        assert!(seen, "the stub never took a lock freed while it spun");
    }

    /// The queue of 2048 places as the take reads it: the pop cursor at +4,
    /// the places' sequence numbers from +8, their values from +0x2008.
    #[repr(C)]
    struct Queue {
        _push: u32,
        pop: u32,
        seq: [u32; 2048],
        values: [u64; 2048],
    }

    fn queue() -> Box<Queue> {
        let mut q = Box::new(Queue { _push: 0, pop: 0, seq: [0; 2048], values: [0; 2048] });
        for (i, s) in q.seq.iter_mut().enumerate() {
            *s = i as u32;
        }
        q
    }

    /// Fills place `pos` as the title's push does: value, then the number
    /// `pos + 1`.
    fn push(q: &mut Queue, pos: u32, value: u64) {
        q.values[(pos & 0x7FF) as usize] = value;
        q.seq[(pos & 0x7FF) as usize] = pos.wrapping_add(1);
    }

    #[test]
    fn the_paused_take_answers_as_the_title_s() {
        static BITS: AtomicU32 = AtomicU32::new(0);
        for (code, name) in [(&POP[..], "title"), (&POP_PAUSED[..], "paused"), (&by_phases(Phases { bits: BITS.as_ptr() as usize, mask: 1 }, &POP_PAUSED, &POP)[..], "phases")] {
            let at = block(0x1000);
            put(at, code);
            // SAFETY: the leaf, `fn(queue) -> value or 0`.
            let take: extern "win64" fn(*mut Queue) -> u64 = unsafe { std::mem::transmute(at) };
            for bits in [0, 1] {
                BITS.store(bits, Ordering::Relaxed);
                let mut q = queue();
                assert_eq!(take(&mut *q), 0, "{name}: empty");
                for (pos, v) in [(0u32, 11u64), (1, 22), (2, 33)] {
                    push(&mut q, pos, v);
                }
                assert_eq!((take(&mut *q), take(&mut *q), take(&mut *q), take(&mut *q)), (11, 22, 33, 0), "{name}");
                assert_eq!(q.pop, 3);
                // A place given back is numbered a lap on.
                assert_eq!(q.seq[0], 0x800);
                // Around the end of the places.
                let mut q = queue();
                q.pop = 2047;
                q.seq[2047] = 2047;
                push(&mut q, 2047, 44);
                push(&mut q, 2048, 55);
                assert_eq!((take(&mut *q), take(&mut *q), take(&mut *q)), (44, 55, 0), "{name}");
            }
        }
    }

    #[test]
    fn the_paused_take_hands_each_value_out_once_between_threads() {
        let at = block(0x1000);
        put(at, &POP_PAUSED);
        let q: &'static mut Queue = Box::leak(queue());
        for pos in 0..2000u32 {
            push(q, pos, u64::from(pos) + 1);
        }
        let addr = q as *mut Queue as usize;
        let threads: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(move || {
                    // SAFETY: the leaf, as above, over the leaked queue.
                    let take: extern "win64" fn(usize) -> u64 = unsafe { std::mem::transmute(at) };
                    let mut got = Vec::new();
                    loop {
                        match take(addr) {
                            0 => break got,
                            v => got.push(v),
                        }
                    }
                })
            })
            .collect();
        let mut all: Vec<u64> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
        all.sort_unstable();
        assert_eq!(all, (1..=2000).collect::<Vec<u64>>());
    }

    /// The entity as the setter reads it: the slots' words at +0x58 of each
    /// 0xA0-byte record, and the whole entity's word at +0x7678.
    #[test]
    fn the_tested_bit_sets_what_the_title_s_sets() {
        static BITS: AtomicU32 = AtomicU32::new(0);
        let title = block(0x1000);
        put(title, &BIT);
        let tested = block(0x1000);
        put(tested, &BIT_TESTED);
        let phases = block(0x1000);
        put(phases, &by_phases(Phases { bits: BITS.as_ptr() as usize, mask: 2 }, &BIT_TESTED, &BIT));
        let run = |code: usize, handle: u32| -> (Vec<u32>, u32) {
            // A slot of 503 records of 0xA0 bytes, each a word array at +0x58
            // (the same one here), the whole entity's at +0x7678 (over one of
            // them, as in the title's layout read).
            let mut words = vec![0u32; 32 * 1024];
            words[3] = 0x10;
            let mut whole = vec![0u32; 0x104950 / 4 + 1];
            let mut entity = vec![0u8; 503 * 0xA0 + 0x60];
            for record in 0..503 {
                entity[record * 0xA0 + 0x58..record * 0xA0 + 0x60].copy_from_slice(&(words.as_mut_ptr() as u64).to_le_bytes());
            }
            entity[0x7678..0x7680].copy_from_slice(&(whole.as_mut_ptr() as u64).to_le_bytes());
            // SAFETY: the leaf, `fn(entity, handle)`, over our buffers.
            let set: extern "win64" fn(*mut u8, u32) = unsafe { std::mem::transmute(code) };
            set(entity.as_mut_ptr(), handle);
            let mark = whole[0x104948 / 4];
            whole[0x104948 / 4] = 0;
            (words.iter().chain(&whole).copied().collect::<Vec<u32>>(), mark)
        };
        for handle in [0, 1, 7, 0x1F6, 0x1F7, 0x3EE, 1000, 0x5_4321, 0x0FFF_FFFF, 0xFFFF_FFFF, 0x1234_5678] {
            let want = run(title, handle);
            assert_eq!(run(tested, handle), want, "{handle:#x}");
            for bits in [0, 2] {
                BITS.store(bits, Ordering::Relaxed);
                assert_eq!(run(phases, handle), want, "{handle:#x} by phases {bits}");
            }
        }
    }

    #[test]
    fn the_multiple_is_the_title_s() {
        let title = |a: u64, b: u64| -> Option<u64> {
            if a == 0 || b == 0 {
                return None;
            }
            let m = a.wrapping_mul(b) / gcd(a, b);
            (m != 0).then_some(m)
        };
        let some = [1u64, 2, 4, 8, 16, 0x30, 32, 64, 0x60, 128, 4096, 1 << 20, 1 << 40, 1 << 57, 1 << 58, 1 << 63, 3, 12, 100, 0];
        for &a in &some {
            for &b in &some {
                assert_eq!(multiple(a, b), title(a, b), "{a:#x} {b:#x}");
            }
        }
        assert_eq!(gcd(0x30, 0x40), 0x10);
        assert_eq!(gcd(0, 5), 5);
    }

    #[test]
    fn the_alignments_are_the_title_s() {
        let up = |off: u64, delta: u64, align: u64| {
            let at = delta.wrapping_add(off);
            if at % align == 0 { off } else { align.wrapping_add(off).wrapping_sub(1).wrapping_sub(align.wrapping_add(at).wrapping_sub(1) % align) }
        };
        let down = |off: u64, delta: u64, align: u64| off.wrapping_sub(delta.wrapping_add(off) % align);
        for align in [1u64, 16, 0x30, 64, 0x60, 4096] {
            for delta in [0u64, 5, 0x30, 0x7FFF_1234_5678, u64::MAX - 7] {
                for off in [0u64, 1, 0x2F, 0x30, 0x1000, 0x7FFF_FF80] {
                    assert_eq!(align_up(off, delta, align), up(off, delta, align));
                    assert_eq!(align_down(off, delta, align), down(off, delta, align));
                }
            }
        }
    }

    #[test]
    fn the_bump_places_as_the_title_and_refuses_what_does_not_fit() {
        let state = AtomicU64::new(0x1000 | (0x8000 << 32));
        assert_eq!(bump(&state, 0x100, false, 0, 0x40), Some(0x1000));
        assert_eq!(state.load(Ordering::Relaxed), 0x1100 | (0x8000 << 32));
        // Reverse: from the top, in steps of 128, aligned below.
        assert_eq!(bump(&state, 0x10, true, 0, 0x40), Some(0x7F80));
        assert_eq!(state.load(Ordering::Relaxed), 0x1100 | (0x7F80 << 32));
        // An unaligned base moves the offset.
        let state = AtomicU64::new(0x10 | (0x1000 << 32));
        assert_eq!(bump(&state, 8, false, 0x08, 0x30), Some(0x28));
        // What does not fit goes to the title.
        let state = AtomicU64::new(0x0FF0 | (0x1000 << 32));
        assert_eq!(bump(&state, 0x20, false, 0, 0x10), None);
        assert_eq!(bump(&state, 0x100, true, 0, 0x10), None);
        assert_eq!(state.load(Ordering::Relaxed), 0x0FF0 | (0x1000 << 32));
        assert_eq!(bump(&AtomicU64::new(0x2000 | (0x1000 << 32)), 1, false, 0, 1), None, "crossed halves");
        assert_eq!(bump(&AtomicU64::new(0x8000_0000), 1, false, 0, 1), None, "past 31 bits");
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds() {
        let base = crate::title_exe::mapped();
        // SAFETY: bytes of the copy.
        unsafe {
            for (rva, bytes) in [
                (LOCK_SPIN_AT, &LOCK_SPIN[..]),
                (LOCK_SLOW, &LOCK_SLOW_BYTES[..]),
                (LOCK_ACQUIRED, &LOCK_ACQUIRED_BYTES[..]),
                (PAUSE_LEAF, &PAUSE_LEAF_BYTES[..]),
                (POP_AT, &POP[..]),
                (BIT_AT, &BIT[..]),
                (HEAP_AT, &HEAP_ENTRY[..]),
                (HEAP_REVERSE_AT, &HEAP_REVERSE[..]),
                (HEAP_FORWARD_AT, &HEAP_FORWARD[..]),
            ] {
                assert!(holds(base, rva, bytes), "{rva:#x}");
            }
            for (rva, lea, table) in HEAP_LEAS {
                assert!(holds(base, rva, &lea), "{rva:#x}");
                let d = i32::from_le_bytes([lea[3], lea[4], lea[5], lea[6]]);
                assert_eq!((rva + 7).wrapping_add_signed(d as isize), table);
            }
        }
    }

    /// The title's own leaves, run in the copy of the executable, against
    /// the rewritten ones: the same answers.
    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_title_s_leaves_answer_as_the_rewritten_ones() {
        let base = crate::title_exe::mapped();
        // SAFETY: leaves of the copy that call nothing.
        let (up, down): (extern "win64" fn(u64, u64, u64) -> u64, extern "win64" fn(u64, u64, u64) -> u64) =
            unsafe { (std::mem::transmute(base + 0x55B_0890), std::mem::transmute(base + 0x55B_0C00)) };
        for align in [1u64, 16, 0x30, 64, 0x60, 4096] {
            for delta in [0u64, 5, 0x30, 0x7FFF_1234_5678] {
                for off in [0u64, 1, 0x2F, 0x30, 0x1000, 0x7FFF_FF80] {
                    assert_eq!(align_up(off, delta, align), up(off, delta, align));
                    assert_eq!(align_down(off, delta, align), down(off, delta, align));
                }
            }
        }
        // The take of the copy, against the queue of the tests above (the
        // setter of the copy is `BIT` byte for byte, `the_bytes_are_the_builds`,
        // and `BIT` is set against `BIT_TESTED` in a block of ours above).
        // SAFETY: as above.
        let take: extern "win64" fn(*mut Queue) -> u64 = unsafe { std::mem::transmute(base + POP_AT) };
        let mut q = queue();
        push(&mut q, 0, 5);
        assert_eq!((take(&mut *q), take(&mut *q)), (5, 0));
    }

    /// The title's allocation, run in the copy over heaps set up in it,
    /// against the hook's: the same address and the same state word after.
    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_title_s_heap_places_where_the_hook_does() {
        let base = crate::title_exe::mapped();
        for (slot, (_, _, table)) in heap::TABLES.iter().zip(&HEAP_LEAS) {
            slot.store(base + table, Ordering::Relaxed);
        }
        heap::PHASE.store(u32::MAX, Ordering::Relaxed);
        // What the hook falls back on: the copy's function, not detoured.
        heap::ORIGINAL.store(base + HEAP_AT, Ordering::Release);
        // SAFETY: the function of the copy, with its own signature.
        let title: extern "win64" fn(u64, u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(base + HEAP_AT) };
        let [aligns, biases, bases, buffers, states] = HEAP_LEAS.map(|(_, _, t)| base + t);
        let heap_no = 2usize;
        let heap_base = 0x1234_5000u64;
        let cases = [(1u64, 0x10u64), (2, 0x30), (3, 0x40), (4, 0x1000), (5, 1), (6, 0x60)];
        let to_title = heap::TO_TITLE.load(Ordering::Relaxed);
        for (class, class_align) in cases {
            for asked in [1u64, 8, 16, 0x30, 64, 256] {
                for reverse in [0u64, 1] {
                    for size in [1u64, 0x18, 0x30, 0x41, 0x200] {
                        for bias in [0u32, 0x8, 0x28] {
                            let start = 0x100u64 | (0x0010_0000 << 32);
                            // SAFETY: the copy's tables, written as the title's own code would.
                            unsafe {
                                *((aligns + class as usize * 8) as *mut u64) = class_align;
                                *((biases + heap_no * 4) as *mut u32) = bias;
                                *((bases + heap_no * 8) as *mut u64) = heap_base;
                                *((buffers + heap_no * HEAP_BUFFER_STRIDE) as *mut u64) = heap_base - 0x40;
                                *((states + heap_no * 8) as *mut u64) = start;
                            }
                            let got = title(size, reverse, class, asked, heap_no as u64);
                            // SAFETY: as above.
                            let after = unsafe { *((states + heap_no * 8) as *const u64) };
                            unsafe { *((states + heap_no * 8) as *mut u64) = start };
                            let ours = heap::alloc(size, reverse, class, asked, heap_no as u64);
                            let ours_after = unsafe { *((states + heap_no * 8) as *const u64) };
                            assert_eq!((ours, ours_after), (got, after), "class {class} {class_align:#x} asked {asked:#x} rev {reverse} size {size:#x} bias {bias:#x}");
                            // The hook placed it itself: nothing went to the title's function.
                            assert_eq!(heap::TO_TITLE.load(Ordering::Relaxed), to_title, "class {class} asked {asked:#x} rev {reverse} size {size:#x}");
                            assert_ne!(ours, 0);
                        }
                    }
                }
            }
        }
    }
}
