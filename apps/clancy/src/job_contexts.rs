//! The batch contexts of the title's frame jobs (build 1.0.2.1).
//!
//! Each batch of a parallel loop of the title's frame task graph takes one
//! context (0x9660 bytes) from a pool made once at boot; when none is free
//! the title stops (`int3` at title+0x8F67E7) and the game ends. The title's
//! config gives the pool three contexts: on the console the job workers
//! always have their cores; on a PC whose processor is busy (six cores,
//! something else running, Wine) the three run out.
//!
//! - `CLANCY_JOB_CONTEXTS`: the pool's size. Unset: [`DEFAULT`] (16, 0.6
//!   MiB made once). `0` or an off word: the title's. A number: that many,
//!   never fewer than the title's and at most [`MOST`]. Only the pool
//!   maker's call of the title's size lookup (title+0x5ADA160) is moved: the
//!   lookup serves every pool of the title and no other pool changes.
//! - `CLANCY_JOB_CONTEXT_WAIT`: on unless an off word. A batch that still
//!   finds every context taken waits for one, for at most 5 s, where the
//!   title would stop (`clancy_loader::wait_for_job_contexts`).
//!
//! Both are on by default: the stop is in players' crash reports, the pool
//! costs 0.6 MiB once, and the wait only acts where the game would end.

use std::sync::atomic::{AtomicUsize, Ordering};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SIZE_SWITCH: &str = "CLANCY_JOB_CONTEXTS";
const WAIT_SWITCH: &str = "CLANCY_JOB_CONTEXT_WAIT";

/// The pool maker's call of the size lookup: `call 0x50CEF40`, with the
/// pool's name in `r8d` (`mov r8d, 2B868553h` before it).
const MAKER_CALL: usize = 0x5AD_A160;
const MAKER_CALL_BYTES: [u8; 5] = [0xE8, 0xDB, 0x4D, 0x5F, 0xFF];
const POOL_NAME_LOAD: usize = 0x5AD_A14D;
const POOL_NAME_LOAD_BYTES: [u8; 6] = [0x41, 0xB8, 0x53, 0x85, 0x86, 0x2B];
const POOL_NAME: u32 = 0x2B86_8553;
/// The size lookup `(table, buckets, name, default) -> count`: `test edx,
/// edx; je; mov r10d, edx`.
const LOOKUP: usize = 0x50C_EF40;
const LOOKUP_ENTRY: [u8; 7] = [0x85, 0xD2, 0x74, 0x2A, 0x41, 0x89, 0xD2];
/// The maker's context size (`mov r8d, 9660h`) and its store of the pool
/// in the global the take reads (`mov [rip+d], rdi`).
const CONTEXT_SIZE_LOAD: usize = 0x5AD_A194;
const CONTEXT_SIZE_LOAD_BYTES: [u8; 6] = [0x41, 0xB8, 0x60, 0x96, 0x00, 0x00];
const POOL_STORE: usize = 0x5AD_A1AC;
const POOL_STORE_BYTES: [u8; 7] = [0x48, 0x89, 0x3D, 0x85, 0x0B, 0xED, 0x03];
const CONTEXT_BYTES: u64 = 0x9660;

/// The pool's size when [`SIZE_SWITCH`] is unset.
const DEFAULT: u32 = 16;
/// The most contexts: 4,096 (150 MiB). The title's own limits are far
/// above: a 17-bit index (0x1FFFE is "none free") and the pool's size in
/// 32 bits (`count * 0x9660`).
const MOST: u32 = 4096;

/// The title's lookup, and the size asked for (0: the title's).
static LOOKUP_AT: AtomicUsize = AtomicUsize::new(0);
static ASKED: AtomicUsize = AtomicUsize::new(0);

/// What [`SIZE_SWITCH`] asks for: `Ok(None)` for the title's own,
/// `Ok(Some(n))` for `n` contexts (at most [`MOST`]), `Err` for a value
/// that is neither (then the title's own).
fn asked(value: Option<&str>) -> Result<Option<u32>, String> {
    let Some(v) = value.map(str::trim) else {
        return Ok(Some(DEFAULT));
    };
    if ["", "0", "off", "false", "no"].iter().any(|o| o.eq_ignore_ascii_case(v)) {
        return Ok(None);
    }
    match v.parse::<u32>() {
        Ok(n) => Ok(Some(n.min(MOST))),
        Err(_) => Err(format!("{SIZE_SWITCH}={v} is not a count of contexts (1 to {MOST}) nor 0")),
    }
}

