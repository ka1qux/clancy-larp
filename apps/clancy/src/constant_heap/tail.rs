//! A tail for the title's heap of per-instance shader constants, with
//! `CLANCY_CONSTANT_HEAP_TAIL=1` (experimental, off by default): room for
//! the blocks the heap has none for.
//!
//! A far camera with a narrow field of view (a scope, binoculars, the
//! phone's zoom) empties the 18 MiB heap, and the title's allocator
//! (+0xF9F00) then fails without a word: it claims every unit and hands out
//! the 16 bytes before the heap, which every caller writes through. What
//! follows is freezes of seconds, then the title's trap or a lost device.
//!
//! **Where the tail lies.** The card reads the heap through one buffer the
//! title makes at the address of its graphics regions, as wide as their
//! reservation; the layer feeds that range as part of the graphics heap
//! (`clancy_gpu::heapfeed`). So the call that reserves the regions is asked
//! a last arena [`TAIL`] bytes larger than the title's configuration makes
//! it (the stack argument, `clancy_game::hooks::ConstantHeapTail`), while
//! the title's own record of the arena keeps its size. The title reserves,
//! pages and maps the tail with the arena, the buffer and the fed heap span
//! it, and nothing the title lays out moves or reaches it. It costs its
//! 32 MiB of memory from the start, and of the card's where the fed heap is
//! on the card. Where the reservation with the tail is refused (it lies
//! below 4 GiB), a stub at its call asks again without the tail and gives
//! the title back the sizes it would have had: the title starts with no
//! tail, which is said.
//!
//! **The blocks.** Where the allocator finds no run, and where it finds
//! every unit used (from which it would read far past its bitmap), a call
//! goes to a thunk of ours that asks [`give`] for the block: from the tail,
//! opened 4 MiB at a time (`super::overflow`), it leaves through the
//! allocator's end as the heap's blocks do. With the tail spent, or not
//! found, each place does what the title's two instructions there did and
//! goes on where they went. The title's free
//! ([`freed`]) passes a block of the heap on to the title's code, gives a
//! block of the tail back to it, and leaves any other block alone, where
//! the title's free would set bits far past its bitmap.
//!
//! Build 1.0.2.1 only: every site is compared with the image before
//! anything is written, and nothing is written where one differs. While the
//! heap has room, nothing of this runs but the free's one comparison.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use clancy_game::hooks::{ConstantHeap, ConstantHeapTail};
use clancy_game::subrender::Site;

use super::overflow::{Overflow, STEP, UNIT};

pub(crate) const SWITCH: &str = "CLANCY_CONSTANT_HEAP_TAIL";

/// The bytes the last graphics arena is asked larger than the title makes
/// it: 32 MiB, near twice the heap.
pub(crate) const TAIL: usize = 32 << 20;

/// The title's page, on which its arenas lie.
const PAGE: usize = 64 << 10;

/// The card reads a block as a 32-bit offset from the start of the
/// regions' buffer, which lies below 4 GiB: so must the tail's end.
const BELOW: usize = 1 << 32;

/// Where the image is and the globals the hooks read, set before the first
/// hook is written.
#[derive(Debug, Clone, Copy)]
struct Place {
    base: usize,
    /// The heap's first byte, its bytes in the eight after it.
    heap: usize,
    last_arena: usize,
    arena_sizes: usize,
}

static PLACE: OnceLock<Place> = OnceLock::new();

/// The free as it was.
static FREE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The allocator's end, where the thunks send a block given from the tail.
static GIVEN_AT: AtomicUsize = AtomicUsize::new(0);

/// Where the allocator's own jump at the place that finds every unit used
/// goes on (+0xFA005).
static ALL_USED_BACK: AtomicUsize = AtomicUsize::new(0);

/// The title's `XMemVirtualAlloc`, which the reservation stub calls.
static VIRTUAL_ALLOC: AtomicUsize = AtomicUsize::new(0);

/// Set to 1 by the stub that adds the tail to the last arena's size: the
/// call that reserves the regions was asked for the tail.
static ASKED: AtomicU8 = AtomicU8::new(0);

/// Every hook is in.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// The tail, made at the first block it is asked for.
static OVERFLOW: Mutex<Option<Overflow>> = Mutex::new(None);

/// The tail was looked for and refused: blocks are not asked of it again.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Said once each: the tail spent; the regions found elsewhere than the
/// tail's.
static SPENT: AtomicBool = AtomicBool::new(false);
static MOVED: AtomicBool = AtomicBool::new(false);

/// What the watch shows, stored as the tail changes: its bytes open, in
/// use and the most in use at once, the blocks given, the blocks freed that
/// were neither the heap's nor the tail's, and the requests the tail had no
/// room for.
static OPEN: AtomicU64 = AtomicU64::new(0);
static USED: AtomicU64 = AtomicU64::new(0);
static MOST: AtomicU64 = AtomicU64::new(0);
static GIVEN: AtomicU64 = AtomicU64::new(0);
static STRANGERS: AtomicU64 = AtomicU64::new(0);
static NO_ROOM: AtomicU64 = AtomicU64::new(0);

/// The tail's use for the watch's lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Usage {
    pub open: u64,
    pub used: u64,
    pub most: u64,
    pub given: u64,
    pub strangers: u64,
    pub no_room: u64,
}

/// Whether the tail's hooks are in.
pub(crate) fn installed() -> bool {
    INSTALLED.load(Ordering::Acquire)
}

