//! `CLANCY_TITLE_PSO_CACHE`: the title asks its pipeline lookup
//! (`+0xB5A5D0`, a descriptor of 32 bytes and whether to compile at once)
//! for a pipeline object at every draw. The lookup hashes the program's
//! hash, the hashes of the blend, depth and raster states the descriptor
//! names, and its last eleven bytes, and finds the hash in a table under a
//! lock that every recording thread takes. Here each thread keeps, by all
//! of those inputs themselves (not their hash), the object the lookup gave
//! it, and gives it again for the same inputs without the lookup.
//!
//! When a kept object could be wrong, and why it is not:
//! - The lookup gives an object made once per hash: a new one is made into
//!   a table of new ones, which the title merges into the main table (the
//!   same objects, `+0xC9E5E0`); objects leave the tables only when the
//!   title tears them all down (`+0x2482C70`, hooked here, one caller) and
//!   when the process ends. Read in the executable: only those, the lookup
//!   and the tables' first setting address the main table (the tests read
//!   every instruction of the image for it).
//! - Every teardown moves an epoch on, as it begins and as it ends; a kept
//!   object is given only for the epoch it was kept in, and only if the
//!   epoch has not moved while it was looked up. One given just before a
//!   teardown begins is given as the title's lookup would have given it.
//! - An object is kept only when the lookup's main table is there (its
//!   size and place not zero), the epoch did not move during the lookup,
//!   and the descriptor still reads the same after it. When the table is
//!   seen gone, the epoch moves on as well.
//! - A lookup asked to compile at once, a descriptor with a vertex layout
//!   of its own (another input to the hash), and state slots past the ends
//!   of the title's tables always go to the title's lookup.
//!
//! `verify` gives the title's answer every time and counts the kept objects
//! that differ from it; the log says how many were kept, checked and
//! differed every [`REPORT_EVERY`] and at each teardown. The default
//! ([`DEFAULT`]) is on since a 10-minute run in the game checked 33,753,754
//! kept objects and none differed (2.0); `verify` checks again, `0` leaves the lookup as
//! it is. `CLANCY_AB` can turn it on and off by phases.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

pub(super) const SWITCH: &str = "CLANCY_TITLE_PSO_CACHE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    On,
    Verify,
}

/// The mode when `CLANCY_TITLE_PSO_CACHE` is unset (or not one of its
/// words): on, since a 10-minute `verify` run in the game checked 33,753,754
/// kept objects with none that differed (2.0).
pub(super) const DEFAULT: Option<Mode> = Some(Mode::On);

/// How often the checking mode writes its counts in the log.
pub(super) const REPORT_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// What `CLANCY_TITLE_PSO_CACHE` asks: [`DEFAULT`] unless an off word, an
/// on word or `verify`.
pub(super) fn mode() -> Option<Mode> {
    let words = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];
    match clancy_core::switch::word(SWITCH, &words) {
        None => DEFAULT,
        Some(w) if w.eq_ignore_ascii_case("verify") => Some(Mode::Verify),
        Some(w) if ["1", "on", "true", "yes"].iter().any(|on| on.eq_ignore_ascii_case(w)) => Some(Mode::On),
        Some(_) => None,
    }
}

