//! What the wheels of a vehicle touch is let go of once (`CLANCY_WHEEL_CONTACTS`).
//!
//! A vehicle's wheels keep what they touch in an object of its own. One function lets go of it: it reads where the object is, ends it, and only then
//! writes that there is none. The task of the vehicle's physics calls it, and so does whatever freezes a vehicle, as a script does, on another thread and
//! under no lock the two share. Where both had read the address before either was through, the second gave back memory that nobody had any more, and the
//! title stopped itself in its own free (`0x80000003` at `+0x3bf4`).
//!
//! The address is now taken and cleared in one step before the title's function runs: whoever gets it ends the object, and the other finds none.
//!
//! On by default. `CLANCY_WHEEL_CONTACTS=0` (or `off`) leaves the title's code.
//!
//! Adapted from a GPL-3.0-or-later port (native/NOTICE.md).
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const BUILD: &str = crate::title::BUILD;

/// `(wheels)`, no result. It begins with `push rsi; push rdi; push rbx; sub rsp, 20h`.
const LET_GO: usize = 0x518_D310;
const ENTRY: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20];
/// What follows: `mov rax, [rcx+0C0h]; test rax, rax; jne; mov qword [rcx+0C0h], 0`, and how the object is ended: `mov r8, [rax]; mov rsi, rcx; mov rcx, rax;
/// mov edx, 1; call [r8+8]`.
const READS: [u8; 23] =
    [0x48, 0x8B, 0x81, 0xC0, 0, 0, 0, 0x48, 0x85, 0xC0, 0x75, 0x55, 0x48, 0xC7, 0x81, 0xC0, 0, 0, 0, 0, 0, 0, 0];
const ENDS: (usize, [u8; 18]) =
    (0x518_D378, [0x4C, 0x8B, 0x00, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xC1, 0xBA, 0x01, 0, 0, 0, 0x41, 0xFF, 0x50, 0x08]);
/// Where the wheels have the object.
const TOUCHED: usize = 0xC0;

type LetGo = unsafe extern "system" fn(usize);
/// `(object, 1: give its memory back too)`.
type End = unsafe extern "system" fn(usize, u32) -> usize;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// Who is at whose wheels, each at a place by its address: only for the count of how often two met.
static AT: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];
static MET: AtomicU64 = AtomicU64::new(0);

/// In place of [`LET_GO`].
unsafe extern "system" fn let_go(wheels: usize) {
    let at = &AT[(wheels >> 4) % AT.len()];
    if at.swap(wheels, Ordering::AcqRel) == wheels {
        let n = MET.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::info!("wheel contacts: two threads let go of the same vehicle's at once; {n} so far (CLANCY_WHEEL_CONTACTS)");
        }
    }
    // SAFETY: the title's own call. The wheels have the address at a multiple of eight, and the object its end second in its table, called as the title does.
    unsafe {
        let object = (*((wheels + TOUCHED) as *const AtomicUsize)).swap(0, Ordering::AcqRel);
        if object != 0 {
            let end = *((*(object as *const usize) + 8) as *const usize);
            std::mem::transmute::<usize, End>(end)(object, 1);
        }
        std::mem::transmute::<usize, LetGo>(ORIGINAL.load(Ordering::Acquire))(wheels);
    }
    let _ = at.compare_exchange(wheels, 0, Ordering::AcqRel, Ordering::Relaxed);
}

/// # Safety
/// The program of [`BUILD`] is mapped at `base`, and nothing of it runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    for (at, bytes) in [(LET_GO + ENTRY.len(), &READS[..]), (ENDS.0, &ENDS.1[..])] {
        // SAFETY: in the mapped program.
        if unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } != bytes {
            return Err(format!("other code at title+{at:#x}"));
        }
    }
    // SAFETY: a whole function of this build, whose first bytes are compared, with the hook's signature.
    unsafe { clancy_native_loader::detour(base + LET_GO, &ENTRY, &[], let_go as *const () as usize, &ORIGINAL) }.map_err(|e| e.to_string())
}

