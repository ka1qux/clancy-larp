//! Four places where the title uses something without asking whether it is there, build 1.0.2.1 only. Each has its switch, on unless `0` or `off`.
//!
//! * `CLANCY_MISSING_PART`: the function of a hit nobody survives needs the part of the object that remembers who hit it last. It looks the part up, asks for
//!   it to be made where it is missing, and uses the second answer without a look; but an object that is being taken away gets no part any more, and the title
//!   reads through null. What deals such a hit a little later does the same. Here both begin with the title's own two steps, and without the part after them
//!   the object, on its way out, takes no hit.
//! * `CLANCY_RESET_PASS`: as a frame is reset (a new size, other settings), a pass makes its pipeline states again from a target and from an effect, and looks
//!   at neither. The pass's own start loads the effect and then does the same, so a reset that comes before it finds nothing. It is left to that start here.
//! * `CLANCY_LATE_UNSUBSCRIBE`: who listens for something is in the lists of a registry, and names it. One that leaves reads the name, waits for the lock of a
//!   list, and goes through the registry's records. A registry that goes takes every name away under the same locks and then gives the records back: one that
//!   had read the name before walks through memory that is gone. The name is read again here once the lock is held.
//! * `CLANCY_NO_MODEL_KEY`: a loop over what is to be seen and has nothing to draw yet asks at once whether the model is known, also of things that have none.
//!   "None" is the largest number there is, and the title reads its table there, 16 GB behind the beginning. None is not known here, and the loop goes on as
//!   for any model that is not.
//!
//! (Origin: native/NOTICE.md.)
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

const PART: &str = "CLANCY_MISSING_PART";
const RESET: &str = "CLANCY_RESET_PASS";
const LEAVES: &str = "CLANCY_LATE_UNSUBSCRIBE";
const MODEL: &str = "CLANCY_NO_MODEL_KEY";

/// Code of the title's at an offset, compared before anything is written.
type Code = (usize, &'static [u8]);

/// `(object, u8, hit)`, and `(what was kept for later)`, the object first: how the two hits begin.
const HIT: Code = (0x2B8_31E0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53]);
const LATER: Code = (0x3BB_31A0, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53]);
/// In the first: `mov rcx, [the maker]`, and the calls of the request and of the lookup behind it.
const ASKS: [Code; 3] = [
    (0x2B8_364F, &[0x48, 0x8B, 0x0D, 0xDA, 0x37, 0xFD, 0x07]),
    (0x2B8_3679, &[0xE8, 0x42, 0x6A, 0x9A, 0xFD]),
    (0x2B8_3688, &[0xE8, 0xB3, 0x5F, 0x4C, 0x02]),
];
/// Where those lead: the pointer to the maker of parts; `(maker, object, kind, part, 1, 1, 1, 1, 5)`; `(id) -> part`, or null.
const MAKER: usize = 0xAB5_6E30;
const REQUEST: usize = 0x52_A0C0;
const LOOKUP: usize = 0x504_9640;
/// In an object: its id (u32) and its kind (u16).
const ID: usize = 0x9C;
const KIND: usize = 0xC0;
/// The number of the part that remembers the last hit.
const LAST_HIT: u32 = 21;

/// `()`, how it begins, and its two reads: `mov rsi, [the effect]` and `mov rax, [the target]`.
const STATES: Code = (0x577_D3C0, &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53]);
const READS: [Code; 2] = [(0x577_D44D, &[0x48, 0x8B, 0x35, 0x94, 0x8B, 0xE9, 0x02]), (0x577_D590, &[0x48, 0x8B, 0x05, 0x79, 0xA0, 0x41, 0x02])];
const EFFECT: usize = 0x861_5FE8;
const TARGET: usize = 0x7B9_7610;

/// Of both kinds of registry (`rcx`; `rdx` who leaves): behind the lock, `mov r8d, [rcx+count]; test r8d, r8d`; and the way out, which gives the lock back,
/// with its first two instructions.
const WALKS: [(Code, Code); 2] = [
    ((0x507_F889, &[0x44, 0x8B, 0x41, 0x24, 0x45, 0x85, 0xC0]), (0x507_F8FF, &[0xC5, 0xF8, 0x57, 0xC0, 0xC5, 0xF8, 0x11, 0x02])),
    ((0x540_25F9, &[0x44, 0x8B, 0x41, 0x54, 0x45, 0x85, 0xC0]), (0x540_2673, &[0xC5, 0xF8, 0x57, 0xC0, 0xC5, 0xF8, 0x11, 0x02])),
];

