//! More places in some of the engine's pools, where it stops itself with none left (`CLANCY_JOB_ROOM`, `CLANCY_MODEL_ROOM`).
//!
//! The engine asks one small function how many places a pool has, by a number for each. That function is ours here, with the same answers but for these:
//!
//! **Jobs.** One pool has a place for each job that is not done yet. Where it is empty jobs of ours stand in ([`super::spare_jobs`]); with more places they
//! are wanted less often. The other has one for each thing that somebody waits for, and nothing stands in there: eighteen of the engine's functions take a
//! place, and it stops itself at once where there is none. The more jobs there are at a time, the more of those. Both have four times as many places.
//!
//! **Models.** The largest pool of the engine's models has 100,000 places ([`super::object_room`]). But each model has a place in a table of all models as
//! well, which had 60,000, so a crowd of them ended the game there before the pool was full (+0x2677612). The table gets as many more as its pools do.
//! Some models have something beside them, in a pool that ran empty with 76,000 of them: that one grows along. And the models of weapons, of whose 900 places
//! all but 37 were taken all the time, have 1,500.
//!
//! The engine must not load more for it: before it loads a piece of its map it compares the models there are and the piece's with the size of that table. With
//! a larger one it loaded half as many again, all of them more work in every frame. So that one question is answered without what is meant for a crowd
//! ([`limit`]): what is loaded, and the picture, stay as they were. Where the question cannot be answered so the models get nothing more.
//!
//! All of it lies in a heap of the engine's own in the PC's memory, which its start leaves nearly full. So that is made larger by what it takes
//! ([`heap_more`]). Where its size is not the known one, or any of the code compared is other code, everything stays the engine's. (Origin: NOTICE.md.)
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::title_code::{Code, on_by_default};

/// `(table, buckets, which, otherwise) -> how many`, whole, and its first instructions.
const ASKED: (usize, Code) = (0x50c_ef40, Code::new(50, 0x5ed7_7d0d_35e2_ea5f));
const BEGINS: [u8; 7] = [0x85, 0xd2, 0x74, 0x2a, 0x41, 0x89, 0xd2];

/// By how many places a pool grows.
#[derive(Clone, Copy)]
enum Grows {
    /// To four times as many, by no more than `by` and to no more than `most`.
    Fourfold { by: u32, most: u32 },
    /// To so many, for a crowd: the engine is not told of them where it asks how much it may load. `had`: what it gives it.
    Held { had: u32, most: u32 },
    /// To so many.
    To { had: u32, most: u32 },
}

struct Pool {
    /// Its number, where the engine has its address, and the bytes of an entry.
    which: u32,
    at: usize,
    bytes: u32,
    grows: Grows,
    /// For the log.
    what: &'static str,
}

const POOLS: [Pool; 5] = [
    // (A queue has 2,048 places, and who finds it full waits: no more than that.)
    Pool { which: 0xd984_b168, at: 0x0764_a8f0, bytes: 304, grows: Grows::Fourfold { by: 1_552, most: 2_000 }, what: "jobs" },
    // (A place's number has 17 bits, of which the last two mean something else.)
    Pool { which: 0x1174_1695, at: 0x098f_14e8, bytes: 168, grows: Grows::Fourfold { by: 4_096, most: 0x1_fffd }, what: "what is waited for" },
    // (`object_room` tells the engine the same number where it makes this one.)
    Pool { which: MODELS, at: 0x098f_14d0, bytes: 192, grows: Grows::Held { had: 55_000, most: super::object_room::TASKS_PLACES }, what: "models" },
    Pool { which: 0xe593_fecb, at: 0x092e_0458, bytes: 208, grows: Grows::To { had: 900, most: 1_500 }, what: "models of weapons" },
    Pool { which: 0x19b7_5682, at: 0x0999_e9a8, bytes: 64, grows: Grows::Held { had: 24_000, most: 48_000 }, what: "what some models have beside them" },
];
const MODELS: u32 = 0x1efc_75e3;