/// The lookup, its first 196 bytes as read in build 1.0.2.1's executable:
/// its entry (the first six moved by the detour: `push r15; push r14; push
/// r13`) and every read of the descriptor and of the state tables that
/// [`Tables::key`] does as it does.
const LOOKUP_AT: usize = 0xB5_A5D0;
const LOOKUP_ENTRY: usize = 6;
const LOOKUP_READS: [u8; 196] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x8B, 0x01, 0x48, 0x89, 0xCE, 0x48,
    0x8B, 0x49, 0x08, 0x49, 0xBF, 0xB1, 0xBF, 0x6F, 0xD0, 0xC4, 0x95, 0x1E, 0x65, 0x88, 0x54, 0x24, 0x2F, 0x4C, 0x8B, 0x70, 0x68, 0x48, 0x85,
    0xC9, 0x0F, 0x85, 0xF0, 0x06, 0x00, 0x00, 0x31, 0xFF, 0x80, 0x7E, 0x1F, 0x00, 0x48, 0x8D, 0x56, 0x12, 0x4C, 0x8D, 0x05, 0x2A, 0xC9, 0x27,
    0x09, 0x0F, 0xB7, 0x46, 0x10, 0x48, 0x8D, 0x0D, 0xAF, 0xD8, 0xA4, 0x06, 0x4C, 0x8D, 0x0D, 0x48, 0xAA, 0xA4, 0x06, 0x49, 0xBD, 0x00, 0x00,
    0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x48, 0x8B, 0x44, 0xC1, 0x10, 0x48, 0x8D, 0x4E, 0x17, 0x4C, 0x0F, 0x45, 0xC2, 0x41, 0x0F, 0xB7, 0x10,
    0x4C, 0x8D, 0x05, 0x76, 0xB2, 0xA4, 0x06, 0x4C, 0x8B, 0x60, 0x08, 0x49, 0x8B, 0x54, 0xD0, 0x10, 0x44, 0x0F, 0xB6, 0x46, 0x14, 0x4D, 0x01,
    0xFC, 0x4F, 0x8B, 0x44, 0xC1, 0x10, 0x48, 0x8B, 0x6A, 0x08, 0xBA, 0x09, 0x00, 0x00, 0x00, 0x49, 0x8B, 0x58, 0x08, 0x4C, 0x01, 0xFD, 0x4C,
    0x01, 0xFB, 0xE8, 0xE8, 0x82, 0x6D, 0x04, 0x0F, 0xB6, 0x4E, 0x16, 0x48, 0x8D, 0x15, 0xED, 0xA1, 0xA4, 0x06, 0x4C, 0x01, 0xF8, 0x4D, 0x01,
    0xFE, 0x4C, 0x8B, 0x04, 0xCA, 0x0F, 0xB6, 0x4E, 0x15, 0x83, 0xE1, 0x7F,
];
/// The teardown of the tables: `push r14; push rsi; push rdi; push rbp;
/// push rbx; sub rsp, 20h` (the first six moved by the detour).
const TEARDOWN_AT: usize = 0x248_2C70;
const TEARDOWN_ENTRY: [u8; 10] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20];

/// The main table's size (u32) and place, and the three state tables
/// (pointers, by the descriptor's slot; their sizes from the title's loops
/// that free them, `+0x2475AC0`, `+0x2475B00`, `+0x2475B40`), and the depth
/// slot taken when the descriptor's depth format is zero (u16).
const MAIN_SIZE: usize = 0x75D_5AD8;
const MAIN_AT: usize = 0x75D_5AE0;
const BLEND: (usize, usize) = (0x75A_7EE0, 512);
const DEPTH: (usize, usize) = (0x75A_58D0, 270);
const RASTER: (usize, usize) = (0x75A_5080, 78);
const DEPTH_DEFAULT: usize = 0x9DD_6F40;

/// Where the title's tables are.
#[derive(Clone, Copy, Debug)]
struct Tables {
    main_size: usize,
    main_at: usize,
    blend: usize,
    depth: usize,
    raster: usize,
    depth_default: usize,
}

/// Everything the lookup's hash is made of, for a descriptor without a
/// vertex layout of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Key {
    program: u64,
    blend: u64,
    depth: u64,
    raster: u64,
    /// The descriptor's bytes 0x18..0x20 (the last, the depth format).
    tail: u64,
    /// `desc[0x15] & 0x7F`, `desc[0x16]`, `desc[0x17]`.
    small: u32,
}

/// # Safety
/// `at` is readable for a `T`.
unsafe fn read<T: Copy>(at: usize) -> T {
    // SAFETY: by contract; the title's memory, read as its code reads it.
    unsafe { (at as *const T).read_volatile() }
}

impl Tables {
    fn of(base: usize) -> Self {
        Tables {
            main_size: base + MAIN_SIZE,
            main_at: base + MAIN_AT,
            blend: base + BLEND.0,
            depth: base + DEPTH.0,
            raster: base + RASTER.0,
            depth_default: base + DEPTH_DEFAULT,
        }
    }

    /// # Safety
    /// The tables are the title's (or a test's), mapped.
    unsafe fn live(&self) -> bool {
        // SAFETY: by contract.
        unsafe { read::<u32>(self.main_size) != 0 && read::<usize>(self.main_at) != 0 }
    }