/// The tail's use, once its hooks are in.
pub(crate) fn usage() -> Option<Usage> {
    installed().then(|| Usage {
        open: OPEN.load(Ordering::Relaxed),
        used: USED.load(Ordering::Relaxed),
        most: MOST.load(Ordering::Relaxed),
        given: GIVEN.load(Ordering::Relaxed),
        strangers: STRANGERS.load(Ordering::Relaxed),
        no_room: NO_ROOM.load(Ordering::Relaxed),
    })
}

fn overflow() -> MutexGuard<'static, Option<Overflow>> {
    OVERFLOW.lock().unwrap_or_else(PoisonError::into_inner)
}

fn publish(overflow: &Overflow) {
    let (open, used, most, given) = overflow.counts();
    OPEN.store(open as u64, Ordering::Relaxed);
    USED.store(used as u64, Ordering::Relaxed);
    MOST.store(most as u64, Ordering::Relaxed);
    GIVEN.store(given, Ordering::Relaxed);
}

/// What [`install`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// `CLANCY_CONSTANT_HEAP_TAIL` unset or off.
    Off,
    /// A build we have no sites for.
    Unknown,
    /// The image differs from the build's bytes at this offset.
    Differs(usize),
    Install,
}

/// What to do: with the switch `on`, a table for the build (`known`) and
/// the first site where the image differs (asked only then).
fn decide(on: bool, known: bool, differs: impl FnOnce() -> Option<usize>) -> Decision {
    if !on {
        return Decision::Off;
    }
    if !known {
        return Decision::Unknown;
    }
    match differs() {
        Some(rva) => Decision::Differs(rva),
        None => Decision::Install,
    }
}

/// The sites [`install`] compares, those it writes among them.
fn sites(t: &ConstantHeapTail) -> [Site; 11] {
    let [a, b, c, d] = t.checked;
    [a, b, c, d, t.reserve, t.virtual_alloc, t.last_size, t.no_run, t.all_used, t.given, t.free]
}

/// The first site whose bytes in the image are not the build's, as
/// `read(rva, len)` gives them (none where they cannot be read).
fn first_differing<'a>(sites: &[Site], read: impl Fn(usize, usize) -> Option<&'a [u8]>) -> Option<usize> {
    sites.iter().find(|s| read(s.rva, s.old.len()) != Some(s.old)).map(|s| s.rva)
}

/// Where the tail starts: the last arena's end by the title's record of it
/// (`last`, `bytes`), on a page, the tail's end below 4 GiB; none
/// otherwise, as while the regions are not made.
fn tail_start(last: usize, bytes: usize) -> Option<usize> {
    let start = last.checked_add(bytes)?;
    let end = start.checked_add(TAIL)?;
    (last != 0 && bytes != 0 && start.is_multiple_of(PAGE) && end <= BELOW).then_some(start)
}

/// The units the title's free counts in `bytes` rounded up to `unit`, as
/// its own code works them out (a 32-bit count, none where it is not
/// positive).
fn units_freed(bytes: usize, unit: usize) -> Option<usize> {
    let rounded = bytes.wrapping_add(unit).wrapping_sub(1) & unit.wrapping_neg();
    let units = (rounded.wrapping_add(UNIT - 1) >> 4) as u32 as i32;
    (units > 0).then_some(units as usize)
}

/// Whether `block` lies in the heap of `bytes` from `start`.
fn in_heap(block: usize, start: usize, bytes: usize) -> bool {
    block.wrapping_sub(start) < bytes
}

/// A word of the title's image.
///
/// # Safety
/// `at` is an aligned global of the mapped image.
unsafe fn word(at: usize) -> usize {
    // SAFETY: by the contract.
    unsafe { (at as *const usize).read_volatile() }
}

/// Whether every page of `[start, start + len)` is committed and not
/// `PAGE_NOACCESS`.
fn mapped(start: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualQuery};
    let end = start.saturating_add(len);
    let mut at = start;
    while at < end {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query of our own process's memory into `info`.
        let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.State != MEM_COMMIT || info.Protect & 0xFF == PAGE_NOACCESS || info.Protect == 0 {
            return false;
        }
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= at {
            return false;
        }
        at = next;
    }
    true
}

/// Where the tail lies in the image at `p`, or why it is not there.
fn find_tail(p: &Place) -> Result<usize, &'static str> {
    if ASKED.load(Ordering::Acquire) == 0 {
        return Err("the graphics regions were made without it");
    }
    // SAFETY: globals of the mapped image, aligned.
    let (last, bytes) = unsafe { (word(p.base + p.last_arena), word(p.base + p.arena_sizes + 8)) };
    let start = tail_start(last, bytes).ok_or("the title's record of its last graphics arena is not as read")?;
    if !mapped(start, TAIL) {
        return Err("its memory is not mapped");
    }
    Ok(start)
}