/// Puts it in the title of build `blake3_hex` at `base`, unless the switch has turned it off. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !super::title_code::on_by_default("CLANCY_WHEEL_CONTACTS") {
        tracing::info!("wheel contacts: let go of as the title does (CLANCY_WHEEL_CONTACTS)");
        return;
    }
    if !blake3_hex.eq_ignore_ascii_case(BUILD) {
        return;
    }
    // SAFETY: the image is this build's (its hash), mapped at `base`, and no title code runs yet.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("hook: what a vehicle's wheels touch is let go of once (CLANCY_WHEEL_CONTACTS)"),
        Err(why) => tracing::warn!("wheel contacts: left as the title has them: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two threads at the same wheels, over and over: one ends the object, once.
    #[test]
    fn of_two_threads_one_ends_the_object() {
        const TIMES: usize = 2000;
        static ENDED: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn end(_: usize, with_memory: u32) -> usize {
            assert_eq!(with_memory, 1);
            ENDED.fetch_add(1, Ordering::Relaxed)
        }
        /// The title's own as it is: it ends what it finds, and then says that there is none.
        unsafe extern "system" fn title(wheels: usize) {
            // SAFETY: the test's wheels and object.
            unsafe {
                let touched = &*((wheels + TOUCHED) as *const AtomicUsize);
                let object = touched.load(Ordering::Relaxed);
                if object != 0 {
                    std::mem::transmute::<usize, End>(*((*(object as *const usize) + 8) as *const usize))(object, 1);
                }
                touched.store(0, Ordering::Relaxed);
            }
        }
        ORIGINAL.store(title as *const () as usize, Ordering::Release);
        let table = [0, end as *const () as usize];
        let object = [table.as_ptr() as usize];
        let wheels: [AtomicUsize; 0x20] = std::array::from_fn(|_| AtomicUsize::new(0));
        let (at, both) = (wheels.as_ptr() as usize, std::sync::Barrier::new(3));
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    for _ in 0..TIMES {
                        both.wait();
                        // SAFETY: the test's wheels, as long as a vehicle's up to the object.
                        unsafe { let_go(at) };
                        both.wait();
                    }
                });
            }
            for n in 1..=TIMES {
                wheels[TOUCHED / 8].store(object.as_ptr() as usize, Ordering::Release);
                both.wait();
                both.wait();
                assert_eq!((ENDED.load(Ordering::Relaxed), wheels[TOUCHED / 8].load(Ordering::Acquire)), (n, 0));
            }
        });
    }

    /// With the player's own copy at `CLANCY_GAME_DIR`; skipped without. It is only read.
    #[test]
    fn the_function_is_the_titles() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        for (at, bytes) in [(LET_GO, &ENTRY[..]), (LET_GO + ENTRY.len(), &READS[..]), (ENDS.0, &ENDS.1[..])] {
            assert_eq!(super::super::title_code::in_file(&file, at, bytes.len()).expect("in the file"), bytes, "{at:#x}");
        }
    }

    /// Goes to `at` in the title's own question how fast something moves at a point, past where it takes its lock, with nothing in `r14`. What it has of the
    /// stack is as there; `r13` is where its answer goes.
    #[unsafe(naked)]
    extern "system" fn moves_from(_at: usize, _answer: *mut [f32; 4]) {
        core::arch::naked_asm!(
            "push r15", "push r14", "push r13", "push r12", "push rsi", "push rdi", "push rbp", "push rbx",
            "sub rsp, 0x128",
            "vmovaps [rsp + 0x110], xmm8", "vmovaps [rsp + 0x100], xmm7", "vmovaps [rsp + 0xf0], xmm6",
            "mov r13, rdx", "xor r14d, r14d", "xor ebp, ebp", "lea rsi, [rsp + 0x60]", "mov ebx, 0xffffffff",
            "jmp rcx",
        )
    }

    /// Ground that goes while a wheel stands on it (the loader's guard `still`): the title's own question from the player's copy, by both of its reads, goes
    /// on through the handler the game runs with and answers that nothing moves. In a process of its own, as the handler stays. (The end of the question
    /// gives a lock back that is not here: this goes back instead.)
    #[test]
    fn ground_that_is_gone_stands_still() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc};
        const CHILD: &str = "CLANCY_TEST_FAULT_GUARD";
        let Some(file) = super::super::title_code::player_copy() else { return };
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--test-threads=1", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&child.stdout).into_owned();
            assert!(child.status.success() && said.contains("went on"), "{said}{}", String::from_utf8_lossy(&child.stderr));
            return;
        }
        // vmovaps xmm6, [rsp+0xf0]; xmm7, [rsp+0x100]; xmm8, [rsp+0x110]; add rsp, 0x128; pop rbx, rbp, rdi, rsi, r12 to r15; ret
        let back = [
            0xc5, 0xf8, 0x28, 0xb4, 0x24, 0xf0, 0, 0, 0, 0xc5, 0xf8, 0x28, 0xbc, 0x24, 0, 1, 0, 0, 0xc5, 0x78, 0x28, 0x84, 0x24, 0x10, 1, 0, 0,
            0x48, 0x81, 0xc4, 0x28, 1, 0, 0, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0xc3_u8,
        ];
        // SAFETY: room for an image of which the pages with these two functions alone are there, the title's code in them, and the way back over its end.
        let base = unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0x600_0000, MEM_RESERVE, PAGE_READWRITE) as usize;
            assert_ne!(base, 0);
            for (at, len) in [(0x26_e850_usize, 0x75b), (0x2c_4ea0, 0x45c)] {
                let page = (base + at) & !0xfff;
                assert!(!VirtualAlloc(page as *const _, 0x2000, MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
                let there = super::super::title_code::in_file(&file, at, len).expect("in the file");
                std::ptr::copy_nonoverlapping(there.as_ptr(), (base + at) as *mut u8, len);
            }
            std::ptr::copy_nonoverlapping(back.as_ptr(), (base + 0x26_ed7d) as *mut u8, back.len());
            base
        };
        clancy_native_loader::report_crashes();
        assert!(clancy_native_loader::enable_title_faults(BUILD, base, "").0);
        #[repr(C, align(16))]
        struct Speed([f32; 4]);
        for at in [0x26_ea7a, 0x26_e903] {
            let mut speed = Speed([7.; 4]);
            moves_from(base + at, &mut speed.0);
            assert_eq!(speed.0, [0.; 4], "{at:#x}: it stands still");
        }
        let said = clancy_native_loader::title_fault_notice().unwrap();
        for at in ["0x26ea7a", "0x26e903"] {
            assert!(said.contains(&format!("(still, title+{at}, 1 times)")), "{said}");
        }
        println!("went on");
    }
}