    /// The inputs of the lookup's hash for `desc`, read as the lookup reads
    /// them; `None` when the lookup would hash something more, or a slot is
    /// past its table's end, or an entry is missing.
    ///
    /// # Safety
    /// `desc` is a descriptor the title passes its lookup, the tables mapped.
    unsafe fn key(&self, desc: usize) -> Option<Key> {
        // SAFETY: the descriptor's 32 bytes and what they point to, as the
        // lookup reads them; the slots bounded by the tables' sizes.
        unsafe {
            let program = read::<usize>(desc);
            if program == 0 {
                return None;
            }
            if read::<usize>(desc + 8) != 0 {
                let shader = read::<usize>(program + 8);
                if shader != 0 && read::<u8>(shader + 0x56) & 0x10 == 0 {
                    return None;
                }
            }
            let tail = read::<u64>(desc + 0x18);
            let slot = |table: (usize, usize), slot: usize| -> Option<usize> {
                let entry = (slot < table.1).then(|| read::<usize>(table.0 + slot * 8))?;
                (entry != 0).then_some(entry)
            };
            let depth_slot = if tail >> 56 == 0 { read::<u16>(self.depth_default) } else { read::<u16>(desc + 0x12) };
            let blend = slot((self.blend, BLEND.1), usize::from(read::<u16>(desc + 0x10)))?;
            let depth = slot((self.depth, DEPTH.1), usize::from(depth_slot))?;
            let raster = slot((self.raster, RASTER.1), usize::from(read::<u8>(desc + 0x14)))?;
            Some(Key {
                program: read::<u64>(program + 0x68),
                blend: read::<u64>(blend + 8),
                depth: read::<u64>(depth + 8),
                raster: read::<u64>(raster + 8),
                tail,
                small: u32::from(read::<u8>(desc + 0x15) & 0x7F)
                    | u32::from(read::<u8>(desc + 0x16)) << 8
                    | u32::from(read::<u8>(desc + 0x17)) << 16,
            })
        }
    }
}

/// A kept object: the inputs, the epoch it was kept in (0: none), the object.
#[repr(C, align(64))]
#[derive(Clone, Copy, Default)]
struct Kept {
    key: Key,
    epoch: u64,
    object: usize,
}

const _: () = assert!(std::mem::size_of::<Kept>() == 64);

const SETS: usize = 128;

/// One thread's kept objects: 128 sets of two, the older of each replaced.
struct Cache {
    sets: [[Kept; 2]; SETS],
    older: [u8; SETS],
}

impl Cache {
    fn new() -> Box<Self> {
        Box::new(Cache { sets: [[Kept::default(); 2]; SETS], older: [0; SETS] })
    }

    fn set(key: &Key) -> usize {
        let mut h = key.program
            ^ key.blend.rotate_left(17)
            ^ key.depth.rotate_left(31)
            ^ key.raster.rotate_left(47)
            ^ key.tail.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ u64::from(key.small).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        h ^= h >> 29;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 32;
        h as usize % SETS
    }
}

/// Where a thread's kept objects are.
trait Keeps {
    fn find(&mut self, key: &Key, epoch: u64) -> Option<usize>;
    fn keep(&mut self, key: &Key, epoch: u64, object: usize);
}

impl Keeps for Cache {
    fn find(&mut self, key: &Key, epoch: u64) -> Option<usize> {
        let s = Self::set(key);
        let way = self.sets[s].iter().position(|k| k.epoch == epoch && k.key == *key)?;
        self.older[s] = 1 - way as u8;
        Some(self.sets[s][way].object)
    }

    fn keep(&mut self, key: &Key, epoch: u64, object: usize) {
        let s = Self::set(key);
        let way = self.sets[s].iter().position(|k| k.key == *key).unwrap_or(usize::from(self.older[s]));
        self.sets[s][way] = Kept { key: *key, epoch, object };
        self.older[s] = 1 - way as u8;
    }
}

thread_local! {
    /// This thread's, made at its first lookup (16 KiB, off its stack).
    static THREAD: RefCell<Option<Box<Cache>>> = const { RefCell::new(None) };
}

/// This thread's kept objects; a lookup inside a lookup (or one while the
/// thread ends) finds none and keeps none.
struct ThisThread;

impl ThisThread {
    fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> Option<R> {
        THREAD.try_with(|cell| cell.try_borrow_mut().ok().map(|mut c| f(c.get_or_insert_with(Cache::new)))).ok().flatten()
    }
}

impl Keeps for ThisThread {
    fn find(&mut self, key: &Key, epoch: u64) -> Option<usize> {
        Self::with(|c| c.find(key, epoch)).flatten()
    }

