//! The title's pool of 48-byte graphics records (`clancy_game::hooks::RecordPool`).
//!
//! With no record left, the title's taker writes the new record at address
//! 0 and the game stops (title+0x4F3FC13, a store to 0x10). Its result is
//! made after it has given its lock back, so a look at the pool before the
//! call (`heap_events::record_rebuilt`) can find a record that another
//! thread then takes: only the null the taker hands out says which thread
//! has none. There, a call to code of ours puts the title's own "no record"
//! index out and points the record's writes at a scratch line of the thread
//! (`CLANCY_POOL48_SCRATCH=0` leaves the title's code alone). The set then
//! draws with the record the title keeps for sets with none, until it is
//! rebuilt.
//!
//! The pool itself is made larger: right after the title has laid out its
//! frame heaps at boot (the records last in the first graphics arena), and
//! before it makes the pool from that size, the records' size is raised
//! when the arena is one whose free tail was verified and the larger pool
//! fits in it. The arena's size is the title's: the records take some of
//! its unused tail. `CLANCY_POOL48` names the count, from the title's
//! 20,000 to 40,000, the most a frame's list of records let go of holds
//! (`0` keeps the title's).

use std::cell::UnsafeCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use clancy_game::hooks::RecordPool;

const SWITCH: &str = "CLANCY_POOL48";
const SCRATCH_SWITCH: &str = "CLANCY_POOL48_SCRATCH";

/// The records [`SWITCH`]'s `value` asks for, between the title's `stock`
/// and `most`, and what is to be said of a value not taken as it is.
pub(crate) fn records(value: Option<&str>, stock: usize, most: usize) -> (usize, Option<String>) {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return (most, None);
    };
    match v.parse::<usize>() {
        Ok(0) => (stock, None),
        Ok(n) if n > most => (
            most,
            Some(format!("{SWITCH}={n} is more than a frame's list of records let go of holds; {most} it is")),
        ),
        Ok(n) if n < stock => (stock, Some(format!("{SWITCH}={n} is below the title's {stock}; {stock} it is"))),
        Ok(n) => (n, None),
        Err(_) => (most, Some(format!("{SWITCH}={v} is not a count of records; {most} it is"))),
    }
}

/// The pool as the growth after the layout reads it, with its count.
static POOL: OnceLock<(RecordPool, usize)> = OnceLock::new();

/// Whether the title's code at `base` is as `r` reads it: the call that
/// lays out the frame heaps, and the taker from the bytes replaced through
/// its first store of a record.
///
/// # Safety
/// `base + r.laid_out.rva` and `base + r.taken.rva` are readable for their
/// bytes.
pub(crate) unsafe fn as_read(base: usize, r: &RecordPool) -> Result<(), String> {
    for (what, at, bytes) in [
        ("the frame heaps' layout", r.laid_out.rva, &r.laid_out.bytes[..]),
        ("the record taker", r.taken.rva, r.taken_tail),
    ] {
        // SAFETY: by the contract.
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) };
        if found != bytes {
            return Err(format!("{what} at title+{at:#x} is {found:02x?}, expected {bytes:02x?}"));
        }
    }
    Ok(())
}

