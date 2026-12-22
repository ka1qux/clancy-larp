//! Stops of the title's own (`int3`) that it can go on from, let by one at
//! a time for a player who asks: `CLANCY_SKIP_TITLE_STOPS` names them by
//! their offset in the image, with commas between (`0x1dac734`). Unset,
//! nothing is placed. Build 1.0.2.1 only.
//!
//! Only stops read in the title's code are taken, each with what follows
//! it; an address that is not in [`STOPS`] is refused. A stop is a check
//! that failed: past it the title runs without what it checked for, so
//! parts of the game may be missing or wrong, and it may stop at another
//! place. It mends nothing: a switch for a test, then unset.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_SKIP_TITLE_STOPS";

/// `0x1DAC680` loads two named items of the title's data if they are there
/// and not loaded: the first may fail; when the second does (`test al, al;
/// jne +1`) the title stops at `0x1DAC734`, and behind the stop lies only
/// the function's own return. Its caller (`0x5B97B20`) answers "done" either
/// way.
const ITEM_STOP: usize = 0x1DA_C734;
/// `call 0x1D77D90`, the second item's load, and the check behind it up to
/// the return.
const ITEM_LOAD: usize = 0x1DA_C72B;
const ITEM_LOAD_BYTES: [u8; 5] = [0xE8, 0x60, 0xB6, 0xFC, 0xFF];
const ITEM_CHECK: [u8; 10] = [0x84, 0xC0, 0x75, 0x01, 0xCC, 0x48, 0x83, 0xC4, 0x28, 0xC3];

/// The stops there are.
const STOPS: [usize; 1] = [ITEM_STOP];

/// The load as the title has it, and the times it failed.
static LOAD: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicU32 = AtomicU32::new(0);

/// The stops `value` names, and what in it names none.
fn named(value: &str) -> (Vec<usize>, Vec<&str>) {
    let (mut stops, mut others) = (Vec::new(), Vec::new());
    for word in value.split(',').map(str::trim).filter(|w| !w.is_empty() && *w != "0") {
        let hex = word.trim_start_matches("+").trim_start_matches("0x").trim_start_matches("0X");
        match usize::from_str_radix(hex, 16) {
            Ok(at) if STOPS.contains(&at) => {
                if !stops.contains(&at) {
                    stops.push(at);
                }
            }
            _ => others.push(word),
        }
    }
    (stops, others)
}

/// In place of the second item's load, `(items, name) -> whether loaded`:
/// the answer is read by the check in front of the stop and by nothing else.
extern "system" fn load_or_go_on(items: usize, name: usize) -> u64 {
    // SAFETY: the function the title's call named, with its two arguments.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(LOAD.load(Ordering::Acquire)) };
    let loaded = original(items, name);
    if loaded & 0xFF != 0 {
        return loaded;
    }
    if FAILED.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!("title stops: an item of the game's data did not load; the game goes on past its stop at title+{ITEM_STOP:#x} without it, and parts of the game may be missing or wrong ({SWITCH}; unset it after the test)");
    }
    1
}

/// Lets the stops `CLANCY_SKIP_TITLE_STOPS` names by in the image at
/// `base`. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Ok(value) = std::env::var(SWITCH) else { return };
    let (stops, others) = named(&value);
    for word in others {
        tracing::warn!("title stops: {SWITCH}: {word} is none of the stops the game can go on from ({STOPS:#x?})");
    }
    if stops.is_empty() {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::warn!("title stops: none for this build ({SWITCH})");
        return;
    }
    // SAFETY: code of the retail image (its hash), mapped at `base`; read only.
    let check = unsafe { std::slice::from_raw_parts((base + ITEM_LOAD + 5) as *const u8, ITEM_CHECK.len()) };
    if check != ITEM_CHECK {
        tracing::warn!("title stops: the code before title+{ITEM_STOP:#x} is {check:02x?}, not the code read; nothing placed");
        return;
    }
    let displacement = i32::from_le_bytes([ITEM_LOAD_BYTES[1], ITEM_LOAD_BYTES[2], ITEM_LOAD_BYTES[3], ITEM_LOAD_BYTES[4]]);
    LOAD.store((base + ITEM_LOAD + 5).wrapping_add_signed(displacement as isize), Ordering::Release);
    // SAFETY: a direct call of the retail image (`call_site` compares its bytes) to a function
    // of the hook's signature, which the hook calls; no title code runs yet.
    match unsafe { clancy_loader::call_site(base + ITEM_LOAD, &ITEM_LOAD_BYTES, load_or_go_on as *const () as usize) } {
        Ok(()) => tracing::info!("title stops: the game goes on past title+{ITEM_STOP:#x} ({SWITCH})"),
        Err(e) => tracing::warn!("title stops: the call at title+{ITEM_LOAD:#x} not changed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_stops_in_the_table_are_taken() {
        assert_eq!(named("0x1dac734"), (vec![ITEM_STOP], vec![]));
        assert_eq!(named(" +0x1DAC734 , 0x1dac734"), (vec![ITEM_STOP], vec![]));
        assert_eq!(named("0x23cf683,1dac734"), (vec![ITEM_STOP], vec!["0x23cf683"]));
        assert_eq!(named("on"), (vec![], vec!["on"]));
        assert_eq!(named("0"), (vec![], vec![]));
        assert_eq!(named(""), (vec![], vec![]));
    }

    #[test]
    fn the_stop_is_the_int3_behind_the_loads_check() {
        assert_eq!(ITEM_LOAD + 5 + 4, ITEM_STOP);
        assert_eq!(ITEM_CHECK[4], 0xCC);
        // The jump over it lands on the function's end.
        assert_eq!(ITEM_LOAD + 5 + 4 + ITEM_CHECK[3] as usize, ITEM_STOP + 1);
    }

    extern "system" fn as_named(_: usize, name: usize) -> u64 {
        name as u64
    }

    #[test]
    fn a_load_that_failed_reads_as_done_and_one_that_did_not_is_as_it_was() {
        LOAD.store(as_named as *const () as usize, Ordering::Release);
        assert_eq!(load_or_go_on(0, 1), 1);
        assert_eq!(load_or_go_on(0, 0xAB), 0xAB);
        // Only the low byte is the answer.
        assert_eq!(load_or_go_on(0, 0x1200), 1);
        assert_eq!(FAILED.load(Ordering::Relaxed), 1);
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds() {
        let base = crate::title_exe::mapped();
        // SAFETY: bytes of the copy.
        let at = |rva: usize, len: usize| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
        assert_eq!(at(ITEM_LOAD, 5), ITEM_LOAD_BYTES);
        assert_eq!(at(ITEM_LOAD + 5, ITEM_CHECK.len()), ITEM_CHECK);
    }
}
