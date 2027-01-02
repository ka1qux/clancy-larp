//! What a structure of instances is built from is written at once, a row of the API's for each instance.
//!
//! For each instance the engine calls two functions, writes sixteen words one by one into room of its own and reads them back by the half, which waits for
//! the words to arrive. There may be thousands of instances in a frame, and the thread that does it is one the frame waits for. [`write`] stands in the
//! place of that loop and writes the same bytes.
//!
//! `CLANCY_NATIVE_RAY_ROWS=0`: the engine's own loop. (origin: NOTICE.md)
use std::arch::x86_64::{_mm_loadu_ps, _mm_movehl_ps, _mm_movelh_ps, _mm_set_epi64x, _mm_storeu_ps, _mm_storeu_si128, _mm_unpackhi_ps, _mm_unpacklo_ps};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const SWITCH: &str = "CLANCY_NATIVE_RAY_ROWS";

/// An instance as the engine has it: four columns of four floats, its number and mask, a word of three parts (the hit group's place in 24 bits, the
/// structures it goes into in 35, the engine's flags in 5), and the address of what it is one of.
#[repr(C)]
#[derive(Clone, Copy)]
struct Source {
    columns: [[f32; 4]; 4],
    number: u32,
    _unused: u32,
    word: u64,
    address: u64,
    _rest: u64,
}

/// What the engine asks for: which instances, how many (in 26 bits), and for which structures (in 35).
#[repr(C)]
struct Request {
    sources: *const Source,
    _to: u64,
    count: u32,
    _flags: u32,
    structures: u64,
}

const _: () = assert!(size_of::<Source>() == 0x60 && std::mem::offset_of!(Source, word) == 0x48 && std::mem::offset_of!(Source, address) == 0x50);
const _: () = assert!(std::mem::offset_of!(Request, count) == 0x10 && std::mem::offset_of!(Request, structures) == 0x18);

const COUNT: u32 = (1 << 26) - 1;
const PLACE: u32 = (1 << 24) - 1;
const STRUCTURES: u64 = (1 << 35) - 1;

/// The API's flags for each value of the engine's five bits, where they stand in their word. ([`install`] asks the function that knows them.)
static FLAGS: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];

/// The engine's loop: a description (`D3D12_RAYTRACING_INSTANCE_DESC`) of every instance that goes into the structure asked for, one behind the other. How
/// many there are.
///
/// # Safety
/// The engine's request, its instances, and room for a description of each.
unsafe extern "system" fn write(request: *const Request, to: *mut f32) -> u32 {
    // SAFETY: the caller's; nothing of it is promised to be aligned.
    unsafe {
        let Request { sources, count, structures, .. } = request.read_unaligned();
        let mut written = 0;
        for i in 0..(count & COUNT) as usize {
            let source = sources.add(i);
            let word = (&raw const (*source).word).read_unaligned();
            if word >> 24 & structures & STRUCTURES == 0 {
                continue;
            }
            // Bits are moved here and never computed with: what is no number comes out as it went in.
            let from: *const f32 = (&raw const (*source).columns).cast();
            let [x, y, z, w] = [0, 4, 8, 12].map(|n| _mm_loadu_ps(from.add(n)));
            let (xy, zw) = (_mm_unpacklo_ps(x, y), _mm_unpacklo_ps(z, w));
            let last = _mm_movelh_ps(_mm_unpackhi_ps(x, y), _mm_unpackhi_ps(z, w));
            let number = (&raw const (*source).number).read_unaligned();
            let address = (&raw const (*source).address).read_unaligned();
            let place = word as u32 & PLACE | FLAGS[(word >> 59) as usize].load(Relaxed);
            let row = to.add(16 * written as usize);
            _mm_storeu_ps(row, _mm_movelh_ps(xy, zw));
            _mm_storeu_ps(row.add(4), _mm_movehl_ps(zw, xy));
            _mm_storeu_ps(row.add(8), last);
            _mm_storeu_si128(row.add(12).cast(), _mm_set_epi64x(address as i64, (u64::from(place) << 32 | u64::from(number)) as i64));
            written += 1;
        }
        written
    }
}

/// The engine's loop (the request in `rsi`, where the descriptions go in `r12`, how many in `ebx` behind it), how long it is, and what comes behind it, which
/// reads none of the other registers the loop uses. Ours was compared with the code of this blake3.
const LOOP: usize = 0x7_5802;
const LONG: usize = 179;
const BEHIND: usize = 0x7_58DB;
const IS: &str = "95361b58c064670286e4a9d98007add4001f6c81231f89487a7f7adb6b681150";
/// Bytes of the loop that ours is called from, whole instructions; the rest of it never runs then. Nobody jumps to one of them but the loop's own end.
const OVER: usize = 23;
/// Where the call is in them, before it is aimed.
const CALL: usize = 6;
const AIMLESS: [u8; 5] = [0xE8, 0, 0, 0, 0];