/// Called by the thunk where the allocator found no room, with the units
/// asked: the block's address in the tail, or 0 for the allocator's own
/// path (the tail refused, moved or spent).
extern "C" fn give(units: u64) -> u64 {
    #[cfg(test)]
    {
        if let Some(answer) = tests::ANSWER.with(std::cell::Cell::get) {
            return answer(units);
        }
    }
    let Some(p) = PLACE.get() else {
        return 0;
    };
    let Some(units) = usize::try_from(units).ok().filter(|&u| u > 0 && u <= TAIL / UNIT) else {
        return 0;
    };
    if REFUSED.load(Ordering::Relaxed) {
        NO_ROOM.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    let mut held = overflow();
    if held.is_none() {
        match find_tail(p) {
            Ok(start) => *held = Some(Overflow::new(start, TAIL)),
            Err(why) => {
                drop(held);
                if !REFUSED.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        "constant heap: the heap had no room and its tail is not there ({why}); the title's allocator goes on as it was written ({SWITCH})"
                    );
                }
                NO_ROOM.fetch_add(1, Ordering::Relaxed);
                return 0;
            }
        }
    }
    let Some(o) = held.as_mut() else {
        return 0;
    };
    // The regions are made once, at the start: elsewhere now, the tail
    // is not after them.
    // SAFETY: globals of the mapped image, aligned.
    let now = unsafe { tail_start(word(p.base + p.last_arena), word(p.base + p.arena_sizes + 8)) };
    let (start, _) = o.span();
    if now != Some(start) {
        drop(held);
        if !MOVED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "constant heap: the title's graphics regions are no longer where the tail was found ({start:#x}); no block is given from it ({SWITCH})"
            );
        }
        NO_ROOM.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    let opened = o.counts().0;
    let at = o.give(units);
    publish(o);
    let (open, used, most, _) = o.counts();
    drop(held);
    let Some(at) = at else {
        NO_ROOM.fetch_add(1, Ordering::Relaxed);
        if !SPENT.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "constant heap: the heap and its tail ({} MiB) have no room for {units} units; the title's allocator goes on as it was written ({SWITCH})",
                TAIL >> 20
            );
        }
        return 0;
    };
    if open != opened {
        tracing::info!(
            "constant heap: the heap had no room; its tail is open to {} of {} MiB ({} KiB in use, the most {} KiB) ({SWITCH})",
            open >> 20,
            TAIL >> 20,
            used >> 10,
            most >> 10
        );
    }
    at as u64
}

/// In place of the title's free `(block, bytes, unit)`: a block of the heap
/// goes on to the title's code; one of the tail goes back to it; any other
/// is left alone (counted, said once).
extern "system" fn freed(block: usize, bytes: usize, unit: usize) {
    let Some(p) = PLACE.get() else {
        return;
    };
    // SAFETY: globals of the mapped image, aligned; the title stores them
    // once as it makes the heap.
    let (start, len) = unsafe { (word(p.base + p.heap), word(p.base + p.heap + 8)) };
    if in_heap(block, start, len) {
        let at = FREE_ORIGINAL.load(Ordering::Acquire);
        // SAFETY: the free as it was, stored by the detour before this hook
        // could be reached; the same signature.
        let original = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize, usize)>(at) };
        original(block, bytes, unit);
        return;
    }
    let Some(units) = units_freed(bytes, unit) else {
        return;
    };
    let mut held = overflow();
    if let Some(o) = held.as_mut()
        && o.take_back(block, units)
    {
        publish(o);
        return;
    }
    drop(held);
    if STRANGERS.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!(
            "constant heap: the title frees a block that is neither the heap's nor its tail's ({block:#x}, {bytes} bytes); left alone ({SWITCH})"
        );
    }
}

/// Called by the reservation stub once the title's graphics regions were
/// reserved without the tail, the reservation with it refused.
extern "C" fn reserved_without_tail() {
    tracing::warn!(
        "constant heap: the graphics regions could not be reserved with the tail ({} MiB more below 4 GiB); reserved without it, the title starts with no tail ({SWITCH})",
        TAIL >> 20
    );
}

unsafe extern "C" {
    fn clancy_constant_heap_room();
    fn clancy_constant_heap_room_all_used();
    fn clancy_constant_heap_reserve();
}

/// The two thunks' body after their prologue: the registers the
/// allocator's path needs and `xmm0` to `xmm5` kept, `give` asked for the
/// units in `rdx`; a block leaves through the allocator's end
/// (`GIVEN_AT`) with `rcx` as it was and the call's return address
/// dropped, as the allocator's own blocks do. No block: on at `2:` with
/// every register back and `rsp` at the return address.
macro_rules! room_body {
    () => {
        "
    push rax
    push rcx
    push rdx
    push r8
    push r9
    push r10
    push r11
    lea rsp, [rsp - 0x80]
    and rsp, -16
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    movups [rsp + 0x60], xmm4
    movups [rsp + 0x70], xmm5
    mov rcx, rdx
    call {give}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    movups xmm4, [rsp + 0x60]
    movups xmm5, [rsp + 0x70]
    test rax, rax
    jz 2f
    mov rcx, [rbp - 16]
    mov r11, [rip + {given_at}]
    mov rsp, rbp
    pop rbp
    add rsp, 8
    jmp r11
2:
    lea rsp, [rbp - 56]
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdx
    pop rcx
    pop rax
    pop rbp
"
    };
}