    fn keep(&mut self, key: &Key, epoch: u64, object: usize) {
        Self::with(|c| c.keep(key, epoch, object));
    }
}

/// The epoch, and what the lookups have seen.
struct State {
    /// Moves on at each teardown's start and end, and when the main table
    /// is seen gone; never 0.
    epoch: AtomicU64,
    /// Whether a lookup saw the main table there since it was last seen gone.
    seen_live: AtomicBool,
    verify: AtomicBool,
    /// Objects kept, kept ones checked against the lookup, and those that differed.
    kept: AtomicU64,
    checked: AtomicU64,
    differed: AtomicU64,
    /// When the checking mode next writes its counts (ms from the first
    /// lookup; 0 before it).
    next_report_ms: AtomicU64,
}

impl State {
    const fn new() -> Self {
        State {
            epoch: AtomicU64::new(1),
            seen_live: AtomicBool::new(false),
            verify: AtomicBool::new(false),
            kept: AtomicU64::new(0),
            checked: AtomicU64::new(0),
            differed: AtomicU64::new(0),
            next_report_ms: AtomicU64::new(0),
        }
    }

    /// In the checking mode, the counts in the log once every
    /// [`REPORT_EVERY`] (the first lookup sets the clock going); `true` when
    /// this call wrote them.
    fn report_due(&self, now_ms: u64) -> bool {
        let due = self.next_report_ms.load(Ordering::Relaxed);
        if now_ms < due {
            return false;
        }
        let next = now_ms + REPORT_EVERY.as_millis() as u64;
        if self.next_report_ms.compare_exchange(due, next, Ordering::Relaxed, Ordering::Relaxed).is_err() || due == 0 {
            return false;
        }
        tracing::info!("title cpu: kept pipeline objects: {}", self.counts());
        true
    }

    fn counts(&self) -> String {
        format!(
            "kept={} checked={} differed={} ({SWITCH}=verify)",
            self.kept.load(Ordering::Relaxed),
            self.checked.load(Ordering::Relaxed),
            self.differed.load(Ordering::Relaxed)
        )
    }

    fn next_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
}

static STATE: State = State::new();
static BASE: AtomicUsize = AtomicUsize::new(0);
static LOOKUP: AtomicUsize = AtomicUsize::new(0);
static TEARDOWN: AtomicUsize = AtomicUsize::new(0);
/// The phase bit when it turns on and off by phases, else `u32::MAX`.
static PHASE: AtomicU32 = AtomicU32::new(u32::MAX);

/// The lookup with kept objects: `title` is the title's lookup for `desc`.
///
/// # Safety
/// `desc` is what the title passes its lookup; the tables are mapped.
unsafe fn look_up(state: &State, tables: &Tables, keeps: &mut impl Keeps, desc: usize, at_once: u8, title: impl Fn() -> usize) -> usize {
    if state.verify.load(Ordering::Relaxed) {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        state.report_due(START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64);
    }
    if at_once != 0 {
        return title();
    }
    // SAFETY: by contract, for every read of the tables and the descriptor.
    unsafe {
        if !tables.live() {
            if state.seen_live.swap(false, Ordering::AcqRel) {
                state.next_epoch();
            }
            return title();
        }
        if !state.seen_live.load(Ordering::Relaxed) {
            state.seen_live.store(true, Ordering::Release);
        }
        let epoch = state.epoch.load(Ordering::Acquire);
        let Some(key) = tables.key(desc) else {
            return title();
        };
        if let Some(kept) = keeps.find(&key, epoch)
            && state.epoch.load(Ordering::Acquire) == epoch
        {
            if !state.verify.load(Ordering::Relaxed) {
                return kept;
            }
            let given = title();
            state.checked.fetch_add(1, Ordering::Relaxed);
            if given != kept {
                let n = state.differed.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= 16 {
                    tracing::warn!("title cpu: a kept pipeline object {kept:#x} is not the lookup's {given:#x} ({SWITCH}=verify, {n} so far)");
                }
            }
            return given;
        }
        let object = title();
        if object != 0 && tables.live() && state.epoch.load(Ordering::Acquire) == epoch && tables.key(desc) == Some(key) {
            keeps.keep(&key, epoch, object);
            if state.verify.load(Ordering::Relaxed) {
                state.kept.fetch_add(1, Ordering::Relaxed);
            }
        }
        object
    }
}

