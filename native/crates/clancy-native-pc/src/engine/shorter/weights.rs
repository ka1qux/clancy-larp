//! Select a triple of direction weights at +0x4da09d0. Modes 0 and 2 walk
//! triples of aligned rows. A candidate must strictly improve the minimum
//! of XYZ without increasing the number of negative weights. Ties keep the
//! earlier triple. Replace only this loop, leaving the other modes, frame,
//! and unwind information in the title.
use super::super::{change, image};

const FUNCTION: usize = 0x04da_09d0;
const LENGTH: usize = 0x2cb;
const HASH: &str = "be60a2f151d0cfd3bbdac8f66a45df083689424829eeea72804f88672ad4e90b";
const START: usize = 0x04da_0a29;
const END: usize = 0x04da_0b32;
const RETURN: usize = 0x04da_0b37;
const ONE: usize = 0x05fc_6ed8;
const THREE: usize = 0x0614_f808;

// At START: EAX = -1, ECX = positive count, XMM0 = direction, XMM3 = -FLT_MAX.
// RDX = direction, R8 = table header, R9 = result. RSI, RDI and XMM6..11
// are saved by the title. Keep the row pointer load and the reloads after a
// winning store, even when the output aliases an input.
//
// The fourth lane of each transposed row is +0. Keep that lane,
// operand order (including NaN payloads), both FMAs and the ordered MINs.
// Only the low lane of the minimum is needed for the strict comparison.
// The old blend and two horizontal adds count sign bits of nonzero lanes:
// CMPNEQ is true for NaNs, false for both zeros. OR with 1.0 never changes
// a sign bit. A sign mask and POPCNT give the same integer from 0 to 4.
core::arch::global_asm!(
    r"
    .text
    .globl clancy_weights_begin
    .globl clancy_weights_end
clancy_weights_begin:
    xor esi, esi
    xor r11d, r11d
    mov edi, 3
    vxorps xmm1, xmm1, xmm1
2:
    vbroadcastss xmm8, xmm0
    vshufps xmm9, xmm0, xmm0, 0x55
    vshufps xmm10, xmm0, xmm0, 0xaa
3:
    mov r10, [r8 + 8]
    vmovaps xmm2, [r10 + r11]
    vmovaps xmm4, [r10 + r11 + 16]
    vmovaps xmm5, [r10 + r11 + 32]
    vunpcklps xmm6, xmm2, xmm5
    vunpcklps xmm7, xmm4, xmm1
    vunpckhps xmm2, xmm2, xmm5
    vunpckhps xmm4, xmm4, xmm1
    vunpcklps xmm5, xmm6, xmm7
    vunpckhps xmm6, xmm6, xmm7
    vunpcklps xmm4, xmm2, xmm4
    vmulps xmm5, xmm8, xmm5
    vmovaps xmm7, xmm9
    vfmadd213ps xmm7, xmm6, xmm5
    vmovaps xmm5, xmm10
    vfmadd213ps xmm5, xmm4, xmm7
    vshufps xmm6, xmm5, xmm5, 0x55
    vshufps xmm7, xmm5, xmm5, 0xaa
    vminss xmm6, xmm5, xmm6
    vminss xmm6, xmm6, xmm7
    vcomiss xmm6, xmm3
    jbe 4f
    vcmpneqps xmm7, xmm5, xmm1
    vandps xmm7, xmm7, xmm5
    vmovmskps r10d, xmm7
    popcnt r10d, r10d
    cmp r10d, edi
    ja 4f
    vmovaps [r9], xmm5
    lea eax, [rsi + rsi*2]
    vmovaps xmm3, xmm6
    mov edi, r10d
    vmovaps xmm0, [rdx]
    mov ecx, [r8 + 4]
    inc esi
    add r11, 48
    cmp esi, ecx
    jl 2b
    jmp 5f
4:
    inc esi
    add r11, 48
    cmp esi, ecx
    jl 3b
5:
clancy_weights_end:
    "
);

unsafe extern "C" {
    static clancy_weights_begin: u8;
    static clancy_weights_end: u8;
}

