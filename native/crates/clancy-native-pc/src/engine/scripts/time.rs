//! Numbers of a script that follow the length of a frame (`CLANCY_SCRIPT_TIME`).
//!
//! The interpreter jumps through a table with a place for each of its instructions. Two of them, of 3 and of 6 bytes, as long as the two that put a
//! number of the script's own on its stack, get a second meaning here: with the number of one of [`SLOTS`] behind them that a script loaded so far reads,
//! they put that slot's value there. With anything else behind them they are the game's own instructions as before. A row of [`super::table`] turns the
//! one that puts a number there into the one that reads a slot. Before the scripts run in a frame, what the slots hold is worked out ([`super::clock`]).
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock, PoisonError};

use super::clock::Clock;
use super::rows::Slot;

/// The interpreter's table, and for how many instructions it has a place.
pub(super) const TABLE: usize = 0x655_3900;
#[cfg(test)]
pub(super) const CODES: usize = 530;
/// The two instructions, and where the table leads for them.
pub(super) const SPARE: [(u16, usize); 2] = [(264, 0x3DE_365D), (411, 0x3DE_3EC1)];
/// What the game itself does to put a number of one byte on the stack, and one of four.
#[cfg(test)]
pub(super) const NUMBER_OF_3: usize = 0x3DE_5430;
#[cfg(test)]
pub(super) const NUMBER_OF_6: usize = 0x3DE_441A;
/// Where those two go on. (The second still has the stack's end to move.)
const NEXT: [usize; 2] = [0x3DE_263C, 0x3DE_6FB7];
/// The one `call` of what runs all scripts for a frame, and that.
const RUNS: (usize, [u8; 5]) = (0x29E_D097, [0xE8, 0x74, 0xF0, 0x3F, 0x01]);
const RUN: usize = 0x3DE_C110;
const _: () = assert!(RUNS.0 + 5 + 0x13F_F074 == RUN);
/// How long the frame is, in seconds (`f32`).
const STEP: usize = 0xA94_3774;

/// What has to be there.
pub(super) const PLACES: &[(usize, &[u8])] = &[
    (RUNS.0, &RUNS.1),
    // lea r12, [the table]
    (0x3DE_25D7, &[0x4C, 0x8D, 0x25, 0x22, 0x13, 0x77, 0x02]),
    // mov ebp, [the length of the frame]
    (0x14_12F0, &[0x8B, 0x2D, 0x7E, 0x24, 0x80, 0x0A]),
    (SPARE[0].1, &[0x48, 0x8B, 0x45, 0x48, 0x49, 0x89, 0xF7]),
    (SPARE[1].1, &[0x0F, 0xB7, 0x44, 0x24, 0x30, 0x49, 0x8B, 0x4D, 0x00]),
    // vmovsd xmm0, [rsi+3]; mov r15, rsi
    (NEXT[0], &[0xC5, 0xFB, 0x10, 0x46, 0x03, 0x49, 0x89, 0xF7]),
    // add qword [r13], 8; jmp
    (NEXT[1], &[0x49, 0x83, 0x45, 0x00, 0x08, 0xE9, 0xDE, 0x22, 0x00, 0x00]),
    // movzx eax, byte [rsp+30h]; mov rcx, [r13]; mov [rcx], rax; add qword [r13], 8; jmp: what `load_of_3` does with the slot's value.
    (0x3DE_5430, &[0x0F, 0xB6, 0x44, 0x24, 0x30, 0x49, 0x8B, 0x4D, 0x00, 0x48, 0x89, 0x01, 0x49, 0x83, 0x45, 0x00, 0x08, 0xE9]),
    // mov eax, [rsp+30h]; mov rcx, [r13]; mov [rcx], eax; jmp: the same for `load_of_6`.
    (0x3DE_441A, &[0x8B, 0x44, 0x24, 0x30, 0x49, 0x8B, 0x4D, 0x00, 0x89, 0x01, 0xE9]),
];

/// Bit 32 of a slot: a script that is loaded reads it.
const READ: u64 = 1 << 32;
/// What each slot holds in this frame, in the low 32 bits. (A place for every number a byte can have.)
static SLOTS: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
/// Where the interpreter goes on, and its own two instructions.
static ON_FROM_3: AtomicUsize = AtomicUsize::new(0);
static ON_FROM_6: AtomicUsize = AtomicUsize::new(0);
static OWN_OF_3: AtomicUsize = AtomicUsize::new(0);
static OWN_OF_6: AtomicUsize = AtomicUsize::new(0);