// The two thunks reached from the allocator where it found no room (a call
// in place of its instructions there, through a jump near it): `rcx` is
// where the block goes, `rdx` the units asked, `rax` the cursor the
// allocator's compare-exchange expects, and `r8` to `r11` what its search
// goes on with. `rbp` is their frame (unwind codes say so, so a walk of the
// stack from `give` reaches the allocator and its callers). Where `give`
// has no block, each does what the instructions it stands for did and goes
// on where they went:
// - where the second pass found no run (+0xFA018): `mov r8d, -1; mov r14d,
//   r15d`, back after the call (four `nop`s, then +0xFA021);
// - where every word is zero (+0xF9FE9): `mov r14d, -1` and on at the
//   allocator's own jump's target (`ALL_USED_BACK`), the return address
//   replaced by it (`r14` is set there anyway).
//
// And the stub at the reservation of the graphics regions' placeholder
// (+0x1E8649A, a call in place of the call of `XMemVirtualAlloc`, the
// fifth argument on the stack): the call made as it was; refused, with the
// tail asked for and in the size (`rdx`, from the caller's `rsi`), it is
// made again without the tail, and where that is given, the caller's `rsi`
// and its last arena's size on its stack (`[rbp+0x80]`, the reservation
// function's frame) lose the tail too, so all it does after (the split of
// the placeholder, the last arena's part, its pages, the buffer's width)
// is as with no tail; the tail is no longer asked for, and it is said.
std::arch::global_asm!(
    concat!(
        "
    .globl clancy_constant_heap_room
    .def clancy_constant_heap_room; .scl 2; .type 32; .endef
    .seh_proc clancy_constant_heap_room
clancy_constant_heap_room:
    push rbp
    .seh_pushreg rbp
    mov rbp, rsp
    .seh_setframe rbp, 0
    .seh_endprologue
",
        room_body!(),
        "
    mov r8d, -1
    mov r14d, r15d
    ret
    .seh_endproc

    .globl clancy_constant_heap_room_all_used
    .def clancy_constant_heap_room_all_used; .scl 2; .type 32; .endef
    .seh_proc clancy_constant_heap_room_all_used
clancy_constant_heap_room_all_used:
    push rbp
    .seh_pushreg rbp
    mov rbp, rsp
    .seh_setframe rbp, 0
    .seh_endprologue
",
        room_body!(),
        "
    mov r14, [rip + {all_used_back}]
    mov [rsp], r14
    mov r14d, -1
    ret
    .seh_endproc

    .globl clancy_constant_heap_reserve
    .def clancy_constant_heap_reserve; .scl 2; .type 32; .endef
    .seh_proc clancy_constant_heap_reserve
clancy_constant_heap_reserve:
    push rbx
    .seh_pushreg rbx
    sub rsp, 0x50
    .seh_stackalloc 0x50
    .seh_endprologue
    mov [rsp + 0x28], rcx
    mov [rsp + 0x30], r8
    mov [rsp + 0x38], r9
    mov rbx, rdx
    mov rax, [rsp + 0x80]
    mov [rsp + 0x20], rax
    call qword ptr [rip + {virtual_alloc}]
    test rax, rax
    jnz 3f
    cmp byte ptr [rip + {asked}], 0
    je 3f
    cmp rbx, {tail}
    jbe 3f
    sub rbx, {tail}
    mov rcx, [rsp + 0x28]
    mov rdx, rbx
    mov r8, [rsp + 0x30]
    mov r9, [rsp + 0x38]
    mov rax, [rsp + 0x80]
    mov [rsp + 0x20], rax
    call qword ptr [rip + {virtual_alloc}]
    test rax, rax
    jz 3f
    sub rsi, {tail}
    sub qword ptr [rbp + 0x80], {tail}
    mov byte ptr [rip + {asked}], 0
    mov [rsp + 0x28], rax
    call {without}
    mov rax, [rsp + 0x28]
3:
    add rsp, 0x50
    pop rbx
    ret
    .seh_endproc
"
    ),
    give = sym give,
    given_at = sym GIVEN_AT,
    all_used_back = sym ALL_USED_BACK,
    virtual_alloc = sym VIRTUAL_ALLOC,
    asked = sym ASKED,
    tail = const TAIL,
    without = sym reserved_without_tail,
);

/// `jmp [rip+0]` and `to`: the stub the call at the allocator's site
/// reaches, near it, on to the thunk.
fn jump_to(to: usize) -> Vec<u8> {
    let mut code = vec![0xFF, 0x25, 0, 0, 0, 0];
    code.extend_from_slice(&(to as u64).to_le_bytes());
    code
}

/// The stub in place of the last arena's size stored as the call's fifth
/// argument: the store itself, past the stub's return address
/// (`vpextrq [rsp+0x28], xmm6, 1`), [`TAIL`] added to it, and 1 stored at
/// `asked` with `rax` kept.
fn argument_stub(asked: usize) -> Vec<u8> {
    let mut code = vec![0xC4, 0xE3, 0xF9, 0x16, 0x74, 0x24, 0x28, 0x01];
    code.extend_from_slice(&[0x48, 0x81, 0x44, 0x24, 0x28]);
    code.extend_from_slice(&(TAIL as u32).to_le_bytes());
    code.extend_from_slice(&[0x50, 0x48, 0xB8]);
    code.extend_from_slice(&(asked as u64).to_le_bytes());
    code.extend_from_slice(&[0xC6, 0x00, 0x01, 0x58, 0xC3]);
    code
}

/// Where a short jump ends with these bytes at `at` (`EB rel8`).
fn short_jump_target(at: usize, code: &[u8]) -> Option<usize> {
    match code {
        [0xEB, rel, ..] => (at + 2).checked_add_signed(isize::from(*rel as i8)),
        _ => None,
    }
}

/// Where the five-byte call `code` at `at` goes.
fn call_target(at: usize, code: &[u8; 5]) -> Option<usize> {
    (code[0] == 0xE8).then(|| (at + 5).wrapping_add_signed(i32::from_le_bytes([code[1], code[2], code[3], code[4]]) as isize))
}

/// What `error` stopped writing at `what`, for the log.
fn failed(what: &'static str) -> impl Fn(clancy_loader::DetourError) -> String {
    move |e| format!("{what}: {e}")
}

