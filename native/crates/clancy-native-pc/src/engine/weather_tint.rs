//! How strong the title's own white balance of the hour and the weather is: what turns hot days yellow.
//!
//! The title keeps numbers for how a place, an hour and a weather look, and lays "looks" over them: lists of a few of those numbers, each with a
//! strength. The yellow of a hot day is one of these, [`TINT`]: the white balance, always there at full strength, whose numbers the title changes with
//! the hour and the weather. The player may have it weaker where it is warm ([`set`]): the yellow goes down in even steps with its strength, and
//! brightness stays. Under thick cloud the title makes the picture a little cool with it instead; that, and all others, stay.
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

/// Puts a look on the list of this frame: what it is, how strong, and where in the order.
const LAY: usize = 0x052a_9890;
const ENTRY: [u8; 12] = [0x56, 0x57, 0x48, 0x83, 0xEC, 0x38, 0xC5, 0xF8, 0x29, 0x74, 0x24, 0x20];
/// The title's table of all looks, by number: where it is, and how many (16 bits).
const TABLE: usize = 0x0ab4_6948;
const IN_TABLE: usize = 0x0ab4_6950;
/// The white balance of the hour and the weather, and the number of it that says how warm.
const TINT: u32 = 0xf5d4_8d9d;
const WARMTH: u32 = 0x433;
/// The temperature that changes nothing, in kelvin: below it is warm.
const NEUTRAL: f32 = 6500.0;
/// So many numbers it sets: others need not be looked up.
const IN_TINT: u32 = 4;
/// The title's own, in percent.
const ALL: u32 = 100;

/// How strong the player wants it, in percent.
static STRENGTH: AtomicU32 = AtomicU32::new(ALL);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);

/// A line of the title's table.
#[repr(C)]
struct Named {
    number: u32,
    look: *const u8,
}

/// One number a look sets: which, and between what.
#[repr(C)]
#[derive(Clone, Copy)]
struct Sets {
    kind: u32,
    value: f32,
    other: f32,
}

/// The row "Weather tint": percent of the title's own.
pub(crate) fn set(percent: u32) {
    let percent = percent.min(ALL);
    if STRENGTH.swap(percent, Relaxed) != percent {
        tracing::info!("the engine: the weather's white balance, where it is warm, has {percent} % of its strength");
    }
}

/// The title's number for a look; nought: it is not in the table.
fn number_of(table: &[Named], look: *const u8) -> u32 {
    table.iter().find(|n| n.look == look).map_or(0, |n| n.number)
}

/// The strength a look gets that the title lays with `strength`. `warmth`: of the white balance, in kelvin; none: another look.
fn given(warmth: Option<f32>, strength: f32, percent: u32) -> f32 {
    if warmth.is_some_and(|kelvin| kelvin < NEUTRAL) { strength * percent as f32 / ALL as f32 } else { strength }
}

/// How warm the look is, if it is the white balance.
///
/// # Safety
/// `look` is one of the title's, which it is about to read itself.
unsafe fn warmth(look: *const u8) -> Option<f32> {
    // SAFETY: by contract; the table is what the title found the look in.
    unsafe {
        if look.add(4).cast::<u32>().read() != IN_TINT {
            return None;
        }
        let base = BASE.load(Relaxed);
        let (table, named) = (((base + TABLE) as *const *const Named).read(), ((base + IN_TABLE) as *const u16).read());
        if table.is_null() || number_of(std::slice::from_raw_parts(table, named.into()), look) != TINT {
            return None;
        }
        let sets = look.add(8).cast::<*const Sets>().read();
        if sets.is_null() {
            return None;
        }
        std::slice::from_raw_parts(sets, IN_TINT as usize).iter().find(|s| s.kind == WARMTH).map(|s| s.value)
    }
}

extern "system" fn lay(look: *const u8, mut strength: f32, order: i32) {
    let percent = STRENGTH.load(Relaxed);
    if percent != ALL && !look.is_null() {
        // SAFETY: the title reads the look right after this itself.
        strength = given(unsafe { warmth(look) }, strength, percent);
    }
    // SAFETY: the title's function, with what it was given.
    unsafe {
        let original: extern "system" fn(*const u8, f32, i32) = std::mem::transmute(ORIGINAL.load(Relaxed));
        original(look, strength, order)
    }
}

/// Where something has changed the place before us, it stays as it is.
///
/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet.
pub(super) unsafe fn install(base: usize) {
    BASE.store(base, Relaxed);
    // SAFETY: by contract; the bytes are whole instructions, and are compared.
    if let Err(e) = unsafe { clancy_native_loader::detour(base + LAY, &ENTRY, &[], lay as extern "system" fn(*const u8, f32, i32) as usize, &ORIGINAL) } {
        tracing::warn!("the engine: the weather's white balance stays as it is: +{LAY:#x}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_warm_white_balance_gets_weaker() {
        assert_eq!([100, 75, 50, 0].map(|p| given(Some(4600.0), 1.0, p)), [1.0, 0.75, 0.5, 0.0]);
        assert_eq!(given(Some(6830.0), 1.0, 0), 1.0, "thick cloud: cool");
        assert_eq!(given(None, 0.8, 0), 0.8, "another look");
        assert_eq!(given(Some(f32::NAN), 1.0, 0), 1.0);
    }

    #[test]
    fn a_look_is_named_by_the_titles_table() {
        let looks = [0u8; 3];
        let at = |n: usize| &raw const looks[n];
        let table = [Named { number: 0x11, look: at(0) }, Named { number: 0x22, look: at(1) }];
        assert_eq!((number_of(&table, at(1)), number_of(&table, at(2))), (0x22, 0));
        assert_eq!((size_of::<Named>(), size_of::<Sets>()), (16, 12));
    }
}