/// The one of 3 bytes: a slot as 64 bits. The interpreter jumps here with what stands behind the instruction at `[rsp+30h]` and the place of the stack's
/// end in `r13`; `rax`, `rcx` and the flags are free, and all else is its own.
#[unsafe(naked)]
extern "system" fn load_of_3() {
    core::arch::naked_asm!(
        "movzx eax, byte ptr [rsp + 0x30]",
        "lea rcx, [rip + {slots}]",
        "mov rax, qword ptr [rcx + rax*8]",
        "btr rax, 32",
        "jnc 2f",
        "mov rcx, qword ptr [r13]",
        "mov qword ptr [rcx], rax",
        "add qword ptr [r13], 8",
        "jmp qword ptr [rip + {on}]",
        "2:",
        "jmp qword ptr [rip + {own}]",
        slots = sym SLOTS,
        on = sym ON_FROM_3,
        own = sym OWN_OF_3,
    )
}

/// The one of 6 bytes: a slot as 32 bits. (What it goes on with moves the stack's end.)
#[unsafe(naked)]
extern "system" fn load_of_6() {
    core::arch::naked_asm!(
        "mov eax, dword ptr [rsp + 0x30]",
        "cmp eax, 256",
        "jae 2f",
        "lea rcx, [rip + {slots}]",
        "mov rax, qword ptr [rcx + rax*8]",
        "btr rax, 32",
        "jnc 2f",
        "mov rcx, qword ptr [r13]",
        "mov dword ptr [rcx], eax",
        "jmp qword ptr [rip + {on}]",
        "2:",
        "jmp qword ptr [rip + {own}]",
        slots = sym SLOTS,
        on = sym ON_FROM_6,
        own = sym OWN_OF_6,
    )
}

/// A script that reads slot `number` is loaded. Until the next frame it finds its own number there.
pub(super) fn read_from_now_on(number: u8) {
    SLOTS[usize::from(number)].fetch_or(READ, Relaxed);
}

/// What the slots that are read hold in this frame.
fn fill(slots: &[Slot], clock: &Clock) {
    for slot in slots {
        let place = &SLOTS[usize::from(slot.number)];
        let now = place.load(Relaxed);
        // (The bit is never taken back, and only the thread that is here writes the rest.)
        if now & READ != 0 {
            place.store(READ | u64::from(slot.rule.bits(slot.constant, now as u32, clock)), Relaxed);
        }
    }
}

struct Running {
    run: usize,
    step: usize,
    slots: &'static [Slot],
    clock: Mutex<Clock>,
}

static RUNNING: OnceLock<Running> = OnceLock::new();

/// In the place of [`RUNS`].
extern "system" fn run(flag: u64) -> u64 {
    let Some(running) = RUNNING.get() else { return 0 };
    // SAFETY: a number of the game's own data, which its clock has written before the frame's work begins.
    let step = unsafe { (running.step as *const f32).read_volatile() };
    {
        let mut clock = running.clock.lock().unwrap_or_else(PoisonError::into_inner);
        clock.add(step);
        fill(running.slots, &clock);
    }
    // SAFETY: the function the call was for, with its own argument.
    let games: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(running.run) };
    games(flag)
}