/// Puts the scratch for a taker with no record, then the growth after the
/// frame heaps' layout, in the image at `base` whose original BLAKE3 is
/// `blake3_hex`, if it is a build we have them for and its code is as read.
/// The scratch goes first: without the growth the title's size stays,
/// guarded. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(r) = clancy_game::hooks::hooks(blake3_hex).and_then(|h| h.heap_events).map(|e| e.record_pool) else {
        tracing::debug!("graphics records: no record pool for this build; the title's, unguarded");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`; a read of its code.
    if let Err(e) = unsafe { as_read(base, &r) } {
        tracing::warn!("graphics records: the pool is left as the title has it: {e}");
        return;
    }
    if std::env::var_os(SCRATCH_SWITCH).is_some() && !clancy_core::switch::on(SCRATCH_SWITCH) {
        tracing::info!("graphics records: a taker with no record writes at address 0, as the title does ({SCRATCH_SWITCH}=0)");
    } else {
        let stub = taken_stub(base + r.none, r.taken.entry, full as *const () as usize);
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, its bytes compared above, and no title code runs yet. The
        // two instructions are whole and no branch enters between them. rsi
        // and rdi are live there, and of the volatile registers only eax
        // (put back on the null path); pushfq/popfq keep the flags on both
        // paths, and no instruction after reads them before `add rsp, 28h`
        // sets them. rsp is 16-aligned at the site: the stub's call, pushfq
        // and the shadow space take 8 + 8 + 32 bytes, so `full` is entered
        // with rsp % 16 == 8.
        if let Err(e) = unsafe { clancy_loader::call_stub(base + r.taken.rva, r.taken.entry, &stub) } {
            tracing::warn!("graphics records: no scratch for a taker with no record ({e}); the title's pool size kept");
            return;
        }
    }
    let (count, note) = records(std::env::var(SWITCH).ok().as_deref(), r.stock, r.most);
    if let Some(note) = note {
        tracing::warn!("graphics records: {note}");
    }
    if count == r.stock {
        tracing::info!("graphics records: the title's pool of {} records ({SWITCH})", r.stock);
        return;
    }
    if POOL.set((r, count)).is_err() {
        return;
    }
    // SAFETY: the call compared above, to the layout, which returns to it,
    // before any title code runs; the cookie is this image's base.
    if let Err(e) = unsafe { clancy_loader::call_after(base + r.laid_out.rva, &r.laid_out.bytes, laid_out, base) } {
        tracing::warn!("graphics records: the title's pool size kept ({e})");
    }
}

/// The records' bytes for a pool of `count` records, when the layout left
/// `bytes` of them at `records`, last in the arena of `size` bytes at
/// `region`: only for an arena whose tail was verified, the title's own
/// size, and a larger pool that ends inside the arena.
pub(crate) fn grown_bytes(r: &RecordPool, count: usize, records: usize, bytes: u32, region: usize, size: usize) -> Option<u32> {
    if !r.seen.contains(&size) || region == 0 || records < region || bytes as usize != r.stock.checked_mul(r.record)? {
        return None;
    }
    let wanted = count.checked_mul(r.record)?;
    if wanted <= bytes as usize || records.checked_add(wanted)? > region.checked_add(size)? {
        return None;
    }
    u32::try_from(wanted).ok()
}

/// After the frame heaps' layout, before the pool is made from its size.
fn laid_out(_: usize, base: usize) {
    let Some(&(r, count)) = POOL.get() else { return };
    // SAFETY: `install` gave this image's base. The layout has just written
    // these aligned globals on this thread, and the maker reads them next.
    unsafe {
        let read = |rva| ((base + rva) as *const usize).read_volatile();
        let size = (base + r.bytes) as *mut u32;
        let old = size.read_volatile();
        let region_size = read(r.region_size);
        match grown_bytes(&r, count, read(r.records), old, read(r.region), region_size) {
            Some(new) => {
                size.write_volatile(new);
                tracing::info!(
                    "graphics records: the pool made {count} records, from the title's {} ({} KiB more of the first graphics arena's unused tail)",
                    r.stock,
                    (new - old) >> 10
                );
            }
            None => tracing::warn!(
                "graphics records: the title's pool size kept: the layout is not one verified ({old} bytes of records, an arena of {region_size} bytes)"
            ),
        }
    }
}

/// A thread's scratch record. The title's TLS may be only 16-aligned under
/// Wine: a whole cache line is taken inside the buffer, so the buffer asks
/// for no alignment.
struct Scratch(UnsafeCell<[u8; 128]>);

impl Scratch {
    fn aligned(&self) -> *mut u8 {
        let base = self.0.get().cast::<u8>();
        let offset = base.addr().wrapping_neg() & 63;
        // SAFETY: offset <= 63, so offset + 64 <= 127 < 128: the whole line
        // is this buffer's.
        unsafe { base.add(offset) }
    }
}

thread_local! {
    static SCRATCH: Scratch = const { Scratch(UnsafeCell::new([0; 128])) };
}

static REFUSED: AtomicU64 = AtomicU64::new(0);

/// The records written to scratch so far (takers that found none).
pub(crate) fn refused() -> u64 {
    REFUSED.load(Ordering::Relaxed)
}

extern "system" fn full() -> *mut u8 {
    if REFUSED.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!(
            "graphics records: the pool was empty at a taker; its set draws with the title's empty record until it is rebuilt (said once; the minute's line counts them)"
        );
    }
    SCRATCH.with(Scratch::aligned)
}

/// The code called in place of `mov [rsi], eax; mov rax, rdi` (`publish`).
/// With a record (rdi not 0) it does what they did. With none, the record's
/// writes go to the thread's scratch (`overflow` returns it) and the index
/// put out is the title's own "no record" one (at `none`), never the
/// scratch's. The flags are as the caller left them on both paths.
pub(crate) fn taken_stub(none: usize, publish: &[u8], overflow: usize) -> Vec<u8> {
    let mut code = vec![0x9C, 0x48, 0x85, 0xFF, 0x75, 0]; // pushfq; test rdi, rdi; jnz popfq
    code.extend([0x48, 0x83, 0xEC, 0x20, 0x48, 0xB8]); // sub rsp, 20h (the shadow space); mov rax, overflow
    code.extend(overflow.to_le_bytes());
    code.extend([0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x20]); // call rax; add rsp, 20h
    code.extend([0x48, 0x89, 0xC7, 0x48, 0xB9]); // mov rdi, rax; mov rcx, none
    code.extend(none.to_le_bytes());
    code.extend([0x8B, 0x01]); // mov eax, [rcx]
    code[5] = u8::try_from(code.len() - 6).expect("the null path fits a rel8");
    code.push(0x9D); // popfq
    code.extend(publish); // mov [rsi], eax; mov rax, rdi
    code.push(0xC3); // ret
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    fn pool() -> RecordPool {
        clancy_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
            .and_then(|h| h.heap_events)
            .expect("1.0.2.1 heap events")
            .record_pool
    }

    #[test]
    fn the_switch_names_a_count_between_the_titles_and_the_most() {
        let r = pool();
        let read = |value: Option<&str>| records(value, r.stock, r.most);
        for value in [None, Some(""), Some("  ")] {
            assert_eq!(read(value), (40_000, None), "{value:?}");
        }
        assert_eq!(read(Some("0")), (20_000, None));
        assert_eq!(read(Some("30000")), (30_000, None));
        assert_eq!(read(Some(" 40000 ")), (40_000, None));
        for (value, count) in [("80000", 40_000), ("1", 20_000), ("lots", 40_000), ("-3", 40_000)] {
            let (n, note) = read(Some(value));
            assert_eq!(n, count, "{value}");
            assert!(note.is_some(), "{value}");
        }
        let r30 = read(Some("30000")).0;
        assert_eq!(grown_bytes(&r, r30, 0x50FD_0000, 960_000, 0x4EBD_0000, 49_283_072), Some(1_440_000));
    }

    #[test]
    fn an_arena_not_verified_keeps_the_titles_size() {
        let r = pool();
        let grow = |size| grown_bytes(&r, r.most, 0x50FD_0000, 960_000, 0x4EBD_0000, size);
        assert_eq!(grow(49_283_072), Some(1_920_000));
        assert_eq!(grow(49_283_073), None);
        assert_eq!(grow(0), None);
    }

    #[test]
    fn only_a_whole_pool_inside_the_arena_grows() {
        let r = pool();
        let region = 0x4EBD_0000;
        let exact = 49_283_072;
        let records = region + exact - 1_920_000;
        let grow = |bytes, size| grown_bytes(&r, r.most, records, bytes, region, size);
        assert_eq!(grow(960_000, exact), Some(1_920_000));
        assert_eq!(grown_bytes(&r, r.most, records + 1, 960_000, region, exact), None, "past the arena's end");
        for bytes in [0, 959_999, 960_048, 1_920_000] {
            assert_eq!(grow(bytes, exact), None, "{bytes} bytes: not the title's size");
        }
        assert_eq!(grown_bytes(&r, r.most, usize::MAX - exact + 1, 960_000, usize::MAX - exact + 1, exact), None);
        assert_eq!(grown_bytes(&r, r.most, region - 1, 960_000, region, exact), None, "before the arena");
        assert_eq!(grown_bytes(&r, r.most, usize::MAX - 8, 960_000, region, exact), None);
        assert_eq!(grown_bytes(&r, r.most, records, 960_000, 0, exact), None);
        assert_eq!(grown_bytes(&r, r.stock, records, 960_000, region, exact), None, "no larger");
    }

    #[test]
    fn only_the_code_as_read_is_replaced() {
        let r = pool();
        let laid = 0x10;
        let taken = 0x40;
        let t = RecordPool {
            laid_out: clancy_game::hooks::CallSite { rva: laid, ..r.laid_out },
            taken: clancy_game::hooks::Function { rva: taken, ..r.taken },
            store: taken + (r.store - r.taken.rva),
            ..r
        };
        let mut image = vec![0xCCu8; 0x80];
        image[laid..laid + 5].copy_from_slice(&r.laid_out.bytes);
        image[taken..taken + r.taken_tail.len()].copy_from_slice(r.taken_tail);
        // SAFETY: both sites lie in `image`.
        let check = |image: &[u8]| unsafe { as_read(image.as_ptr() as usize, &t) };
        assert_eq!(check(&image), Ok(()));
        for i in (laid..laid + 5).chain(taken..taken + r.taken_tail.len()) {
            let mut changed = image.clone();
            changed[i] ^= 1;
            assert!(check(&changed).is_err(), "byte {i:#x}");
        }
        // Already replaced (a call and no-ops): not replaced again.
        let mut replaced = image.clone();
        replaced[taken..taken + 5].copy_from_slice(&[0xE8, 1, 2, 3, 4]);
        assert!(check(&replaced).is_err());
    }

    #[test]
    fn scratch_holds_a_whole_cache_line_at_every_base() {
        assert_eq!(align_of::<Scratch>(), 1);
        assert_eq!(size_of::<Scratch>(), 128);
        let mut bytes = [0u8; 128 + 63];
        for offset in 0..64 {
            let base = bytes[offset..].as_mut_ptr();
            // SAFETY: a Scratch may lie at any byte (checked above); all 128
            // bytes are initialized and borrowed only here.
            let scratch = unsafe { &*base.cast::<Scratch>() };
            let ptr = scratch.aligned().addr();
            assert_eq!(ptr % 64, 0);
            assert!(base.addr() <= ptr && ptr + 64 <= base.addr() + 128);
        }
    }

    static NONE: u32 = 77;
    type Allocate = unsafe extern "system" fn(&mut u32, *mut u8, u32) -> *mut u8;

    /// The taker after its lock is given back, modelled: the caller's index
    /// pointer, the record and the index in rsi, rdi and eax, then the two
    /// instructions the stub replaces, with the stub put over them.
    fn with_taker(test: impl FnOnce(Allocate)) {
        let r = pool();
        let mut code = vec![0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xD7, 0x44, 0x89, 0xC0];
        let site = code.len();
        code.extend(r.taken.entry);
        // rdi and rax name the same record after the call.
        code.extend([0x48, 0x39, 0xF8, 0x74, 0x02, 0x31, 0xC0]); // cmp rax, rdi; je +2; xor eax, eax
        code.extend([0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xC3]);
        let stub = taken_stub(&raw const NONE as usize, r.taken.entry, full as *const () as usize);
        // SAFETY: the page is the test's, runs only the code above, and is
        // freed after every worker is joined.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), code.len(), MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            let mut old = 0;
            assert_ne!(VirtualProtect(page, code.len(), PAGE_EXECUTE_READ, &mut old), 0);
            assert_ne!(FlushInstructionCache(GetCurrentProcess(), page, code.len()), 0);
            clancy_loader::call_stub(page as usize + site, r.taken.entry, &stub).unwrap();
            test(std::mem::transmute::<*mut std::ffi::c_void, Allocate>(page));
            assert_ne!(VirtualFree(page, 0, MEM_RELEASE), 0);
        }
    }

    #[test]
    fn the_stub_keeps_the_flags_on_both_paths() {
        const STATUS: u64 = 0x8D5; // CF | PF | AF | ZF | SF | OF
        type Probe = unsafe extern "system" fn(*mut u32, *mut u8, u32, u64) -> u64;
        let r = pool();
        let mut code = vec![
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, // push rsi, rdi; the shadow space
            0x48, 0x89, 0xCE, // mov rsi, rcx
            0x48, 0x89, 0xD7, // mov rdi, rdx
            0x44, 0x89, 0xC0, // mov eax, r8d
            0x9C, 0x41, 0x5A, // pushfq; pop r10
            0x49, 0x81, 0xE2, 0x2A, 0xF7, 0xFF, 0xFF, // and r10, ~0x8D5
            0x49, 0x81, 0xE1, 0xD5, 0x08, 0x00, 0x00, // and r9, 0x8D5
            0x4D, 0x09, 0xCA, // or r10, r9
            0x41, 0x52, 0x9D, // push r10; popfq
        ];
        let site = code.len();
        code.extend(r.taken.entry);
        code.extend([
            0x9C, 0x41, 0x5A, // pushfq; pop r10 (right after the stub)
            0x48, 0x39, 0xF8, // cmp rax, rdi
            0x74, 0x09, // je ok
            0x48, 0xC7, 0xC0, 0xFF, 0xFF, 0xFF, 0xFF, // mov rax, -1
            0xEB, 0x03, // jmp done
            0x4C, 0x89, 0xD0, // ok: mov rax, r10
            0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xC3, // done
        ]);
        let overflow = code.len();
        // mov rax, rsp; and eax, 0Fh; mov [rcx+4], eax; ret
        code.extend([0x48, 0x89, 0xE0, 0x83, 0xE0, 0x0F, 0x89, 0x41, 0x04, 0xC3]);
        // SAFETY: the page is the test's through both calls; rcx still names
        // the two words when the probe writes the second; the record's
        // address is compared, never read.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), code.len(), MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            let mut old = 0;
            assert_ne!(VirtualProtect(page, code.len(), PAGE_EXECUTE_READ, &mut old), 0);
            assert_ne!(FlushInstructionCache(GetCurrentProcess(), page, code.len()), 0);
            let stub = taken_stub(&raw const NONE as usize, r.taken.entry, page.add(overflow).addr());
            assert_eq!(stub.len(), 48);
            assert_eq!(&stub[6..10], &[0x48, 0x83, 0xEC, 0x20]);
            assert_eq!(&stub[22..26], &[0x48, 0x83, 0xC4, 0x20]);
            clancy_loader::call_stub(page as usize + site, r.taken.entry, &stub).unwrap();
            let run: Probe = std::mem::transmute(page);
            let mut record = [0u8; 48];
            for pattern in [0x000u64, STATUS, 0x001 | 0x080, 0x040 | 0x800] {
                let mut index = [0u32; 2];
                let got = run(index.as_mut_ptr(), record.as_mut_ptr(), 42, pattern);
                assert_ne!(got, u64::MAX, "a record: rax is not rdi");
                assert_eq!(got & STATUS, pattern, "a record: the flags");
                assert_eq!(index, [42, 0]);
                let mut index = [0u32; 2];
                let got = run(index.as_mut_ptr(), std::ptr::null_mut(), 42, pattern);
                assert_ne!(got, u64::MAX, "none: rax is not rdi");
                assert_eq!(got & STATUS, pattern, "none: the flags");
                assert_eq!(index[0], NONE);
                assert_eq!(index[1], 8, "rsp % 16 at the overflow's entry");
            }
            assert_ne!(VirtualFree(page, 0, MEM_RELEASE), 0);
        }
    }

    #[test]
    fn one_thread_gets_the_last_record_and_the_others_write_their_own_scratch() {
        const WORKERS: usize = 6;
        const WAIT: Duration = Duration::from_secs(5);
        let last = Mutex::new(Some([0u8; 48]));
        let (send, results) = mpsc::channel();
        with_taker(|run| {
            std::thread::scope(|scope| {
                let mut gates = Vec::new();
                for pattern in 1..=WORKERS as u8 {
                    let (gate, wait) = mpsc::channel();
                    gates.push(gate);
                    let send = send.clone();
                    let last = &last;
                    scope.spawn(move || {
                        wait.recv_timeout(WAIT).unwrap();
                        let mut record = last.lock().unwrap().take();
                        let ptr = record.as_mut().map_or(std::ptr::null_mut(), |r| r.as_mut_ptr());
                        let mut index = 0;
                        // SAFETY: the page lives through this scope.
                        let dst = unsafe { run(&mut index, ptr, 39_999) };
                        if ptr.is_null() {
                            assert_eq!(index, NONE);
                            assert_eq!(dst, SCRATCH.with(Scratch::aligned));
                            assert_eq!(dst.addr() % 64, 0);
                        } else {
                            assert_eq!((dst, index), (ptr, 39_999));
                        }
                        // SAFETY: this thread's own record or scratch, checked above.
                        unsafe {
                            dst.write_bytes(pattern, 48);
                            assert_eq!(dst.add(0x10).read(), pattern);
                        }
                        send.send((index, dst.addr())).unwrap();
                        drop(send);
                        wait.recv_timeout(WAIT).unwrap(); // every scratch alive till all are counted
                    });
                }
                drop(send);
                for gate in &gates {
                    gate.send(()).unwrap();
                }
                let mut winners = 0;
                let mut addresses = std::collections::HashSet::new();
                for _ in 0..WORKERS {
                    let (index, address) = results.recv_timeout(WAIT).unwrap();
                    winners += usize::from(index == 39_999);
                    assert!(addresses.insert(address));
                }
                assert_eq!(winners, 1);
                for gate in gates {
                    gate.send(()).unwrap();
                }
            })
        });
    }
}
