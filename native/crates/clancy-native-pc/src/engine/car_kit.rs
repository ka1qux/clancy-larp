//! A car asks for a kit of parts that the game does not have, build 1.0.2.1 only (`CLANCY_CAR_KIT`, on unless `0` or `off`).
//!
//! The title looks the kit up by its name in the list of all of them, and the search has no end but the kit: in a sorted list it halves what is left, and goes
//! on turning once nothing is (title+0x32e857f); in one that is not, it walks on behind the last (title+0x32e8532). Who asks is a part of the title's own
//! frame, so that the picture stands still until the title's own watch ends it 30 s later (title+0x23cf683). A car that a mod brings, or that is saved with
//! such a car's parts, asks for a kit that is not there.
//!
//! Here the list is searched first, as the title does and with an end. A kit that is not found gets the answer the title gives where it has no room for one
//! more: none, which all five who ask look for. The car goes without those parts.
//!
//! (Origin: native/NOTICE.md.)
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

const SWITCH: &str = "CLANCY_CAR_KIT";

/// `(where the answer goes, the kit's name, its parts, more) -> where the answer went`: how it begins, in whole instructions.
const LOAD: (usize, [u8; 8]) = (0x32E_8450, [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28]);
/// In the search: `mov rcx, [the list]`, `mov rdx, [what its entries are counted from]` twice, and the two comparisons that nothing but the kit ends.
const CODE: [(usize, &[u8]); 5] = [
    (0x32E_84F4, &[0x48, 0x8B, 0x0D, 0x25, 0xAA, 0x63, 0x07]),
    (0x32E_850D, &[0x48, 0x8B, 0x15, 0xAC, 0xB9, 0x89, 0x07]),
    (0x32E_8555, &[0x48, 0x8B, 0x15, 0x64, 0xB9, 0x89, 0x07]),
    (0x32E_8541, &[0x49, 0x83, 0xC0, 0x04, 0x41, 0x39, 0x41, 0x20, 0x75, 0xE7]),
    (0x32E_85A7, &[0x8B, 0x7F, 0x20, 0x39, 0xC7, 0x75, 0xD1]),
];
const LIST: usize = 0xA92_2F20;
const FROM: usize = 0xAB8_3EC0;
const fn reads(n: usize) -> usize {
    let (at, b) = CODE[n];
    at + 7 + i32::from_le_bytes([b[3], b[4], b[5], b[6]]) as usize
}
const _: () = assert!(reads(0) == LIST && reads(1) == FROM && reads(2) == FROM);

/// In the list: how many, where their entries are (u32 each, from [`FROM`] on; 0: none), and two marks that say together that they are in order.
const COUNT: usize = 0x14;
const ENTRIES: usize = 0x18;
const IN_ORDER: [usize; 2] = [0x20, 0x21];
/// In a kit: its name.
const NAME: usize = 0x20;

static BASE: AtomicUsize = AtomicUsize::new(0);
static LOAD_AT: AtomicUsize = AtomicUsize::new(0);
static MISSING: AtomicU64 = AtomicU64::new(0);

/// Whether the title's own search finds the kit `name`.
///
/// # Safety
/// `list` is nothing or a list as the title has them, with its entries counted from `from`.
unsafe fn has(list: usize, from: usize, name: u32) -> bool {
    if list == 0 {
        return false;
    }
    // SAFETY: by contract; no more entries than there are.
    unsafe {
        let count = ((list + COUNT) as *const u32).read() as usize;
        let entries = ((list + ENTRIES) as *const *const u32).read();
        if entries.is_null() {
            return false;
        }
        let entries = std::slice::from_raw_parts(entries, count);
        let name_of = |&entry: &u32| if entry == 0 { None } else { Some(((from + entry as usize + NAME) as *const u32).read()) };
        if IN_ORDER.iter().all(|&mark| ((list + mark) as *const u8).read() == 1) {
            // (Halved where the title does, so that what it would miss is not taken for there.)
            let (mut from, mut to) = (0, entries.len());
            while from < to {
                let middle = (from + to - 1) / 2;
                match name_of(&entries[middle]).cmp(&Some(name)) {
                    std::cmp::Ordering::Equal => return true,
                    std::cmp::Ordering::Less => from = middle + 1,
                    std::cmp::Ordering::Greater => to = middle,
                }
            }
            false
        } else {
            entries.iter().any(|entry| name_of(entry) == Some(name))
        }
    }
}