fn replacement() -> Result<[u8; END - START], String> {
    let begin = &raw const clancy_weights_begin;
    let end = &raw const clancy_weights_end;
    let len = (end as usize).wrapping_sub(begin as usize);
    let mut bytes = [0xcc; END - START];
    if len == 0 || len > bytes.len() - 5 {
        return Err("weight loop does not fit".into());
    }
    // SAFETY: the two labels enclose one immutable block with only local branches.
    bytes[..len].copy_from_slice(unsafe { std::slice::from_raw_parts(begin, len) });
    // Skip the five-byte dispatch for the other modes and rejoin the epilogue.
    bytes[len] = 0xe9;
    bytes[len + 1..len + 5].copy_from_slice(&((RETURN - START - len - 5) as i32).to_le_bytes());
    Ok(bytes)
}

/// Puts the loop in, if all of the function and its numbers are the ones known.
pub(super) fn place(base: usize) -> Result<(), String> {
    let mut code = [0; LENGTH];
    if !image::read(base.saturating_add(FUNCTION), &mut code)
        || blake3::hash(&code).to_hex().as_str() != HASH
    {
        return Err(format!("unexpected code at +{FUNCTION:#x}"));
    }
    // The loop no longer reads these two RIP-relative constants.
    if !image::matches(base, ONE, &1.0f32.to_le_bytes())
        || !image::matches(base, THREE, &3.0f32.to_le_bytes())
    {
        return Err("unexpected weight constants".into());
    }
    let old = &code[START - FUNCTION..END - FUNCTION];
    // SAFETY: the entire function matched before startup. change rechecks
    // the displaced bytes. No other path enters the interior of this loop.
    unsafe { change(base, START, old, &replacement()?, "weight selector") }
}

#[cfg(test)]
mod tests {
    use super::super::program;
    use super::*;

    #[repr(C, align(16))]
    #[derive(Clone, Copy)]
    struct Row([f32; 4]);

    #[repr(C)]
    struct Table {
        unused: u32,
        count: i32,
        rows: *const Row,
    }

    type Select = unsafe extern "win64" fn(u32, *const Row, *const Table, *mut Row) -> u32;

    fn read(base: usize, at: usize, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        assert!(image::read(base + at, &mut bytes));
        bytes
    }

    #[test]
    fn it_fits_and_comes_back_to_where_the_loop_ended() {
        let patch = replacement().unwrap();
        let after = patch.iter().rposition(|&b| b != 0xcc).unwrap() + 1;
        assert_eq!(patch[after - 5], 0xe9);
        let jump = i32::from_le_bytes(patch[after - 4..after].try_into().unwrap());
        assert_eq!((START + after).wrapping_add_signed(jump as isize), RETURN);
    }

    #[test]
    fn rejects_changes_inside_and_outside_the_loop() {
        let Some(base) = program() else { return };
        for at in [FUNCTION, START, END - 1, FUNCTION + LENGTH - 1, ONE, THREE] {
            // SAFETY: a program laid out for the test alone, of which nothing runs.
            let flip = || unsafe { *((base + at) as *mut u8) ^= 1 };
            flip();
            let before = read(base, FUNCTION, LENGTH);
            assert!(place(base).is_err(), "accepted change at +{at:#x}");
            assert_eq!(read(base, FUNCTION, LENGTH), before);
            flip();
        }
    }

    // The selector is a leaf: it needs nothing of the program but three numbers.
    fn selectors() -> Option<(Select, Select)> {
        let (before, after) = (program()?, program()?);
        place(after).unwrap();
        // SAFETY: the functions share the Win64 ABI, and both programs stay.
        unsafe { Some((std::mem::transmute::<usize, Select>(before + FUNCTION), std::mem::transmute::<usize, Select>(after + FUNCTION))) }
    }