/// Writes the hooks into the image at `base`: the free's detour first (no
/// block of the tail exists before the allocator can give one), then the
/// two places that find no room, the reservation's fallback, and last the
/// tail in the last arena's size (without which nothing asks for it).
///
/// # Safety
/// The image at `base` is the build's, its sites compared, and none of its
/// code runs yet.
unsafe fn hook(base: usize, t: &ConstantHeapTail) -> Result<(), String> {
    GIVEN_AT.store(base + t.given.rva, Ordering::Release);
    // SAFETY: the free's entry, compared; the hook has its signature.
    unsafe { clancy_loader::detour(base + t.free.rva, &t.free.old[..5], &[], freed as *const () as usize, &FREE_ORIGINAL) }
        .map_err(failed("the free"))?;
    let room = clancy_constant_heap_room as *const () as usize;
    // SAFETY: whole instructions, compared, that no branch enters but at
    // their first; the thunk does what they did where it gives no block.
    unsafe { clancy_loader::call_stub(base + t.no_run.rva, t.no_run.old, &jump_to(room)) }
        .map_err(failed("the allocator where it finds no run"))?;
    let back = short_jump_target(t.all_used.rva + 6, &t.all_used.old[6..]).ok_or("the allocator's jump is not as read")?;
    ALL_USED_BACK.store(base + back, Ordering::Release);
    let room = clancy_constant_heap_room_all_used as *const () as usize;
    // SAFETY: whole instructions, compared, that no branch enters but at
    // their first; the thunk does what they did, jump included, where it
    // gives no block.
    unsafe { clancy_loader::call_stub(base + t.all_used.rva, t.all_used.old, &jump_to(room)) }
        .map_err(failed("the allocator where it finds every unit used"))?;
    let n = t.reserve.old.len();
    let at = t.reserve.rva + n - 5;
    let call: &[u8; 5] = t.reserve.old[n - 5..].try_into().map_err(|_| "the reservation's call is not as read")?;
    let alloc = call_target(at, call).ok_or("the reservation's call is not as read")?;
    VIRTUAL_ALLOC.store(base + alloc, Ordering::Release);
    // SAFETY: a direct call, compared; the stub calls what it named with
    // the same arguments, and changes the caller only as it says.
    unsafe { clancy_loader::call_site(base + at, call, clancy_constant_heap_reserve as *const () as usize) }
        .map_err(failed("the reservation of the graphics regions"))?;
    let asked = std::ptr::from_ref(&ASKED) as usize;
    // SAFETY: one whole instruction, compared, that no branch enters; the
    // stub does what it did and keeps every register.
    unsafe { clancy_loader::call_stub(base + t.last_size.rva, t.last_size.old, &argument_stub(asked)) }
        .map_err(failed("the last graphics arena's size"))
}