type Lookup = extern "win64" fn(usize, usize, usize, usize) -> usize;

/// In place of the title's lookup (`rcx` the descriptor, `dl` whether to
/// compile at once; the other argument registers passed on as they are).
extern "win64" fn lookup(desc: usize, at_once: usize, r8: usize, r9: usize) -> usize {
    // SAFETY: the detour stored the function as it was before the hook
    // could be reached; same registers.
    let title: Lookup = unsafe { std::mem::transmute(LOOKUP.load(Ordering::Acquire)) };
    let phase = PHASE.load(Ordering::Relaxed);
    if phase != u32::MAX && !clancy_gpu::ab_switch_on(phase) {
        return title(desc, at_once, r8, r9);
    }
    let tables = Tables::of(BASE.load(Ordering::Relaxed));
    // SAFETY: the title's descriptor and tables.
    unsafe { look_up(&STATE, &tables, &mut ThisThread, desc, at_once as u8, || title(desc, at_once, r8, r9)) }
}

/// In place of the title's teardown: the epoch moves on before and after it.
extern "win64" fn teardown(rcx: usize, rdx: usize, r8: usize, r9: usize) -> usize {
    STATE.next_epoch();
    // SAFETY: as for the lookup.
    let title: Lookup = unsafe { std::mem::transmute(TEARDOWN.load(Ordering::Acquire)) };
    let r = title(rcx, rdx, r8, r9);
    STATE.next_epoch();
    if STATE.verify.load(Ordering::Relaxed) {
        tracing::info!("title cpu: the pipeline table torn down; kept pipeline objects: {}", STATE.counts());
    }
    r
}