/// The loop's question, and `(key) -> u8`.
const ASKED: (usize, [u8; 5]) = (0x266_A214, [0xE8, 0x47, 0xE3, 0x7F, 0x02]);
const KNOWN: usize = 0x4E6_8560;
/// The part of a key that names a model; all of it: none.
const NAMES: u32 = 0x0FFF_FFFF;

/// Where a call, or an instruction of seven bytes that reads, leads.
const fn leads(code: Code) -> usize {
    let (at, b) = code;
    let n = b.len();
    (at + n).wrapping_add_signed(i32::from_le_bytes([b[n - 4], b[n - 3], b[n - 2], b[n - 1]]) as isize)
}
const _: () = assert!(leads(ASKS[0]) == MAKER && leads(ASKS[1]) == REQUEST && leads(ASKS[2]) == LOOKUP);
const _: () = assert!(leads(READS[0]) == EFFECT && leads(READS[1]) == TARGET);
const _: () = assert!(leads((ASKED.0, &ASKED.1)) == KNOWN);

static BASE: AtomicUsize = AtomicUsize::new(0);
static HIT_AT: AtomicUsize = AtomicUsize::new(0);
static LATER_AT: AtomicUsize = AtomicUsize::new(0);
static STATES_AT: AtomicUsize = AtomicUsize::new(0);
static MET: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Says the first time, the second, the fourth and so on that something was not there.
fn met(n: usize, what: &str, switch: &str) {
    let times = MET[n].fetch_add(1, Relaxed) + 1;
    if times.is_power_of_two() {
        tracing::warn!("not there: {what}; {times} so far ({switch})");
    }
}

/// # Safety
/// A `T` can be read at `at`.
unsafe fn read<T>(at: usize) -> T {
    // SAFETY: by contract.
    unsafe { (at as *const T).read_unaligned() }
}

/// Whether `object` has the part, which is asked for once where it is missing.
///
/// # Safety
/// `lookup` and `request` are functions of these signatures, `maker` can be read, and `object` is one of the title's that is there.
unsafe fn has_part(lookup: usize, request: usize, maker: usize, object: usize) -> bool {
    type Request = extern "system" fn(usize, usize, u32, u32, u8, u8, u8, u8, u32);
    // SAFETY: by contract.
    unsafe {
        let part: extern "system" fn(u32) -> usize = std::mem::transmute(lookup);
        if part(read(object + ID)) != 0 {
            return true;
        }
        let request: Request = std::mem::transmute(request);
        request(read(maker), object, read::<u16>(object + KIND).into(), LAST_HIT, 1, 1, 1, 1, 5);
        part(read(object + ID)) != 0
    }
}

/// # Safety
/// `object` is what the title is about to hit, on its own thread.
unsafe fn takes_hits(object: usize) -> bool {
    let base = BASE.load(Acquire);
    // SAFETY: by contract; the title's own, called as it calls them there.
    let has = unsafe { has_part(base + LOOKUP, base + REQUEST, base + MAKER, object) };
    if !has {
        met(0, "a deadly hit on something that is being taken away was left out", PART);
    }
    has
}

extern "system" fn hit(object: usize, flag: u8, by: usize) {
    // SAFETY: the title's own arguments, and its function.
    unsafe {
        if takes_hits(object) {
            std::mem::transmute::<usize, extern "system" fn(usize, u8, usize)>(HIT_AT.load(Acquire))(object, flag, by);
        }
    }
}

extern "system" fn later(kept: usize) {
    // SAFETY: as above; the title reads the object there first of all.
    unsafe {
        if takes_hits(read(kept)) {
            std::mem::transmute::<usize, extern "system" fn(usize)>(LATER_AT.load(Acquire))(kept);
        }
    }
}

extern "system" fn states() {
    let base = BASE.load(Acquire);
    // SAFETY: two pointers of the program's own, and its function.
    unsafe {
        if read::<usize>(base + EFFECT) == 0 || read::<usize>(base + TARGET) == 0 {
            return met(1, "a frame was reset before one of its passes had begun; the pass was left alone", RESET);
        }
        std::mem::transmute::<usize, extern "system" fn()>(STATES_AT.load(Acquire))();
    }
}