/// The pool's size for the title's `count` and `asked` (0: the title's):
/// never fewer than the title's.
fn contexts(count: u32, asked: u32) -> u32 {
    if asked == 0 { count } else { asked.max(count) }
}

fn mib(count: u32) -> f64 {
    (u64::from(count) * CONTEXT_BYTES) as f64 / f64::from(1u32 << 20)
}

/// In place of the pool maker's call of the size lookup: the title's
/// answer, then the size asked for.
extern "system" fn pool_size(table: usize, buckets: u32, name: u32, default: u32) -> u32 {
    // SAFETY: the title's lookup (its entry compared at install), with its own arguments.
    let lookup: extern "system" fn(usize, u32, u32, u32) -> u32 = unsafe { std::mem::transmute(LOOKUP_AT.load(Ordering::Acquire)) };
    let count = lookup(table, buckets, name, default);
    if name != POOL_NAME {
        return count;
    }
    let made = contexts(count, ASKED.load(Ordering::Relaxed) as u32);
    tracing::info!(
        "job contexts: the game's frame jobs have {made} batch contexts ({:.1} MiB; the game's config gives {count}) ({SIZE_SWITCH})",
        mib(made)
    );
    made
}

/// The pool's size and the wait the switches ask for, in the image at
/// `base`. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let size = match asked(std::env::var(SIZE_SWITCH).ok().as_deref()) {
        Ok(size) => size,
        Err(e) => {
            tracing::warn!("job contexts: {e}; the game's own count");
            None
        }
    };
    let wait = !matches!(clancy_core::switch::word(WAIT_SWITCH, &["0", "off", "false", "no", "1", "on", "true", "yes"]),
        Some(w) if ["0", "off", "false", "no"].iter().any(|o| o.eq_ignore_ascii_case(w)));
    if blake3_hex != RETAIL_BUILD {
        if size.is_some() || wait {
            tracing::info!("job contexts: none for this build ({SIZE_SWITCH}, {WAIT_SWITCH})");
        }
        return;
    }
    if let Some(n) = size {
        place_size(base, n);
    } else {
        tracing::info!("job contexts: the game's own count of batch contexts ({SIZE_SWITCH}=0)");
    }
    if !wait {
        tracing::info!("job contexts: a batch that finds no context free ends the game, as the title has it ({WAIT_SWITCH}=0)");
        return;
    }
    match clancy_loader::wait_for_job_contexts(blake3_hex, base) {
        Ok(()) => tracing::info!("job contexts: a batch that finds no context free waits up to 5 s for one ({WAIT_SWITCH})"),
        Err(e) => tracing::warn!("job contexts: no wait for a free context: {e}"),
    }
}