extern "system" fn load(answer: *mut u32, name: u32, parts: usize, more: u32) -> *mut u32 {
    let base = BASE.load(Acquire);
    // SAFETY: two pointers of the program's own and what the title reads behind them next; `answer` is its own place for the answer; its function.
    unsafe {
        if !has(((base + LIST) as *const usize).read(), ((base + FROM) as *const usize).read(), name) {
            let times = MISSING.fetch_add(1, Relaxed) + 1;
            if times.is_power_of_two() {
                tracing::warn!("car kit: a car asks for a kit of parts that is not there ({name:#010x}) and goes without; {times} so far ({SWITCH})");
            }
            answer.write(0);
            return answer;
        }
        std::mem::transmute::<usize, extern "system" fn(*mut u32, u32, usize, u32) -> *mut u32>(LOAD_AT.load(Acquire))(answer, name, parts, more)
    }
}

/// Puts it in place in the image at `base`, if it is the build above. Called before the title runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) || ONCE.set(()).is_err() {
        return;
    }
    if !super::stays_on(SWITCH) {
        return tracing::info!("car kit: left as the game has it ({SWITCH})");
    }
    // SAFETY: the retail image mapped at `base`.
    if !CODE.iter().all(|&(at, code)| unsafe { std::slice::from_raw_parts((base + at) as *const u8, code.len()) } == code) {
        return tracing::warn!("car kit: the game's code is not the one read; left as it is ({SWITCH})");
    }
    BASE.store(base, Release);
    // SAFETY: whole instructions that read nothing beside themselves, compared there; `load` has the function's signature; nothing of the title runs yet.
    match unsafe { clancy_native_loader::detour(base + LOAD.0, &LOAD.1, &[], load as *const () as usize, &LOAD_AT) } {
        Ok(()) => tracing::info!("car kit: a kit that is not there is not looked for without end ({SWITCH})"),
        Err(e) => tracing::warn!("car kit: left as it is ({SWITCH}): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kits of these names, 40h bytes each, and a list of them.
    struct Kits {
        list: [u64; 5],
        _entries: Vec<u32>,
        kits: Vec<u32>,
    }

    fn kits(names: &[u32], in_order: bool) -> Kits {
        let mut kits = vec![0u32; 16 * (names.len() + 1)];
        for (i, &name) in names.iter().enumerate() {
            kits[16 * (i + 1) + NAME / 4] = name;
        }
        let entries: Vec<u32> = (1..=names.len() as u32).map(|i| i * 0x40).collect();
        let marks = if in_order { 0x0101 } else { 0x0001 };
        Kits { list: [0, 0, (names.len() as u64) << 32, entries.as_ptr() as u64, marks], _entries: entries, kits }
    }

    #[test]
    fn a_kit_is_looked_for_as_far_as_the_list_goes() {
        let find = |k: &Kits, name: u32| unsafe { has(k.list.as_ptr() as usize, k.kits.as_ptr() as usize, name) };
        for in_order in [true, false] {
            let all = kits(&[0x10, 0x20, 0x30, 0xC2D3_0274], in_order);
            assert!([0x10, 0x20, 0x30, 0xC2D3_0274].into_iter().all(|name| find(&all, name)));
            assert!([0, 0x25, 0x31, u32::MAX].into_iter().all(|name| !find(&all, name)));
            assert!(!find(&kits(&[], in_order), 0x10));
        }
        // One that is said to be in order and is not: what the title's halving does not meet is not there for it.
        let mixed = kits(&[0x30, 0x20, 0x10], true);
        assert!(find(&mixed, 0x20) && !find(&mixed, 0x30));
        assert!(unsafe { !has(0, 0, 0x10) }, "no list at all");
    }

    /// The title's own function, from the player's copy, with a list of this test's: a kit that is there gets a place of its own, and for one that is not the
    /// title is not asked. (Without ours the second has no end.) With `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn a_car_goes_without_a_kit_that_is_not_there() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        install(crate::title::BUILD, base);
        for in_order in [true, false] {
            let all = kits(&[0x10, 0x20, 0x30], in_order);
            // One place for a kit, 16 bytes, which has no memory: the title marks it as taken and then answers none.
            let mut place = [0u64; 2];
            // SAFETY: the program's own data, of which nothing runs: the list, what it counts from, and the places for kits that are loaded, with their count.
            let ask = |name: u32, place: &mut [u64; 2]| unsafe {
                *place = [0, 0];
                ((base + LIST) as *mut usize).write(all.list.as_ptr() as usize);
                ((base + FROM) as *mut usize).write(all.kits.as_ptr() as usize);
                ((base + 0xA4A_03C4) as *mut u32).write(1);
                ((base + 0xA4A_03C8) as *mut usize).write(place.as_mut_ptr() as usize);
                let mut answer = 7u32;
                let load: extern "system" fn(*mut u32, u32, usize, u32) -> usize = std::mem::transmute(base + LOAD.0);
                load(&mut answer, name, 0, 0);
                (answer, place.as_ptr().add(1).read_volatile())
            };
            assert_eq!(ask(0x20, &mut place), (0, 1), "the title's own way");
            assert_eq!(ask(0x25, &mut place), (0, 0), "not asked");
        }
        assert_eq!(MISSING.load(Relaxed), 2);
    }
}