/// What has a place in the table of all models beside that in its pool: the numbers of the six pools.
const SHARE: [u32; 6] = [MODELS, 0x7459_9d94, 0xcc6d_84e1, 0xe593_fecb, 0xda79_3f18, 0x89fd_a7d2];
/// That table's number, and where the engine has it: itself, not its address. (A place's number has 22 bits in a model's handle.)
const SHARED: u32 = 0x76bc_4f20;
const SHARED_AT: usize = 0x076d_5c98;
/// What a place more in it takes: eight bytes, two in a list beside it and a bit in each of six more. Worked out, not seen.
const SHARED_BYTES: u32 = 11;

/// The function that looks whether a piece of the map may be loaded, whole, and the one it asks for the table's size, as five others do.
const LOADS: (usize, usize) = (0x96_2d70, 117);
const ASKS_SHARED: usize = 0x96_2df0;
/// Where the engine has the address of its table of sizes, and behind that address: the table and its buckets.
const SIZES: (usize, usize, usize) = (0xabb_eef0, 8, 0x10);

/// The size of the heap for each console, and what stands there. ([`crate::system::memory`] gives the smaller console the larger one's, and adds
/// [`heap_more`] to both.)
pub(crate) const HEAP: [(usize, u64); 2] = [(0x618_6280, 0x1020_0000), (0x618_62d0, 0x2540_0000)];
/// It is made of pages of 2 MiB.
const PAGE: u64 = 2 << 20;

/// In a pool: how many places it has, and behind that how many are taken.
const COUNT: usize = 0xc;

static BASE: AtomicUsize = AtomicUsize::new(0);
static MORE: AtomicU64 = AtomicU64::new(0);
/// Which of [`POOLS`] grow, and with [`MODELS`] the table: a bit each.
static GROW: AtomicU32 = AtomicU32::new(0);
const JOBS_BITS: u32 = 0b0_0011;
const MODEL_BITS: u32 = 0b1_1100;
/// The most places seen taken at the start of a frame, of each of [`POOLS`] and of the table.
static EVER: [AtomicU32; POOLS.len() + 1] = [const { AtomicU32::new(0) }; POOLS.len() + 1];

/// An entry of the engine's table of sizes: which, how many (-1: nobody says), and the next of its bucket.
#[repr(C)]
struct Entry {
    which: u32,
    many: u32,
    next: *const Entry,
}

/// What the engine's function answers.
///
/// # Safety
/// `table` is the engine's table of `buckets` lists, as it gives them.
unsafe fn engine_says(table: *const *const Entry, buckets: u32, which: u32, otherwise: u32) -> u32 {
    if buckets == 0 {
        return otherwise;
    }
    // SAFETY: by contract; each entry leads to the next or to nothing.
    unsafe {
        let mut at = *table.add((which % buckets) as usize);
        while let Some(entry) = at.as_ref() {
            if entry.which == which {
                return if entry.many == u32::MAX { otherwise } else { entry.many };
            }
            at = entry.next;
        }
    }
    otherwise
}

impl Grows {
    /// How many places a pool gets that has `many`: never fewer.
    fn places(self, many: u32) -> u32 {
        match self {
            Grows::Fourfold { by, most } => many.saturating_mul(4).min(many.saturating_add(by)).min(most).max(many),
            Grows::Held { most, .. } | Grows::To { most, .. } => many.max(most),
        }
    }

    /// By how many at the most.
    const fn by(self) -> u32 {
        match self {
            Grows::Fourfold { by, .. } => by,
            Grows::Held { had, most } | Grows::To { had, most } => most - had,
        }
    }
}

fn grows(which: u32, grow: u32) -> Option<&'static Pool> {
    POOLS.iter().enumerate().find(|(n, pool)| pool.which == which && grow >> n & 1 != 0).map(|(_, pool)| pool)
}

/// What the pools of [`SHARE`] have by the engine and what they get, added up; `held`: with what is meant for a crowd.
fn share(says: impl Fn(u32, u32) -> u32, grow: u32, held: bool) -> [u32; 2] {
    let mut all = [0u32; 2];
    for which in SHARE {
        // (One of which nothing is said gets the one place the engine asks with.)
        let many = says(which, 1);
        let gets = match grows(which, grow).map(|pool| pool.grows) {
            Some(Grows::Held { .. }) if !held => many,
            Some(grows) => grows.places(many),
            None => many,
        };
        all = [all[0].saturating_add(many), all[1].saturating_add(gets)];
    }
    all
}