/// Gives the title's constant heap its tail in the image at `base` whose
/// original BLAKE3 is `blake3_hex`, with `CLANCY_CONSTANT_HEAP_TAIL=1`
/// (off by default): every site compared first, nothing written where one
/// differs or with the switch off. Call before the title runs.
pub(crate) fn install(blake3_hex: &str, base: usize) {
    let on = clancy_core::switch::on(SWITCH);
    let table: Option<(ConstantHeap, ConstantHeapTail)> = clancy_game::hooks::hooks(blake3_hex)
        .and_then(|h| h.constant_heap)
        .and_then(|c| c.tail.map(|t| (c, t)));
    let read = |rva: usize, len: usize| -> Option<&'static [u8]> {
        // SAFETY: inside the mapped image of the build the table is for
        // (every site lies in its code); code is readable.
        Some(unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) })
    };
    match decide(on, table.is_some(), || table.and_then(|(_, t)| first_differing(&sites(&t), read))) {
        Decision::Off => tracing::debug!("constant heap: no tail ({SWITCH}=1 asks for it)"),
        Decision::Unknown => tracing::debug!("constant heap: no tail, no sites for this build"),
        Decision::Differs(rva) => tracing::warn!(
            "constant heap: no tail, the title's code at title+{rva:#x} is not as read ({SWITCH})"
        ),
        Decision::Install => {
            let Some((c, t)) = table else {
                return;
            };
            let place = Place { base, heap: c.heap, last_arena: t.last_arena, arena_sizes: t.arena_sizes };
            if PLACE.set(place).is_err() {
                return;
            }
            // SAFETY: the build's image, its sites compared; no title code
            // runs yet.
            match unsafe { hook(base, &t) } {
                Ok(()) => {
                    INSTALLED.store(true, Ordering::Release);
                    tracing::info!(
                        "constant heap: a tail of {} MiB after the last graphics arena, opened {} MiB at a time, for the blocks the heap has no room for ({SWITCH}, experimental)",
                        TAIL >> 20,
                        STEP >> 20
                    );
                }
                Err(e) => tracing::warn!(
                    "constant heap: the tail could not be put in ({e}); what went in before stands, and the title's allocator keeps its own path ({SWITCH})"
                ),
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;
    use std::collections::HashMap;

    use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

    use super::*;

    thread_local! {
        /// What [`give`] answers on this thread, in place of the tail.
        pub(super) static ANSWER: Cell<Option<fn(u64) -> u64>> = const { Cell::new(None) };
    }

    fn table() -> (ConstantHeap, ConstantHeapTail) {
        let c = clancy_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
            .and_then(|h| h.constant_heap)
            .expect("1.0.2.1 constant heap");
        (c, c.tail.expect("1.0.2.1 constant heap tail"))
    }

    #[test]
    fn the_switch_and_the_build_decide_and_the_bytes_are_read_only_then() {
        let never = || -> Option<usize> { panic!("the image read with the tail off or the build unknown") };
        assert_eq!(decide(false, true, never), Decision::Off);
        assert_eq!(decide(false, false, never), Decision::Off);
        assert_eq!(decide(true, false, never), Decision::Unknown);
        assert_eq!(decide(true, true, || Some(0xFA018)), Decision::Differs(0xFA018));
        assert_eq!(decide(true, true, || None), Decision::Install);
    }

    #[test]
    fn every_site_is_compared_and_one_byte_off_is_refused() {
        let (_, t) = table();
        let all = sites(&t);
        let image: HashMap<usize, Vec<u8>> = all.iter().map(|s| (s.rva, s.old.to_vec())).collect();
        let read = |image: &HashMap<usize, Vec<u8>>, rva: usize, len: usize| image.get(&rva).filter(|b| b.len() == len).cloned();
        let differs = |image: &HashMap<usize, Vec<u8>>| {
            let owned: Vec<(usize, Option<Vec<u8>>)> = all.iter().map(|s| (s.rva, read(image, s.rva, s.old.len()))).collect();
            first_differing(&all, |rva, _| owned.iter().find(|(r, _)| *r == rva).and_then(|(_, b)| b.as_deref()))
        };
        assert_eq!(differs(&image), None);
        for s in &all {
            for at in [0, s.old.len() - 1] {
                let mut changed = image.clone();
                changed.get_mut(&s.rva).unwrap()[at] ^= 0x01;
                assert_eq!(differs(&changed), Some(s.rva), "{:#x}+{at}", s.rva);
            }
            // A site that cannot be read counts as differing.
            let mut missing = image.clone();
            missing.remove(&s.rva);
            assert_eq!(differs(&missing), Some(s.rva));
        }
        // The writes cover what the table names: the free's detour moves
        // the `lea` alone, and both calls fit their sites.
        assert_eq!(&t.free.old[..5], &[0x4A, 0x8D, 0x44, 0x02, 0xFF]);
        assert!(t.no_run.old.len() >= 5 && t.last_size.old.len() >= 5);
    }

    #[test]
    fn the_tail_starts_at_the_last_arenas_end_on_a_page_below_4_gib() {
        assert_eq!(tail_start(0x1_0000_0000 - 0x1000_0000, 0x200_0000), Some(0xF200_0000));
        assert_eq!(tail_start(0x4000_0000, 0x10_0000), Some(0x4010_0000));
        assert_eq!(tail_start(0, 0x10_0000), None, "the regions not made");
        assert_eq!(tail_start(0x4000_0000, 0), None);
        assert_eq!(tail_start(0x4000_0000, 0x1000), None, "not on a page");
        assert_eq!(tail_start(BELOW - TAIL - PAGE, PAGE), Some(BELOW - TAIL), "the tail ends at 4 GiB");
        assert_eq!(tail_start(BELOW - TAIL, PAGE), None, "past 4 GiB");
        assert_eq!(tail_start(usize::MAX - PAGE + 1, PAGE), None);
    }

    #[test]
    fn the_free_counts_units_as_the_titles_code_does() {
        assert_eq!(units_freed(0, 16), None);
        assert_eq!(units_freed(1, 16), Some(1));
        assert_eq!(units_freed(16, 16), Some(1));
        assert_eq!(units_freed(17, 16), Some(2));
        assert_eq!(units_freed(4096 * 16, 16), Some(4096));
        // Rounded to a larger unit first.
        assert_eq!(units_freed(1, 256), Some(16));
        assert_eq!(units_freed(257, 256), Some(32));
        // A count that is not positive as 32 bits frees nothing.
        assert_eq!(units_freed(1 << 35, 16), None);
        assert_eq!(units_freed(usize::MAX - 64, 16), None);
    }

    #[test]
    fn a_block_is_the_heaps_only_inside_it() {
        let (start, bytes) = (0x3000_0000, 18 << 20);
        assert!(in_heap(start, start, bytes));
        assert!(in_heap(start + bytes - 16, start, bytes));
        assert!(!in_heap(start - 16, start, bytes), "the block the title's allocator hands out with no room");
        assert!(!in_heap(start + bytes, start, bytes), "the tail or any block past the heap");
        assert!(!in_heap(start, 0, 0), "no heap");
    }

    fn decode(code: &[u8]) -> Vec<Instruction> {
        let mut decoder = Decoder::with_ip(64, code, 0x1000, DecoderOptions::NONE);
        let mut out = Vec::new();
        while decoder.can_decode() {
            let i = decoder.decode();
            assert!(!i.is_invalid(), "{code:02x?}");
            out.push(i);
        }
        out
    }

    #[test]
    fn the_argument_stub_stores_the_size_past_its_return_adds_the_tail_and_says_so() {
        let asked = 0x1234_5678_9ABC_DEF0;
        let code = argument_stub(asked);
        let i = decode(&code);
        let mnemonics: Vec<Mnemonic> = i.iter().map(Instruction::mnemonic).collect();
        assert_eq!(
            mnemonics,
            [Mnemonic::Vpextrq, Mnemonic::Add, Mnemonic::Push, Mnemonic::Mov, Mnemonic::Mov, Mnemonic::Pop, Mnemonic::Ret]
        );
        // vpextrq [rsp+0x28], xmm6, 1: the title's store, 8 bytes further.
        assert_eq!((i[0].memory_base(), i[0].memory_displacement64()), (Register::RSP, 0x28));
        assert_eq!((i[0].op1_register(), i[0].immediate8()), (Register::XMM6, 1));
        // add qword [rsp+0x28], TAIL.
        assert_eq!((i[1].memory_base(), i[1].memory_displacement64(), i[1].immediate32to64()), (Register::RSP, 0x28, TAIL as i64));
        // push rax; mov rax, asked; mov byte [rax], 1; pop rax.
        assert_eq!(i[2].op0_register(), Register::RAX);
        assert_eq!((i[3].op0_register(), i[3].immediate64()), (Register::RAX, asked as u64));
        assert_eq!((i[4].memory_base(), i[4].op1_kind(), i[4].immediate8()), (Register::RAX, OpKind::Immediate8, 1));
        assert_eq!(i[5].op0_register(), Register::RAX);
        assert!(code.len() <= 48, "a call stub's room");
    }

    #[test]
    fn the_jumps_and_calls_go_where_the_title_s_did() {
        let code = jump_to(0x7FF6_1234_5678);
        let i = decode(&code[..6]);
        assert_eq!((i[0].mnemonic(), i[0].memory_base(), i[0].memory_displacement64()), (Mnemonic::Jmp, Register::RIP, 0x1006));
        assert_eq!(u64::from_le_bytes(code[6..].try_into().unwrap()), 0x7FF6_1234_5678);
        let (_, t) = table();
        // The allocator's own jump after `mov r14d, -1` goes on at +0xFA005.
        assert_eq!(short_jump_target(t.all_used.rva + 6, &t.all_used.old[6..]), Some(0xF_A005));
        assert_eq!(short_jump_target(0x1000, &[0xEB, 0xFE]), Some(0x1000));
        assert_eq!(short_jump_target(0x1000, &[0xE9, 0, 0, 0, 0]), None);
        // The reservation's call names the title's XMemVirtualAlloc.
        let n = t.reserve.old.len();
        let call: &[u8; 5] = t.reserve.old[n - 5..].try_into().unwrap();
        assert_eq!(call_target(t.reserve.rva + n - 5, call), Some(t.virtual_alloc.rva));
        assert_eq!(call_target(0x1000, &[0xE9, 0, 0, 0, 0]), None);
    }

    unsafe extern "C" {
        /// A thunk called as the allocator calls it: `(out, units, regs,
        /// which)`, 0 for the place with no run, else the place with every
        /// unit used; the block given or 0, and on the allocator's path the
        /// registers there into `regs`.
        fn clancy_test_room_caller(out: *mut [u64; 2], units: u64, regs: *mut [u64; 8], which: u64) -> u64;
        fn clancy_test_room_given();
        fn clancy_test_room_back();
        fn clancy_test_room_after_call();
        /// The reservation's stub called as the reservation function calls
        /// it, with `rsi` the size and `rbp` at `frame`: what it returns,
        /// `rsi` after it into `rsi_after`.
        fn clancy_test_reserve_caller(size: u64, frame: *mut [u64; 32], rsi_after: *mut u64) -> u64;
    }

    // The allocator's seven pushes (with unwind codes, so a walk of the
    // stack goes on past it), known values in the registers its path
    // reads, a call to either thunk; its path stores the registers (the
    // place with no run goes on after its call, the place with every unit
    // used where the allocator's jump goes, `ALL_USED_BACK` in the test),
    // its end (`GIVEN_AT` in the test) stores the block. And the
    // reservation function's call: `rsi` the size, `rbp` its frame, the
    // fifth argument on the stack.
    std::arch::global_asm!(
        "
    .globl clancy_test_room_caller
    .def clancy_test_room_caller; .scl 2; .type 32; .endef
    .seh_proc clancy_test_room_caller
clancy_test_room_caller:
    push r15
    .seh_pushreg r15
    push r14
    .seh_pushreg r14
    push r12
    .seh_pushreg r12
    push rsi
    .seh_pushreg rsi
    push rdi
    .seh_pushreg rdi
    push rbp
    .seh_pushreg rbp
    push rbx
    .seh_pushreg rbx
    .seh_endprologue
    mov r12, r8
    mov rdi, r9
    mov r15d, 0x1234
    mov r14, -1
    mov r8, 0x8888
    mov r9, 0x9999
    mov r10, 0x1010
    mov r11, 0x1111
    test rdi, rdi
    mov rax, 0xAAAA
    jnz 4f
    call clancy_constant_heap_room
    .globl clancy_test_room_after_call
clancy_test_room_after_call:
    jmp 5f
4:
    call clancy_constant_heap_room_all_used
    int3
    .globl clancy_test_room_back
clancy_test_room_back:
5:
    mov [r12], rax
    mov [r12 + 8], rcx
    mov [r12 + 16], rdx
    mov [r12 + 24], r8
    mov [r12 + 32], r9
    mov [r12 + 40], r10
    mov [r12 + 48], r11
    mov [r12 + 56], r14
    xor eax, eax
    jmp 3f
    .globl clancy_test_room_given
clancy_test_room_given:
    mov [rcx], rax
    mov qword ptr [rcx + 8], 0
3:
    pop rbx
    pop rbp
    pop rdi
    pop rsi
    pop r12
    pop r14
    pop r15
    ret
    .seh_endproc

    .globl clancy_test_reserve_caller
    .def clancy_test_reserve_caller; .scl 2; .type 32; .endef
clancy_test_reserve_caller:
    push rbp
    push rsi
    push rbx
    sub rsp, 0x30
    mov rbp, rdx
    mov rsi, rcx
    mov rbx, r8
    mov qword ptr [rsp + 0x20], 1
    mov rdx, rsi
    xor ecx, ecx
    mov r8d, 0x42000
    mov r9d, 7
    call clancy_constant_heap_reserve
    mov [rbx], rsi
    add rsp, 0x30
    pop rbx
    pop rsi
    pop rbp
    ret
    "
    );

    static UNITS_ASKED: AtomicU64 = AtomicU64::new(0);
    static WALKED_OUT: AtomicBool = AtomicBool::new(false);

    /// Whether a walk of the stack from here reaches the return address of
    /// the harness's call into the thunk: the thunk's unwind codes hold.
    fn walk_reaches_the_allocator() -> bool {
        use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
        let mut frames = [std::ptr::null_mut(); 32];
        // SAFETY: room for the frames asked.
        let n = unsafe { RtlCaptureStackBackTrace(0, 32, frames.as_mut_ptr(), std::ptr::null_mut()) };
        let back = clancy_test_room_after_call as *const () as usize;
        frames[..usize::from(n)].iter().any(|&f| f as usize == back)
    }

    #[test]
    fn the_thunks_give_a_block_through_the_allocators_end_or_do_what_the_title_did() {
        GIVEN_AT.store(clancy_test_room_given as *const () as usize, Ordering::Release);
        ALL_USED_BACK.store(clancy_test_room_back as *const () as usize, Ordering::Release);
        let mut out = [7u64, 7];
        let out_at = std::ptr::from_mut(&mut out) as u64;
        // No block where the second pass found no run: every register as
        // it was but the two the covered instructions set, back after the
        // call; and a walk of the stack from `give` gets through the thunk.
        ANSWER.with(|a| {
            a.set(Some(|units| {
                UNITS_ASKED.store(units, Ordering::Relaxed);
                WALKED_OUT.store(walk_reaches_the_allocator(), Ordering::Relaxed);
                0
            }))
        });
        let mut regs = [0u64; 8];
        // SAFETY: the harness above, with room for its stores.
        let got = unsafe { clancy_test_room_caller(&mut out, 4096, &mut regs, 0) };
        assert_eq!(got, 0);
        assert_eq!(UNITS_ASKED.load(Ordering::Relaxed), 4096, "the units from rdx");
        assert!(WALKED_OUT.load(Ordering::Relaxed), "the walk of the stack stops in the thunk");
        assert_eq!(regs, [0xAAAA, out_at, 4096, 0xFFFF_FFFF, 0x9999, 0x1010, 0x1111, 0x1234]);
        assert_eq!(out, [7, 7]);
        // No block where every unit is used: `mov r14d, -1`, `r8` as it
        // was, and on where the allocator's jump went.
        let mut regs = [0u64; 8];
        // SAFETY: as above.
        let got = unsafe { clancy_test_room_caller(&mut out, 300, &mut regs, 1) };
        assert_eq!(got, 0);
        assert_eq!(regs, [0xAAAA, out_at, 300, 0x8888, 0x9999, 0x1010, 0x1111, 0xFFFF_FFFF]);
        assert_eq!(out, [7, 7]);
        // A block, from either place: out through the end, the block where
        // `rcx` points.
        ANSWER.with(|a| a.set(Some(|units| 0x5000_0000 + units)));
        for which in [0, 1] {
            let mut regs = [0u64; 8];
            // SAFETY: as above.
            let got = unsafe { clancy_test_room_caller(&mut out, 16, &mut regs, which) };
            assert_eq!(got, 0x5000_0010);
            assert_eq!(out, [0x5000_0010, 0]);
            assert_eq!(regs, [0; 8], "the allocator's path not taken");
            out = [7, 7];
        }
        ANSWER.with(|a| a.set(None));
    }

    /// The calls the reservation stub made: (base, size, kind, flags,
    /// protect); refused above `LIMIT` bytes.
    static CALLS: std::sync::Mutex<Vec<(usize, usize, u32, u64, u32)>> = std::sync::Mutex::new(Vec::new());
    static LIMIT: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn fake_alloc(base: usize, size: usize, kind: u32, flags: u64, protect: u32) -> usize {
        CALLS.lock().unwrap().push((base, size, kind, flags, protect));
        if size > LIMIT.load(Ordering::Relaxed) { 0 } else { 0x1000_0000 }
    }

    #[test]
    fn the_regions_are_reserved_without_the_tail_where_with_it_they_are_refused() {
        VIRTUAL_ALLOC.store(fake_alloc as *const () as usize, Ordering::Release);
        let size = 0x3000_0000 + TAIL;
        let last = 0x800_0000 + TAIL as u64;
        let run = |asked: u8, limit: usize| {
            ASKED.store(asked, Ordering::Relaxed);
            LIMIT.store(limit, Ordering::Relaxed);
            CALLS.lock().unwrap().clear();
            let mut frame = [0u64; 32];
            frame[0x80 / 8] = last;
            let mut rsi = 0;
            // SAFETY: the harness above; `frame` stands for the caller's.
            let got = unsafe { clancy_test_reserve_caller(size as u64, &mut frame, &mut rsi) };
            let calls = CALLS.lock().unwrap().iter().map(|c| c.1).collect::<Vec<_>>();
            (got, rsi as usize, frame[0x80 / 8], ASKED.load(Ordering::Relaxed), calls)
        };
        // Given with the tail: one call, nothing changed.
        assert_eq!(run(1, usize::MAX), (0x1000_0000, size, last, 1, vec![size]));
        // Refused with it, given without: the caller's size and last arena
        // lose the tail, which is no longer asked for.
        assert_eq!(run(1, size - TAIL), (0x1000_0000, size - TAIL, last - TAIL as u64, 0, vec![size, size - TAIL]));
        assert!(CALLS.lock().unwrap().iter().all(|&c| c == (0, c.1, 0x42000, 7, 1)), "the same arguments");
        // The tail not asked for: no second call.
        assert_eq!(run(0, 0), (0, size, last, 0, vec![size]));
        // Refused both ways: as the title's own refusal, nothing changed.
        assert_eq!(run(1, 0), (0, size, last, 1, vec![size, size - TAIL]));
        ASKED.store(0, Ordering::Relaxed);
    }
}