fn names_a_model(key: u32) -> bool {
    key & NAMES != NAMES
}

extern "system" fn known(key: u32) -> u8 {
    if !names_a_model(key) {
        met(2, "something without a model was asked about", MODEL);
        return 0;
    }
    // SAFETY: the title's function, with its own argument.
    unsafe { std::mem::transmute::<usize, extern "system" fn(u32) -> u8>(BASE.load(Acquire) + KNOWN)(key) }
}

/// What is called in the place of `mov r8d, [rcx+count]; test r8d, r8d`: does the same and goes on at `walk`, or at `leave` where who leaves (`rdx`) does not
/// name the registry (`rcx`) any more. The title tests the flags next.
fn stub(count: u8, walk: usize, leave: usize) -> Vec<u8> {
    let mut code = vec![
        0x48, 0x83, 0xC4, 0x08, // add rsp, 8 (the way back of the call)
        0x48, 0x39, 0x4A, 0x08, // cmp [rdx+8], rcx
        0x75, 0x0D, // jne to the second jump
        0x44, 0x8B, 0x41, count, // mov r8d, [rcx+count]
        0x45, 0x85, 0xC0, // test r8d, r8d
        0xFF, 0x25, 6, 0, 0, 0, // jmp [walk]
        0xFF, 0x25, 8, 0, 0, 0, // jmp [leave]
    ];
    code.extend([walk, leave].into_iter().flat_map(usize::to_le_bytes));
    code
}

/// Whether the switch is on and the title's code at `base` is that of `codes`; says why not.
///
/// # Safety
/// The retail image is mapped at `base`.
unsafe fn may(switch: &str, base: usize, codes: &[Code]) -> bool {
    if !super::stays_on(switch) {
        tracing::info!("not there: left as the game has it ({switch})");
        return false;
    }
    // SAFETY: by the contract.
    let same = codes.iter().all(|&(at, code)| unsafe { std::slice::from_raw_parts((base + at) as *const u8, code.len()) } == code);
    if !same {
        tracing::warn!("not there: the game's code is not the one read; left as it is ({switch})");
    }
    same
}