/// What is answered in place of the engine's function.
///
/// # Safety
/// As [`engine_says`].
unsafe fn answer(table: *const *const Entry, buckets: u32, which: u32, otherwise: u32, grow: u32, held: bool) -> u32 {
    // SAFETY: by contract.
    let says = |which, otherwise| unsafe { engine_says(table, buckets, which, otherwise) };
    // (Some are asked for twice, the second time with the first answer for `otherwise`: what the engine does not say stays, or it would grow twice.)
    let many = says(which, u32::MAX);
    if many == u32::MAX {
        return otherwise;
    }
    if which == SHARED && grow & MODEL_BITS != 0 {
        let [had, have] = share(says, grow, held);
        return many.saturating_add(have - had);
    }
    grows(which, grow).map_or(many, |pool| pool.grows.places(many))
}

/// In place of the engine's function.
extern "system" fn asked(table: *const *const Entry, buckets: u32, which: u32, otherwise: u32) -> u32 {
    // SAFETY: the engine's own arguments.
    unsafe { answer(table, buckets, which, otherwise, GROW.load(Relaxed), true) }
}

/// What the engine is told its table of models has, where it asks whether it may load more: what it gets, less what is for a crowd.
extern "system" fn limit() -> u32 {
    let (sizes, table, buckets) = SIZES;
    // SAFETY: the engine asked for the size of that very table through the same address just before this was ours; it is there before it loads anything.
    unsafe {
        let of = ((BASE.load(Relaxed) + sizes) as *const usize).read();
        answer(((of + table) as *const *const *const Entry).read(), ((of + buckets) as *const u32).read(), SHARED, 1, GROW.load(Relaxed), false)
    }
}

/// What the pools `grow` names take more, by the bytes of their entries and the four beside each.
fn takes(grow: u32) -> u64 {
    let pools: u64 = POOLS.iter().enumerate().filter(|(n, _)| grow >> n & 1 != 0).map(|(_, pool)| u64::from(pool.grows.by()) * u64::from(pool.bytes + 4)).sum();
    let table: u64 = POOLS.iter().enumerate().filter(|(n, pool)| grow >> n & 1 != 0 && SHARE.contains(&pool.which)).map(|(_, pool)| u64::from(pool.grows.by() * SHARED_BYTES)).sum();
    pools + table
}

/// By how many bytes the heap these pools lie in is to be larger.
pub(crate) fn heap_more() -> u64 {
    MORE.load(Relaxed)
}

/// Where in `code`, the function that begins at `at`, the one call of `target` is. None as well where there are two.
fn the_call(code: &[u8], at: usize, target: usize) -> Option<usize> {
    let is = |n: &usize| code[*n] == 0xE8 && (at + n + 5).wrapping_add_signed(i32::from_le_bytes([code[n + 1], code[n + 2], code[n + 3], code[n + 4]]) as isize) == target;
    let mut calls = (0..code.len().saturating_sub(4)).filter(is);
    calls.next().filter(|_| calls.next().is_none())
}

/// Has the engine's look at how much it may load go to [`limit`].
///
/// # Safety
/// As [`install`].
unsafe fn keep_limit(base: usize) -> Result<(), String> {
    let at = base + LOADS.0;
    // SAFETY: mapped code of this image.
    let code = unsafe { std::slice::from_raw_parts(at as *const u8, LOADS.1) };
    let n = the_call(code, at, base + ASKS_SHARED).ok_or("it does not ask once")?;
    let old = <[u8; 5]>::try_from(&code[n..n + 5]).map_err(|e| e.to_string())?;
    // SAFETY: a direct call; ours takes nothing and gives a number, as the engine's does.
    unsafe { clancy_native_loader::call_site(at + n, &old, limit as *const () as usize) }.map_err(|e| e.to_string())
}