/// Puts it in, whole or not at all.
///
/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet.
pub(super) unsafe fn install(base: usize, slots: &'static [Slot]) -> Result<(), String> {
    for (at, bytes) in PLACES {
        // SAFETY: in the mapped program.
        if unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } != *bytes {
            return Err(format!("other code at +{at:#x}"));
        }
    }
    let entry = |n: usize| base + TABLE + 8 * usize::from(SPARE[n].0);
    let games = |n: usize| (base + SPARE[n].1).to_le_bytes();
    for n in [0, 1] {
        // SAFETY: a place of the table, which the code compared above names.
        if unsafe { (entry(n) as *const [u8; 8]).read() } != games(n) {
            return Err(format!("the interpreter's table leads elsewhere for {}", SPARE[n].0));
        }
    }
    for slot in slots {
        SLOTS[usize::from(slot.number)].store(slot.rule.plain(slot.constant).into(), Relaxed);
    }
    ON_FROM_3.store(base + NEXT[0], Release);
    ON_FROM_6.store(base + NEXT[1], Release);
    OWN_OF_3.store(base + SPARE[0].1, Release);
    OWN_OF_6.store(base + SPARE[1].1, Release);
    let running = Running { run: base + RUN, step: base + STEP, slots, clock: Mutex::new(Clock::new()) };
    RUNNING.set(running).map_err(|_| "it is in already".to_owned())?;
    let ours = [load_of_3 as *const () as usize, load_of_6 as *const () as usize].map(usize::to_le_bytes);
    // SAFETY: by contract; all that changes was compared. What is written first is undone where what comes after it fails.
    unsafe {
        clancy_native_loader::call_site(base + RUNS.0, &RUNS.1, run as *const () as usize).map_err(|e| e.to_string())?;
        let now = ((base + RUNS.0) as *const [u8; 5]).read();
        for n in [0, 1] {
            if let Err(why) = clancy_native_loader::patch(entry(n), &games(n), &ours[n]) {
                if n == 1 {
                    _ = clancy_native_loader::patch(entry(0), &ours[0], &games(0));
                }
                _ = clancy_native_loader::patch(base + RUNS.0, &now, &RUNS.1);
                return Err(why.to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::clock::Rule;
    use super::*;

    /// The slots and the ways on are the process's.
    static ONE: Mutex<()> = Mutex::new(());

    fn at_120() -> Clock {
        let mut clock = Clock::new();
        (0..1000).for_each(|_| clock.add(1.0 / 120.0));
        clock
    }

    #[test]
    fn only_slots_somebody_reads_are_worked_out() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let slots = [200, 201].map(|number| Slot { number, rule: Rule::Count, constant: 10.0 });
        slots.iter().for_each(|slot| SLOTS[usize::from(slot.number)].store(10, Relaxed));
        read_from_now_on(201);
        assert_eq!(SLOTS[201].load(Relaxed), READ | 10, "the script's own until the next frame");
        fill(&slots, &at_120());
        assert_eq!([200, 201].map(|n: usize| SLOTS[n].load(Relaxed)), [10, READ | 40]);
    }

    /// Runs one of the two as the interpreter does: a jump, with what stands behind the instruction at `[rsp+30h]`. Gives 1 where it went on as after a
    /// number, and 2 where it went to the game's own.
    #[unsafe(naked)]
    extern "system" fn interpret(_code: usize, _operand: u64, _end: *mut *mut u64) -> u64 {
        core::arch::naked_asm!(
            "push r13",
            "sub rsp, 0x40",
            "mov qword ptr [rsp + 0x30], rdx",
            "mov r13, r8",
            "lea rax, [rip + 2f]",
            "mov qword ptr [rip + {on3}], rax",
            "mov qword ptr [rip + {on6}], rax",
            "lea rax, [rip + 3f]",
            "mov qword ptr [rip + {own3}], rax",
            "mov qword ptr [rip + {own6}], rax",
            "jmp rcx",
            "2:",
            "mov eax, 1",
            "jmp 4f",
            "3:",
            "mov eax, 2",
            "4:",
            "add rsp, 0x40",
            "pop r13",
            "ret",
            on3 = sym ON_FROM_3,
            on6 = sym ON_FROM_6,
            own3 = sym OWN_OF_3,
            own6 = sym OWN_OF_6,
        )
    }

    #[test]
    fn the_two_put_a_slot_on_the_stack_or_stay_the_games() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        const FULL: u64 = 0xAAAA_AAAA_AAAA_AAAA;
        SLOTS[250].store(READ | 0x8123_4567, Relaxed);
        SLOTS[251].store(7, Relaxed);
        let run = |code: extern "system" fn(), behind: u64| {
            let mut stack = [FULL; 4];
            let start = &raw mut stack[1];
            let mut end = start;
            let way = interpret(code as *const () as usize, behind, &mut end);
            // SAFETY: both are in `stack`.
            (stack, unsafe { end.offset_from(start) }, way)
        };
        // (Behind the one byte, or the four, the next instruction follows.)
        assert_eq!(run(load_of_3, 0xFFFF_FFFF_FFFF_FF00 | 250), ([FULL, 0x8123_4567, FULL, FULL], 1, 1));
        assert_eq!(run(load_of_6, 0xFFFF_FFFF_0000_0000 | 250), ([FULL, 0xAAAA_AAAA_8123_4567, FULL, FULL], 0, 1));
        for (code, behind) in [(load_of_3 as extern "system" fn(), 251), (load_of_6, 251), (load_of_6, 0x1_00FA), (load_of_6, 0x100)] {
            assert_eq!(run(code, behind), ([FULL; 4], 0, 2), "{behind:#x}");
        }
    }
}