    fn next(seed: &mut u32) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        *seed
    }

    fn finite(seed: &mut u32) -> Row {
        Row(std::array::from_fn(|_| {
            next(seed) as i32 as f32 / 2147483648.0
        }))
    }

    #[test]
    fn matches_the_engines_own() {
        let Some((before, after)) = selectors() else { return };
        let check = |mode, direction: Row, rows: &[Row], count, alias| {
            let table = Table {
                unused: 0,
                count,
                rows: rows.as_ptr(),
            };
            let run = |select: Select| {
                let mut output = Row([f32::NAN; 4]);
                let input = if alias { &raw const output } else { &direction };
                // SAFETY: all vectors are 16-byte aligned with three rows per
                // candidate. A nonpositive count never touches the rows.
                let index = unsafe { select(mode, input, &table, &raw mut output) };
                (index, output.0.map(f32::to_bits))
            };
            assert_eq!(
                run(before),
                run(after),
                "mode={mode} count={count} alias={alias}"
            );
        };
        let x = Row([1.0, 0.0, 0.0, 0.0]);
        for mode in [0, 1, 2, 3, 4, u32::MAX] {
            for count in [i32::MIN, -1, 0] {
                check(mode, x, &[], count, false);
            }
            // Ties and improving minima with a worse sign count.
            let rows = [-4., 0., 1., -4., 1., 1., -3., -2., 1., -2., -0., 2.]
                .map(|v| Row([v, 0., 0., 0.]));
            for count in 1..=4 {
                check(mode, x, &rows, count, false);
                check(mode, x, &rows, count, true);
            }
        }
        let mut seed = 0x04da_09d0;
        let mut rows = [x; 3 * 65];
        for n in 0..8192 {
            let count = 1 + next(&mut seed) as usize % 65;
            let mut row = || match n % 3 {
                0 => finite(&mut seed),
                1 => Row(std::array::from_fn(|_| f32::from_bits(next(&mut seed)))),
                _ => Row(std::array::from_fn(|_| {
                    let bits = [
                        0, 0x80000000, 1, 0x80000001, 0x3f800000, 0xbf800000, 0x7f800000,
                        0xff800000, 0x7fc01234, 0xff801234,
                    ];
                    f32::from_bits(bits[next(&mut seed) as usize % bits.len()])
                })),
            };
            for r in &mut rows[..3 * count] {
                *r = row();
            }
            check(n & 2, row(), &rows, count as i32, false);
        }
    }

    fn compare(label: &str, work: usize, mut batch: impl FnMut(usize)) {
        use std::time::Instant;
        let mut samples = [[0.; 15]; 2];
        for i in 0..=15 {
            for side in [i % 2, 1 - i % 2] {
                let start = Instant::now();
                batch(side);
                if i > 0 {
                    samples[side][i - 1] = start.elapsed().as_nanos() as f64 / work as f64;
                }
            }
        }
        let [old, new] = samples.map(|mut s| {
            s.sort_by(f64::total_cmp);
            s[7]
        });
        println!("{label}: {old:.3} -> {new:.3} ns ({:.2}x)", old / new);
    }

    #[test]
    #[ignore = "a measurement, on the game's program"]
    fn how_long_both_take() {
        let Some((before, after)) = selectors() else { return };
        let mut seed = 137;
        let directions: [Row; 256] = std::array::from_fn(|_| finite(&mut seed));
        let x = [Row([1., 0., 0., 0.]); 256];
        for (count, shape) in [
            (1, "random"),
            (4, "random"),
            (16, "random"),
            (64, "random"),
            (256, "random"),
            (64, "ties"),
            (64, "increasing"),
        ] {
            let inputs = if shape == "random" { &directions } else { &x };
            let rows: Vec<_> = (0..3 * count)
                .map(|i| match shape {
                    "ties" => x[0],
                    "increasing" => Row([(i / 3 + 1) as f32, 0., 0., 0.]),
                    _ => finite(&mut seed),
                })
                .collect();
            let table = Table {
                unused: 0,
                count,
                rows: rows.as_ptr(),
            };
            let rounds = 2048 / count;
            compare(
                &format!("call, {count} triples ({shape})"),
                rounds as usize * inputs.len(),
                |side| {
                    let select = [before, after][side];
                    let mut out = inputs[0];
                    for _ in 0..rounds {
                        for input in inputs {
                            // SAFETY: valid independent aligned buffers as above.
                            unsafe { select(2, input, &table, &mut out) };
                        }
                    }
                },
            );
        }
    }
}