/// # Safety
/// As [`install`].
unsafe fn place(base: usize, mut grow: u32) -> Result<u32, String> {
    // SAFETY: this image, mapped at `base`.
    if !ASKED.1.is(unsafe { std::slice::from_raw_parts((base + ASKED.0) as *const u8, ASKED.1.len) }) {
        return Err(format!("+{:#x} is other code", ASKED.0));
    }
    for (at, is) in HEAP {
        // SAFETY: a number of this image's data.
        let there = unsafe { ((base + at) as *const u64).read_unaligned() };
        if there != is {
            return Err(format!("the heap's size at +{at:#x} is another ({there:#x})"));
        }
    }
    BASE.store(base, Relaxed);
    if grow & MODEL_BITS != 0
        // SAFETY: by contract.
        && let Err(why) = unsafe { keep_limit(base) }
    {
        tracing::warn!("the engine's pools: the table of models keeps its size: +{:#x}: {why}", LOADS.0);
        grow &= !MODEL_BITS;
    }
    // (Until this stands the one question above is answered with the engine's own number.)
    if grow == 0 {
        return Ok(0);
    }
    // SAFETY: by contract; ours does all that the engine's does.
    unsafe { clancy_native_loader::replace(base + ASKED.0, &BEGINS, asked as *const () as usize) }.map_err(|e| e.to_string())?;
    GROW.store(grow, Relaxed);
    MORE.store(takes(grow).next_multiple_of(PAGE), Relaxed);
    Ok(grow)
}

/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet.
pub(super) unsafe fn install(base: usize) {
    let (jobs, models) = (on_by_default("CLANCY_JOB_ROOM"), on_by_default("CLANCY_MODEL_ROOM"));
    let grow = if jobs { JOBS_BITS } else { 0 } | if models { MODEL_BITS } else { 0 };
    if grow == 0 {
        return tracing::info!("the engine's pools: its own room for jobs and models (CLANCY_JOB_ROOM, CLANCY_MODEL_ROOM)");
    }
    // SAFETY: by contract.
    match unsafe { place(base, grow) } {
        Ok(grow) => tracing::info!(
            "the engine's pools: more places for jobs: {}, for models: {}; their heap {} MiB more (CLANCY_JOB_ROOM, CLANCY_MODEL_ROOM)",
            grow & JOBS_BITS != 0,
            grow & MODEL_BITS != 0,
            heap_more() >> 20
        ),
        Err(why) => tracing::warn!("the engine's pools keep their places: {why}"),
    }
}

/// How many places are taken and how many there are, of each of [`POOLS`] and of the table; none before the engine has made it.
fn seen(base: usize) -> [Option<(u32, u32)>; POOLS.len() + 1] {
    std::array::from_fn(|n| {
        // SAFETY: the program is mapped at `base`; the engine sets a pool's address once it is made, and keeps the pool to its end. The table is its data.
        unsafe {
            let at = match POOLS.get(n) {
                Some(pool) => (*((base + pool.at) as *const AtomicUsize)).load(Relaxed),
                None => base + SHARED_AT,
            };
            if at == 0 {
                return None;
            }
            let [of, used] = [COUNT, COUNT + 4].map(|field| (*((at + field) as *const AtomicU32)).load(Relaxed));
            (of != 0).then_some((used, of))
        }
    })
}

/// Once a frame.
pub(super) fn look() {
    let base = BASE.load(Relaxed);
    if base != 0 {
        EVER.iter().zip(seen(base)).for_each(|(ever, now)| _ = ever.fetch_max(now.map_or(0, |(used, _)| used), Relaxed));
    }
}

/// For the log's line of the engine's pools.
pub(super) fn line() -> String {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return String::new();
    }
    let what = POOLS.iter().map(|pool| pool.what).chain(["the table of all models"]);
    let told = what.zip(seen(base)).zip(&EVER).filter(|((what, _), _)| *what != "models");
    told.filter_map(|((what, now), ever)| now.map(|(used, of)| format!("; {what}: {used} of {of}, at most {}", ever.load(Relaxed).max(used)))).collect()
}