/// Places the lookup with kept objects and the teardown's epoch.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base` and no title code runs yet.
pub(super) unsafe fn install(base: usize, verify: bool, phase: Option<u32>) -> Result<(), String> {
    // SAFETY: inside the mapped image, by contract.
    for (rva, bytes) in [(LOOKUP_AT, &LOOKUP_READS[..]), (TEARDOWN_AT, &TEARDOWN_ENTRY[..])] {
        if !unsafe { super::holds(base, rva, bytes) } {
            return Err(format!("title+{rva:#x} is not the code read"));
        }
    }
    BASE.store(base, Ordering::Relaxed);
    STATE.verify.store(verify, Ordering::Relaxed);
    PHASE.store(phase.unwrap_or(u32::MAX), Ordering::Relaxed);
    // SAFETY: the functions' entries, whole instructions no branch enters
    // (the tests read every branch of the image), no title code runs yet.
    // The teardown first: no object is kept before its epoch can move.
    unsafe {
        clancy_loader::detour(base + TEARDOWN_AT, &TEARDOWN_ENTRY[..6], &[], teardown as *const () as usize, &TEARDOWN)
            .map_err(|e| e.to_string())?;
        clancy_loader::detour(base + LOOKUP_AT, &LOOKUP_READS[..LOOKUP_ENTRY], &[], lookup as *const () as usize, &LOOKUP)
            .map_err(|e| format!("{e} (the teardown's epoch stays, harmless)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The title's tables and one descriptor, in memory of the test's.
    struct World {
        main: Box<[u64; 2]>,
        blend: Vec<usize>,
        depth: Vec<usize>,
        raster: Vec<usize>,
        depth_default: Box<u16>,
        states: Vec<Box<[u64; 2]>>,
        program: Box<[u64; 16]>,
        shader: Box<[u8; 0x60]>,
        desc: Box<[u8; 32]>,
    }

    impl World {
        fn new() -> Self {
            let states: Vec<Box<[u64; 2]>> = (0..8u64).map(|n| Box::new([0, 0x5157_0000 + n])).collect();
            let at = |n: usize| &*states[n] as *const [u64; 2] as usize;
            let mut blend = vec![0usize; BLEND.1];
            let mut depth = vec![0usize; DEPTH.1];
            let mut raster = vec![0usize; RASTER.1];
            (blend[3], blend[511], depth[5], depth[269], raster[7], raster[77]) = (at(0), at(1), at(2), at(3), at(4), at(5));
            depth[6] = at(6);
            let mut program = Box::new([0u64; 16]);
            program[0x68 / 8] = 0xABCD_0001;
            let mut w = World {
                main: Box::new([1, 0x1000]),
                blend,
                depth,
                raster,
                depth_default: Box::new(6),
                states,
                program,
                shader: Box::new([0; 0x60]),
                desc: Box::new([0; 32]),
            };
            w.desc[..8].copy_from_slice(&(w.program.as_ptr() as u64).to_le_bytes());
            w.desc[0x10..0x12].copy_from_slice(&3u16.to_le_bytes());
            w.desc[0x12..0x14].copy_from_slice(&5u16.to_le_bytes());
            w.desc[0x14] = 7;
            w.desc[0x15..0x20].copy_from_slice(&[0x81, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0x2D]);
            w
        }

        fn tables(&self) -> Tables {
            Tables {
                main_size: self.main.as_ptr() as usize,
                main_at: self.main.as_ptr() as usize + 8,
                blend: self.blend.as_ptr() as usize,
                depth: self.depth.as_ptr() as usize,
                raster: self.raster.as_ptr() as usize,
                depth_default: &*self.depth_default as *const u16 as usize,
            }
        }

        fn desc(&self) -> usize {
            self.desc.as_ptr() as usize
        }

        fn key(&self) -> Option<Key> {
            // SAFETY: the test's memory.
            unsafe { self.tables().key(self.desc()) }
        }
    }

    #[test]
    fn the_key_is_what_the_lookup_hashes() {
        let mut w = World::new();
        let k = w.key().expect("a key");
        assert_eq!((k.program, k.blend, k.depth, k.raster), (0xABCD_0001, 0x5157_0000, 0x5157_0002, 0x5157_0004));
        assert_eq!(k.small, 0x01 | 2 << 8 | 3 << 16, "desc[0x15] without its top bit");
        // Each byte the hash reads changes the key; the top bit of 0x15 does not.
        for at in 0x15..0x20 {
            let was = w.desc[at];
            w.desc[at] ^= if at == 0x15 { 0x01 } else { 0x40 };
            assert_ne!(w.key(), Some(k), "byte {at:#x}");
            w.desc[at] = was;
        }
        w.desc[0x15] ^= 0x80;
        assert_eq!(w.key(), Some(k));
        w.desc[0x15] ^= 0x80;
        // The states' hashes are read through their slots.
        w.states[0][1] = 77;
        assert_ne!(w.key(), Some(k));
        w.states[0][1] = 0x5157_0000;
        // A depth format of zero takes the default depth slot, whatever the descriptor's.
        w.desc[0x1F] = 0;
        let k0 = w.key().unwrap();
        assert_eq!(k0.depth, 0x5157_0006);
        w.desc[0x12] = 9;
        assert_eq!(w.key(), Some(k0));
        w.desc[0x1F] = 0x2D;
        w.desc[0x12] = 5;
        // Last slots of each table are in, one past them is out.
        for (at, last, past) in [(0x10usize, 511u16, 512u16), (0x12, 269, 270)] {
            let was = [w.desc[at], w.desc[at + 1]];
            w.desc[at..at + 2].copy_from_slice(&last.to_le_bytes());
            assert!(w.key().is_some(), "{at:#x} {last}");
            w.desc[at..at + 2].copy_from_slice(&past.to_le_bytes());
            assert!(w.key().is_none(), "{at:#x} {past}");
            w.desc[at..at + 2].copy_from_slice(&was);
        }
        w.desc[0x14] = 77;
        assert!(w.key().is_some());
        w.desc[0x14] = 78;
        assert!(w.key().is_none());
        w.desc[0x14] = 1;
        assert!(w.key().is_none(), "an empty slot");
        w.desc[0x14] = 7;
        // A vertex layout of its own goes to the title, unless the program says it is not hashed.
        w.desc[8..16].copy_from_slice(&1u64.to_le_bytes());
        assert!(w.key().is_some(), "no shader record");
        w.program[1] = w.shader.as_ptr() as u64;
        assert!(w.key().is_none());
        w.shader[0x56] = 0x10;
        assert_eq!(w.key(), Some(k));
    }

    fn lookups(state: &State, w: &World, cache: &mut Cache, at_once: u8, answer: usize, calls: &Cell<u32>) -> usize {
        // SAFETY: the test's memory.
        unsafe {
            look_up(state, &w.tables(), cache, w.desc(), at_once, || {
                calls.set(calls.get() + 1);
                answer
            })
        }
    }

    #[test]
    fn a_kept_object_is_given_until_the_epoch_moves() {
        let state = State::new();
        let mut w = World::new();
        let mut cache = Cache::new();
        let calls = Cell::new(0);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7000, &calls), 0x7000);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x9999, &calls), 0x7000, "kept");
        assert_eq!(calls.get(), 1);
        // Asked to compile at once: the title's every time.
        assert_eq!(lookups(&state, &w, &mut cache, 1, 0x9999, &calls), 0x9999);
        assert_eq!(calls.get(), 2);
        // Another descriptor: the title's.
        w.desc[0x16] ^= 1;
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x8000, &calls), 0x8000);
        w.desc[0x16] ^= 1;
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x9999, &calls), 0x7000);
        // A teardown: the title's again, then that one kept.
        state.next_epoch();
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7100, &calls), 0x7100);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x9999, &calls), 0x7100);
        // A null object is not kept.
        state.next_epoch();
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0, &calls), 0);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7200, &calls), 0x7200);
        // The main table seen gone: the title's, and the epoch moves on.
        let before = state.epoch.load(Ordering::Relaxed);
        w.main[1] = 0;
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x9999, &calls), 0x9999);
        assert_eq!(state.epoch.load(Ordering::Relaxed), before + 1);
        w.main[1] = 0x1000;
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7300, &calls), 0x7300, "not the one kept before");
    }

    #[test]
    fn nothing_is_kept_when_the_epoch_or_the_descriptor_moves_during_the_lookup() {
        let state = State::new();
        let w = World::new();
        let mut cache = Cache::new();
        // SAFETY: the test's memory.
        let got = unsafe {
            look_up(&state, &w.tables(), &mut *cache, w.desc(), 0, || {
                state.next_epoch();
                0x7000
            })
        };
        assert_eq!(got, 0x7000);
        let calls = Cell::new(0);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7100, &calls), 0x7100);
        assert_eq!(calls.get(), 1);
        let mut w = World::new();
        let desc = w.desc.as_mut_ptr() as usize;
        let mut cache = Cache::new();
        // SAFETY: as above; the descriptor changed by the lookup, as another thread could.
        let got = unsafe {
            look_up(&state, &w.tables(), &mut *cache, desc, 0, || {
                ((desc + 0x17) as *mut u8).write(0x55);
                0x7000
            })
        };
        assert_eq!(got, 0x7000);
        w.desc[0x17] = 3;
        let calls = Cell::new(0);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7400, &calls), 0x7400);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn verify_gives_the_title_s_and_counts_what_differs() {
        let state = State::new();
        state.verify.store(true, Ordering::Relaxed);
        let w = World::new();
        let mut cache = Cache::new();
        let calls = Cell::new(0);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7000, &calls), 0x7000);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7000, &calls), 0x7000);
        assert_eq!(lookups(&state, &w, &mut cache, 0, 0x7001, &calls), 0x7001);
        assert_eq!(calls.get(), 3);
        assert_eq!((state.checked.load(Ordering::Relaxed), state.differed.load(Ordering::Relaxed)), (2, 1));
    }

    #[test]
    fn many_keys_are_kept_two_a_set() {
        let mut cache = Cache::new();
        let keys: Vec<Key> = (0..1000u64).map(|n| Key { program: n, tail: n * 7, ..Key::default() }).collect();
        for (n, k) in keys.iter().enumerate() {
            cache.keep(k, 1, 0x1000 + n);
        }
        let mut found = 0;
        for (n, k) in keys.iter().enumerate() {
            if let Some(o) = cache.find(k, 1) {
                assert_eq!(o, 0x1000 + n);
                found += 1;
            }
            assert_eq!(cache.find(k, 2), None, "another epoch");
        }
        assert!(found > 0 && found <= 2 * SETS);
        // The last two of a set stay.
        let last = keys.last().unwrap();
        assert_eq!(cache.find(last, 1), Some(0x1000 + 999));
    }

    #[test]
    fn the_counts_are_written_every_period_from_the_first_lookup() {
        let state = State::new();
        assert!(!state.report_due(5), "the first lookup only sets the clock going");
        let every = REPORT_EVERY.as_millis() as u64;
        assert!(!state.report_due(5 + every - 1));
        assert!(state.report_due(5 + every));
        assert!(!state.report_due(5 + every + 1));
        assert!(state.report_due(5 + 3 * every), "late: once, then a period on");
        assert!(!state.report_due(5 + 3 * every + every - 1));
    }

    #[test]
    fn verify_counts_what_was_kept() {
        let state = State::new();
        state.verify.store(true, Ordering::Relaxed);
        let w = World::new();
        let mut cache = Cache::new();
        let calls = Cell::new(0);
        lookups(&state, &w, &mut cache, 0, 0x7000, &calls);
        lookups(&state, &w, &mut cache, 0, 0x7000, &calls);
        assert_eq!(state.counts(), format!("kept=1 checked=1 differed=0 ({SWITCH}=verify)"));
    }

    #[test]
    fn the_words_read() {
        for (value, want) in [("1", Some(Mode::On)), ("ON", Some(Mode::On)), ("verify", Some(Mode::Verify)), ("0", None), ("off", None)] {
            // The words `mode` takes, through the same reader.
            let words = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];
            let w = clancy_core::switch::word_in(SWITCH, Some(std::ffi::OsStr::new(value)), &words).unwrap();
            let got = if w.eq_ignore_ascii_case("verify") {
                Some(Mode::Verify)
            } else if ["1", "on", "true", "yes"].iter().any(|on| on.eq_ignore_ascii_case(w)) {
                Some(Mode::On)
            } else {
                None
            };
            assert_eq!(got, want, "{value}");
        }
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_lookup_and_the_tables_are_the_build_s() {
        let base = crate::title_exe::mapped();
        // SAFETY: bytes of the copy.
        unsafe {
            assert!(super::super::holds(base, LOOKUP_AT, &LOOKUP_READS));
            assert!(super::super::holds(base, TEARDOWN_AT, &TEARDOWN_ENTRY));
        }
        // The lookup reads the tables named here, RIP-relative.
        // SAFETY: the copy's code.
        let code = unsafe { std::slice::from_raw_parts((base + LOOKUP_AT) as *const u8, 0x7E4) };
        let read: Vec<usize> = iced_x86::Decoder::with_ip(64, code, (base + LOOKUP_AT) as u64, 0)
            .into_iter()
            .filter(|i| i.is_ip_rel_memory_operand())
            .map(|i| i.ip_rel_memory_address() as usize - base)
            .collect();
        for (want, why) in [
            (DEPTH_DEFAULT, "the default depth slot"),
            (BLEND.0 - 0x10, "the blend states (read at +0x10)"),
            (RASTER.0 - 0x10, "the raster states"),
            (DEPTH.0 - 0x10, "the depth states"),
            (MAIN_SIZE, "the main table's size"),
            (MAIN_AT, "the main table"),
        ] {
            assert!(read.contains(&want), "{why} {want:#x}");
        }
        // Only these functions address the main table's size and place:
        // the lookup, the merge of the new objects, the teardown, the
        // tables' first setting and their freeing when the process ends.
        let by = super::super::image::addressing(base, MAIN_SIZE, MAIN_AT + 8);
        assert_eq!(by, [LOOKUP_AT, 0xC9_E5E0, 0x247_09C0, 0x247_2290, TEARDOWN_AT]);
        // The teardown has one caller, and the freeing is only handed to the
        // process's end (its address taken once, in the first setting).
        let mut calls = Vec::new();
        super::super::image::each(base, |start, i| {
            let t = i.near_branch_target() as usize;
            let taken = i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == 0x247_2290;
            if t == TEARDOWN_AT || t == 0x247_2290 || taken {
                calls.push((start, i.ip() as usize));
            }
        });
        assert_eq!(calls, [(0x247_09C0, 0x247_0C68), (0x248_B570, 0x248_B697)]);
        // The state tables' sizes, from the loops that free them.
        for (at, from, table) in [(0x247_5AC0, 0x400u64, BLEND), (0x247_5B00, 0x21C, DEPTH), (0x247_5B40, 0x9C, RASTER)] {
            // SAFETY: the copy's code.
            let code = unsafe { std::slice::from_raw_parts((base + at) as *const u8, 0x30) };
            let first = iced_x86::Decoder::with_ip(64, code, (base + at) as u64, 0).into_iter().nth(3).unwrap();
            assert_eq!(first.immediate(1).wrapping_neg(), from, "{at:#x}");
            assert_eq!(from as usize / 2, table.1, "{at:#x}");
        }
    }
}