/// Puts the four in place in the image at `base`, if it is the build above. Called before the title runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) || ONCE.set(()).is_err() {
        return;
    }
    BASE.store(base, Release);
    let said = |switch: &str, done: Result<(), clancy_native_loader::DetourError>| match done {
        Ok(()) => tracing::info!("not there: the game asks first ({switch})"),
        Err(e) => tracing::warn!("not there: left as it is ({switch}): {e}"),
    };
    // SAFETY (all four): the retail image mapped at `base`, whose code was compared and of which nothing runs yet; what stands in has the signature of what it
    // stands for, the stub goes on at the title's own instructions, and of two hooks either is good without the other.
    unsafe {
        use clancy_native_loader::{call_site, call_stub, detour};
        if may(PART, base, &[HIT, LATER, ASKS[0], ASKS[1], ASKS[2]]) {
            let first = detour(base + HIT.0, HIT.1, &[], hit as *const () as usize, &HIT_AT);
            said(PART, first.and_then(|()| detour(base + LATER.0, LATER.1, &[], later as *const () as usize, &LATER_AT)));
        }
        if may(RESET, base, &[STATES, READS[0], READS[1]]) {
            said(RESET, detour(base + STATES.0, STATES.1, &[], states as *const () as usize, &STATES_AT));
        }
        if may(LEAVES, base, &WALKS.map(|(walk, _)| walk)) && may(LEAVES, base, &WALKS.map(|(_, leave)| leave)) {
            let put = |((walk, code), (leave, _)): (Code, Code)| call_stub(base + walk, code, &stub(code[3], base + walk + code.len(), base + leave));
            said(LEAVES, put(WALKS[0]).and_then(|()| put(WALKS[1])));
        }
        if may(MODEL, base, &[(ASKED.0, &ASKED.1)]) {
            said(MODEL, call_site(base + ASKED.0, &ASKED.1, known as *const () as usize));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_key_of_all_ones_names_no_model() {
        assert_eq!([0, 1, 0x0FFF_FFFE, 0x0FFF_FFFF, u32::MAX, 0xEFFF_FFFF, 0x1000_0000].map(names_a_model), [true, true, true, false, false, false, true]);
        assert_eq!(known(u32::MAX), 0, "the title is not asked");
    }

    thread_local! {
        /// The answers the lookup gives, the last first, and what was asked for.
        static ANSWERS: RefCell<(Vec<usize>, Vec<(usize, u32, u32, u32)>)> = const { RefCell::new((Vec::new(), Vec::new())) };
    }

    #[test]
    fn a_part_is_asked_for_once() {
        extern "system" fn lookup(id: u32) -> usize {
            assert_eq!(id, 77);
            ANSWERS.with_borrow_mut(|a| a.0.pop().expect("asked no more often"))
        }
        #[allow(clippy::too_many_arguments)]
        extern "system" fn request(maker: usize, _object: usize, kind: u32, part: u32, a: u8, b: u8, c: u8, d: u8, last: u32) {
            assert_eq!([a, b, c, d], [1; 4]);
            ANSWERS.with_borrow_mut(|x| x.1.push((maker, kind, part, last)));
        }
        let mut object = [0u32; 64];
        (object[ID / 4], object[KIND / 4]) = (77, 0xFFFF_0123);
        let maker = 0x1234usize;
        for (answers, asked, has) in [(vec![5], 0, true), (vec![5, 0], 1, true), (vec![0, 0], 1, false)] {
            ANSWERS.set((answers, Vec::new()));
            // SAFETY: functions and an object of this test's own.
            let got = unsafe { has_part(lookup as *const () as usize, request as *const () as usize, &raw const maker as usize, object.as_ptr() as usize) };
            assert_eq!(got, has);
            ANSWERS.with_borrow(|a| assert_eq!((a.0.len(), &a.1), (0, &vec![(0x1234, 0x123, 21, 5); asked])));
        }
    }

    /// The title's own two functions, before and after, for one who leaves a registry and one whose registry has let it go. With the player's own copy at
    /// `CLANCY_GAME_DIR`; skipped without. It is only read.
    #[test]
    fn who_has_no_registry_any_more_walks_through_nothing() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        clancy_native_loader::taken_for_own_program();
        // (Where each begins, its lock, the count of its records and the pointer to them.)
        let kinds = [(0x507_F850, 0x4C, 0x24, 0x28), (0x540_25C0, 0x7C, 0x54, 0x58)];
        // Gives how many records are left of two, of which the first is the one's who leaves.
        let leave = |(at, lock, count, records): (usize, usize, usize, usize), names_it: bool| {
            let mut all = [0u32; 64];
            let mut registry = [0u32; 64];
            registry[count / 4] = 2;
            // (A record is 30h bytes, with the listener's number at 24h.)
            all[0x24 / 4] = 9;
            let all_at = (all.as_mut_ptr() as u64).to_le_bytes();
            registry[records / 4] = u32::from_le_bytes(all_at[..4].try_into().unwrap());
            registry[records / 4 + 1] = u32::from_le_bytes(all_at[4..].try_into().unwrap());
            let to = registry.as_mut_ptr();
            let mut who = [0u64, if names_it { to as u64 } else { 0 }, 9];
            // SAFETY: the title's function, which calls nothing while the lock is free, with a registry and a listener of this test's.
            unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u32, *mut u64)>(base + at)(to, who.as_mut_ptr()) };
            // SAFETY: what it wrote.
            let (lock, left) = unsafe { (to.add(lock / 4).read_volatile(), to.add(count / 4).read_volatile()) };
            assert_eq!((lock, who[0], who[1]), (0, 0, 0), "the lock is given back");
            left
        };
        for kind in kinds {
            assert_eq!([leave(kind, true), leave(kind, false)], [1, 1], "the title walks through the records either way");
        }
        install(crate::title::BUILD, base);
        for kind in kinds {
            assert_eq!([leave(kind, true), leave(kind, false)], [1, 2]);
        }
        // SAFETY: bytes of the program laid out.
        let now = |at: usize| unsafe { read::<u8>(base + at) };
        assert_eq!([HIT.0, LATER.0, STATES.0].map(now), [0xE9; 3]);
        assert_ne!(now(ASKED.0 + 1), ASKED.1[1]);
        // (Both pointers are null in a program that has not begun: the reset goes by.)
        // SAFETY: the title's function, now with ours before it.
        unsafe { std::mem::transmute::<usize, extern "system" fn()>(base + STATES.0)() };
        assert_eq!(MET[1].load(Relaxed), 1);
    }
}