#[cfg(test)]
mod tests {
    use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic, OpKind, Register};

    use super::super::title_code::{in_file, player_copy};
    use super::*;

    /// A table of sizes of one list.
    fn table(of: &[(u32, u32)]) -> (Vec<Entry>, [*const Entry; 1]) {
        let mut entries: Vec<Entry> = Vec::with_capacity(of.len());
        for &(which, many) in of {
            let next = entries.last().map_or(std::ptr::null(), |last| &raw const *last);
            entries.push(Entry { which, many, next });
        }
        let first = [&raw const *entries.last().unwrap()];
        (entries, first)
    }

    /// The engine's numbers.
    const ITS: [(u32, u32); 11] = [
        (MODELS, 55_000), (0x7459_9d94, 3_500), (0xcc6d_84e1, 350), (0xe593_fecb, 900), (0xda79_3f18, 110), (0x89fd_a7d2, 5),
        (SHARED, 60_000), (0xd984_b168, 448), (0x1174_1695, 1_000), (0x19b7_5682, 24_000), (0x1234_5678, 77),
    ];

    #[test]
    fn only_these_pools_grow_and_what_is_loaded_stays() {
        let (_entries, lists) = table(&ITS);
        // SAFETY: a table of the test's.
        let ask = |which, otherwise, grow, held| unsafe { answer(lists.as_ptr(), 1, which, otherwise, grow, held) };
        let all = JOBS_BITS | MODEL_BITS;
        for (which, many) in ITS {
            assert_eq!(ask(which, 1, 0, true), many, "nothing is on");
            let more = match which {
                MODELS => 100_000,
                0xe593_fecb => 1_500,
                SHARED => 60_000 + 45_000 + 600,
                0xd984_b168 => 1_792,
                0x1174_1695 => 4_000,
                0x19b7_5682 => 48_000,
                _ => many,
            };
            assert_eq!(ask(which, 1, all, true), more, "{which:#x}");
            let job = [0xd984_b168, 0x1174_1695].contains(&which);
            assert_eq!(ask(which, 1, JOBS_BITS, true), if job { more } else { many }, "{which:#x}, the jobs alone");
            assert_eq!(ask(which, 1, MODEL_BITS, true), if job { many } else { more }, "{which:#x}, the models alone");
        }
        // Who asks whether more may be loaded hears of no place for a crowd. (The weapons' are counted in the sum it compares.)
        assert_eq!((ask(SHARED, 1, all, false), ask(SHARED, 1, JOBS_BITS, false)), (60_600, 60_000));
        // What the engine has no number for stays what it asks with, and grows once.
        assert_eq!((ask(0x9999, 5, all, true), ask(0x9999, 1_792, all, true)), (5, 1_792));
        // SAFETY: nothing is read.
        assert_eq!(unsafe { answer(std::ptr::null(), 0, SHARED, 1, all, true) }, 1);
        // The table is never full before the pools are.
        let pools: u32 = SHARE.iter().map(|&which| ask(which, 1, all, true)).sum();
        assert!(ask(SHARED, 1, all, true) >= pools && ask(SHARED, 1, all, true) < 1 << 22);
    }

    #[test]
    fn no_pool_shrinks_or_passes_what_its_numbers_can_say() {
        for pool in &POOLS {
            assert!([0, 1, 448, 5_000, 200_000, u32::MAX].iter().all(|&many| pool.grows.places(many) >= many), "{}", pool.what);
            if let Grows::Fourfold { by, most } = pool.grows {
                assert!((0..5_000).all(|many| pool.grows.places(many) <= many.max(most) && pool.grows.places(many) - many <= by), "{}", pool.what);
            }
            let (Grows::Fourfold { most, .. } | Grows::Held { most, .. } | Grows::To { most, .. }) = pool.grows;
            assert!(most < 0x1_fffe, "{}: a place's number has 17 bits, and the last two mean something else", pool.what);
        }
        let of = |grow| takes(grow).next_multiple_of(PAGE) >> 20;
        assert_eq!((of(0), of(JOBS_BITS), of(MODEL_BITS), of(JOBS_BITS | MODEL_BITS)), (0, 2, 12, 12));
    }

    /// The engine's code from the player's copy (`CLANCY_GAME_DIR`; skipped without, and only read): each pool's number, entry and address where it is made,
    /// the heap's sizes, and the one question.
    #[test]
    fn the_pools_and_their_heap_are_the_engines() {
        let Some(file) = player_copy() else { return };
        let bytes = |at: usize, len: usize| in_file(&file, at, len).expect("in the file");
        assert!(ASKED.1.is(bytes(ASKED.0, ASKED.1.len)) && bytes(ASKED.0, 7) == BEGINS);
        for (at, is) in HEAP {
            assert_eq!(u64::from_le_bytes(bytes(at, 8).try_into().unwrap()), is, "+{at:#x}");
        }
        for (pool, (maker, len)) in POOLS.iter().zip([(0x5b7_b0e0, 0x80), (0x5b7_b060, 0x80), (0x5ab_b920, 0x80), (0x5ab_bda0, 0x80), (0x5ab_bc20, 0x80)]) {
            let makes: Vec<Instruction> = Decoder::with_ip(64, bytes(maker, len), maker as u64, DecoderOptions::NONE).into_iter().collect();
            let says = |number: u32| makes.iter().any(|i| i.mnemonic() == Mnemonic::Mov && i.op0_register() == Register::R8D && i.op1_kind() == OpKind::Immediate32 && i.immediate32() == number);
            assert!(makes.iter().any(|i| i.flow_control() == FlowControl::Call && i.near_branch64() == ASKED.0 as u64), "+{maker:#x}");
            assert!(says(pool.which) && says(pool.bytes), "+{maker:#x}");
            assert!(makes.iter().any(|i| i.is_ip_rel_memory_operand() && i.op0_kind() == OpKind::Memory && i.ip_rel_memory_address() == pool.at as u64), "+{maker:#x}");
        }
        let code = bytes(LOADS.0, LOADS.1);
        assert!(the_call(code, LOADS.0, ASKS_SHARED).is_some());
        assert_eq!(the_call(&[code, code].concat(), LOADS.0, ASKS_SHARED), the_call(code, LOADS.0, ASKS_SHARED), "the second one's goes elsewhere");
    }

    /// The same in an image laid out for the test: all of it goes in, or nothing does where a byte differs.
    #[test]
    fn other_code_stays_as_it_is() {
        if player_copy().is_none() || std::env::var_os("CLANCY_TEST_GAME_EXE").is_none() {
            return;
        }
        let base = crate::engine::title_exe::mapped();
        // SAFETY (all): a copy of the program for this test, of which nothing runs.
        let begins = || unsafe { ((base + ASKED.0) as *const [u8; 7]).read() };
        let flip = |at: usize| unsafe { *((base + at) as *mut u8) ^= 1 };
        for at in [ASKED.0 + 20, HEAP[0].0, HEAP[1].0 + 3] {
            flip(at);
            assert!(unsafe { place(base, JOBS_BITS | MODEL_BITS) }.is_err(), "+{at:#x}");
            assert_eq!((begins(), heap_more(), GROW.load(Relaxed)), (BEGINS, 0, 0));
            flip(at);
        }
        assert_eq!(unsafe { place(base, JOBS_BITS | MODEL_BITS) }, Ok(JOBS_BITS | MODEL_BITS));
        assert!(begins() != BEGINS && heap_more() == 12 << 20);
        // The engine's own question goes to ours.
        let (_entries, lists) = table(&ITS);
        let ask = unsafe { std::mem::transmute::<usize, extern "system" fn(*const *const Entry, u32, u32, u32) -> u32>(base + ASKED.0) };
        assert_eq!([0xd984_b168, SHARED, 0x1234_5678].map(|which| ask(lists.as_ptr(), 1, which, 1)), [1_792, 105_600, 77]);
        // (The other tests begin with nothing in place.)
        (GROW.store(0, Relaxed), MORE.store(0, Relaxed), BASE.store(0, Relaxed));
    }
}