/// Puts [`write`] in place of the engine's loop. `flags`: what the engine's own flags of an instance are for the API. Other code there stays as it is.
///
/// # Safety
/// The program is mapped at `base` and does not run yet.
pub(crate) unsafe fn install(base: usize, flags: extern "system" fn(u32) -> u64) {
    if !super::stays_on(SWITCH) {
        return;
    }
    // SAFETY: the caller's.
    match unsafe { over_the_loop(base, flags) } {
        Ok(()) => tracing::info!("the engine: what structures of instances are built from is written at once ({SWITCH})"),
        Err(why) => tracing::warn!("the engine goes on writing its lists of instances by itself: {why}"),
    }
}

unsafe fn over_the_loop(base: usize, flags: extern "system" fn(u32) -> u64) -> Result<(), String> {
    let at = base + LOOP;
    // SAFETY: the caller's.
    let old = unsafe { std::slice::from_raw_parts(at as *const u8, LONG) };
    let is = blake3::hash(old).to_hex();
    if is.as_str() != IS {
        return Err(format!("other code at +{LOOP:#x} ({is})"));
    }
    let old: [u8; OVER] = std::array::from_fn(|i| old[i]);
    for (of, to) in FLAGS.iter().enumerate() {
        to.store((flags(of as u32) as u32) << 24, Relaxed);
    }
    let mut new = [0xCC; OVER];
    // mov rcx, rsi; mov rdx, r12; call ours; mov ebx, eax; jmp behind the loop
    new[..CALL].copy_from_slice(&[0x48, 0x89, 0xF1, 0x4C, 0x89, 0xE2]);
    new[CALL..CALL + 5].copy_from_slice(&AIMLESS);
    new[CALL + 5..CALL + 8].copy_from_slice(&[0x89, 0xC3, 0xE9]);
    new[CALL + 8..CALL + 12].copy_from_slice(&((BEHIND - LOOP - CALL - 12) as u32).to_le_bytes());
    // SAFETY: code that was just compared and that nothing runs yet.
    unsafe {
        clancy_native_loader::patch(at, &old, &new).map_err(|e| format!("the loop: {e}"))?;
        clancy_native_loader::call_site(at + CALL, &AIMLESS, write as *const () as usize).map_err(|e| {
            let back = clancy_native_loader::patch(at, &new, &old);
            format!("the call: {e}{}", if back.is_err() { ", and its bytes are not back" } else { "" })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::title_code::player_copy;
    use super::super::title_exe::laid_out;
    use super::*;

    /// A function of the program's that does nothing else than the loop's flags, and room for one of the test's (padding between two functions).
    const KNOWS_FLAGS: usize = 0x55A_CEB0;

    /// Numbers that look like chance and are the same every time.
    fn chance(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn put(at: usize, bytes: &[u8]) {
        // SAFETY: the callers': a program laid out for the test, of which nothing runs meanwhile.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
    }

    type Loop = unsafe extern "system" fn(*const Request, *mut f32) -> u32;

    /// The loop of the program at `base` as a function: what the engine's own has around it is a frame, the request in `rsi`, where the rows go in `r12`,
    /// and how many instances there are in `eax` (it is read again only behind the first one that is written). It begins in the program's headers, which
    /// nothing reads any more, and ends behind the loop.
    fn callable(base: usize) -> Loop {
        const BEGIN: usize = 0x200;
        // push rbx, rbp, rsi, rdi, r12 to r15; sub rsp, 0xC8; mov rsi, rcx; mov r12, rdx; mov eax, [rsi + 16]; jmp the loop
        let mut before = vec![0x53, 0x55, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x81, 0xEC, 0xC8, 0, 0, 0];
        before.extend([0x48, 0x89, 0xCE, 0x49, 0x89, 0xD4, 0x8B, 0x46, 0x10, 0xE9]);
        before.extend(((LOOP - BEGIN - before.len() - 4) as u32).to_le_bytes());
        put(base + BEGIN, &before);
        // mov eax, ebx; vzeroupper; and back
        put(base + BEHIND, &[0x89, 0xD8, 0xC5, 0xF8, 0x77, 0x48, 0x81, 0xC4, 0xC8, 0, 0, 0, 0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x5F, 0x5E, 0x5D, 0x5B, 0xC3]);
        // SAFETY: the function just written, which keeps the registers it has to.
        unsafe { std::mem::transmute(base + BEGIN) }
    }

    /// Any answer there is, a different one for each of the 32.
    extern "system" fn flags(of: u32) -> u64 {
        u64::from(of.wrapping_mul(0x35) & 0xff)
    }

    /// The program with the test's flags, as the renderer has its own in there.
    fn program(file: &[u8]) -> usize {
        let base = laid_out(file);
        // jmp [rip], and to where
        put(base + KNOWS_FLAGS, &[&[0xFF, 0x25, 0, 0, 0, 0][..], &(flags as *const () as usize).to_le_bytes()].concat());
        base
    }

    /// Instances of any bits, `share` of a hundred of them for the structure `1`.
    fn instances(count: usize, share: u64, seed: &mut u64) -> Vec<Source> {
        let one = |_| {
            let columns = std::array::from_fn(|_| std::array::from_fn(|_| f32::from_bits(chance(seed) as u32)));
            let goes = if chance(seed) % 100 < share { 1 } else { chance(seed) << 1 & STRUCTURES };
            Source {
                columns,
                number: chance(seed) as u32,
                _unused: chance(seed) as u32,
                word: chance(seed) & u64::from(PLACE) | goes << 24 | chance(seed) << 59,
                address: chance(seed),
                _rest: chance(seed),
            }
        };
        (0..count).map(one).collect()
    }

    fn request(of: &[Source], structures: u64) -> Request {
        // (More bits than the count's stand in its word.)
        Request { sources: of.as_ptr(), _to: 0, count: 0x1400_0000 | of.len() as u32, _flags: 0, structures }
    }

    /// The engine's own loop writes the same bytes as ours, which is called through what was put in its place (needs the game's program).
    #[test]
    fn our_rows_are_those_of_the_engines_loop() {
        let Some(file) = player_copy() else { return };
        let (engines, with_ours) = (program(&file), program(&file));
        // SAFETY: a program laid out for the test, of which nothing runs.
        unsafe { over_the_loop(with_ours, flags) }.unwrap();
        // (The rest of the loop does not run any more.)
        put(with_ours + LOOP + OVER, &[0xCC; LONG - OVER]);
        let [engines, ours] = [engines, with_ours].map(callable);
        let mut seed = 0x9E37_79B9_7F4A_7C15;
        let mut rows = 0;
        for turn in 0..300 {
            let count = chance(&mut seed) as usize % 70 + 1;
            let of = instances(count, 40, &mut seed);
            // One, all, the last of the 35, the first behind them, none.
            let structures = [1, u64::MAX, 1 << 34, 1 << 35, 0][turn % 5];
            let asked = request(&of, structures);
            let run = |whole: Loop| {
                // (Nothing promises that they are aligned for vectors; what lies behind the last row is not touched.)
                let mut to = vec![0xA5A5_A5A5u32; 16 * of.len() + 17];
                // SAFETY: a request of the test's with room for all its rows.
                let count = unsafe { whole(&asked, to[1..].as_mut_ptr().cast()) };
                assert!(to[1 + 16 * count as usize..].iter().all(|&w| w == 0xA5A5_A5A5));
                (count, to)
            };
            let (theirs, ours) = (run(engines), run(ours));
            assert!(theirs == ours, "{turn}");
            rows += theirs.0;
        }
        assert!(rows > 3000, "{rows}");
    }

    #[test]
    fn other_code_in_the_loops_place_stays_as_it_is() {
        let Some(file) = player_copy() else { return };
        let base = laid_out(&file);
        let at = base + LOOP;
        // SAFETY (the two): a program laid out for the test, of which nothing runs.
        let now = || unsafe { std::slice::from_raw_parts(at as *const u8, LONG) }.to_vec();
        for changed in [0, OVER - 1, OVER, LONG - 1] {
            let was = now();
            put(at + changed, &[was[changed] ^ 1]);
            let other = now();
            assert!(unsafe { over_the_loop(base, flags) }.is_err());
            assert_eq!(now(), other);
            put(at, &was);
        }
    }

    /// The time of the engine's loop (its flags come from a function of ours already, as in the game) and of ours.
    #[test]
    #[ignore = "a measurement, on the game's program"]
    fn how_long_both_take() {
        let Some(file) = player_copy() else { return };
        let (engines, with_ours) = (program(&file), program(&file));
        // SAFETY: as above.
        unsafe { over_the_loop(with_ours, flags) }.unwrap();
        let loops = [engines, with_ours].map(callable);
        let mut seed = 0x9E37_79B9_7F4A_7C15;
        for (count, share) in [(1140, 100), (1600, 70), (6000, 20)] {
            let of = instances(count, share, &mut seed);
            let asked = request(&of, 1);
            let mut to = vec![0f32; 16 * count];
            let mut took = [Vec::new(), Vec::new()];
            for _ in 0..3000 {
                for which in [0, 1, 1, 0] {
                    let from = std::time::Instant::now();
                    // SAFETY: a request of the test's, and room for all its rows.
                    std::hint::black_box(unsafe { loops[which](&asked, to.as_mut_ptr()) });
                    took[which].push(from.elapsed().as_nanos());
                }
            }
            let [engines, ours] = took.map(|mut t| {
                t.sort_unstable();
                t[t.len() / 2]
            });
            println!("{count} instances: {engines} ns by the engine's loop, {ours} ns by ours");
        }
    }
}