/// Moves the pool maker's call of the size lookup to [`pool_size`], with
/// `n` contexts asked for.
fn place_size(base: usize, n: u32) {
    for (at, bytes) in [
        (POOL_NAME_LOAD, &POOL_NAME_LOAD_BYTES[..]),
        (LOOKUP, &LOOKUP_ENTRY[..]),
        (CONTEXT_SIZE_LOAD, &CONTEXT_SIZE_LOAD_BYTES[..]),
        (POOL_STORE, &POOL_STORE_BYTES[..]),
    ] {
        // SAFETY: code of the retail image (its hash), mapped at `base`; read only.
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) };
        if found != bytes {
            tracing::warn!("job contexts: the code at title+{at:#x} is {found:02x?}, not the code read; the game's own count");
            return;
        }
    }
    LOOKUP_AT.store(base + LOOKUP, Ordering::Release);
    ASKED.store(n as usize, Ordering::Relaxed);
    // SAFETY: a direct call of the retail image (`call_site` compares its bytes) to the
    // lookup, whose signature the hook has and which the hook calls; no title code runs yet.
    if let Err(e) = unsafe { clancy_loader::call_site(base + MAKER_CALL, &MAKER_CALL_BYTES, pool_size as *const () as usize) } {
        tracing::warn!("job contexts: the call at title+{MAKER_CALL:#x} not changed: {e}; the game's own count");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_asked_for_is_read() {
        assert_eq!(asked(None), Ok(Some(DEFAULT)));
        for off in ["", " 0 ", "off", "NO", "false"] {
            assert_eq!(asked(Some(off)), Ok(None), "{off:?}");
        }
        assert_eq!(asked(Some("12")), Ok(Some(12)));
        assert_eq!(asked(Some(" 64 ")), Ok(Some(64)));
        assert_eq!(asked(Some("100000")), Ok(Some(MOST)));
        assert!(asked(Some("on")).is_err());
        assert!(asked(Some("-3")).is_err());
        assert!(asked(Some("2.5")).is_err());
    }

    #[test]
    fn the_pool_never_gets_fewer_than_the_titles() {
        assert_eq!(contexts(3, 16), 16);
        assert_eq!(contexts(3, 0), 3);
        assert_eq!(contexts(3, 1), 3);
        assert_eq!(contexts(40, 16), 40);
        // The title's limits: the pool's bytes in 32 bits, the index in 17.
        assert!(u64::from(MOST) * CONTEXT_BYTES <= u64::from(u32::MAX));
        assert!(MOST < 0x1_FFFE);
        assert!((mib(DEFAULT) - 0.587).abs() < 0.001, "{}", mib(DEFAULT));
    }

    #[test]
    fn the_makers_call_reaches_the_lookup() {
        let rel = i32::from_le_bytes(MAKER_CALL_BYTES[1..].try_into().unwrap()) as isize;
        assert_eq!((MAKER_CALL + 5).wrapping_add_signed(rel), LOOKUP);
        assert_eq!(u32::from_le_bytes(POOL_NAME_LOAD_BYTES[2..].try_into().unwrap()), POOL_NAME);
        assert_eq!(u32::from_le_bytes(CONTEXT_SIZE_LOAD_BYTES[2..].try_into().unwrap()) as u64, CONTEXT_BYTES);
        // The maker keeps the pool where the take reads it.
        let rel = i32::from_le_bytes(POOL_STORE_BYTES[3..].try_into().unwrap()) as isize;
        assert_eq!((POOL_STORE + 7).wrapping_add_signed(rel), 0x99A_AD38);
    }

    extern "system" fn three(_: usize, _: u32, _: u32, _: u32) -> u32 {
        3
    }

    #[test]
    fn only_the_job_pool_is_resized() {
        LOOKUP_AT.store(three as *const () as usize, Ordering::Release);
        ASKED.store(16, Ordering::Relaxed);
        assert_eq!(pool_size(0, 8, POOL_NAME, 1), 16);
        assert_eq!(pool_size(0, 8, 0xA9B2_B476, 1), 3);
        ASKED.store(0, Ordering::Relaxed);
        assert_eq!(pool_size(0, 8, POOL_NAME, 1), 3);
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds() {
        let base = crate::title_exe::mapped();
        // SAFETY: bytes of the copy.
        let at = |rva: usize, len: usize| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
        assert_eq!(at(MAKER_CALL, 5), MAKER_CALL_BYTES);
        assert_eq!(at(POOL_NAME_LOAD, 6), POOL_NAME_LOAD_BYTES);
        assert_eq!(at(LOOKUP, 7), LOOKUP_ENTRY);
        assert_eq!(at(CONTEXT_SIZE_LOAD, 6), CONTEXT_SIZE_LOAD_BYTES);
        assert_eq!(at(POOL_STORE, 7), POOL_STORE_BYTES);
        // The take's reload and its stop, as the loader checks them.
        assert!(clancy_loader::wait_for_job_contexts(RETAIL_BUILD, base).is_ok());
        // The title's lookup itself, on a table of ours: the pool's entry, a
        // `-1` entry (the default), and no entry.
        #[repr(C)]
        struct Node {
            name: u32,
            value: u32,
            next: *const Node,
        }
        // SAFETY: the copy's lookup, a leaf that reads only the table it is given.
        let lookup: extern "system" fn(usize, u32, u32, u32) -> u32 = unsafe { std::mem::transmute(base + LOOKUP) };
        let none = Node { name: 7, value: u32::MAX, next: std::ptr::null() };
        let pool = Node { name: POOL_NAME, value: 3, next: &none };
        let table = [&pool as *const Node, std::ptr::null()];
        // POOL_NAME % 2 == 1: the pool's bucket is the second.
        let table = [table[1], table[0]];
        assert_eq!(lookup(table.as_ptr() as usize, 2, POOL_NAME, 1), 3);
        assert_eq!(lookup(table.as_ptr() as usize, 2, 7, 1), 1);
        assert_eq!(lookup(table.as_ptr() as usize, 2, 9, 5), 5);
        assert_eq!(lookup(table.as_ptr() as usize, 0, POOL_NAME, 4), 4);
    }
}
