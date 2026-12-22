//! What decides whether an AMD card runs 16-bit float operations as its own
//! (`CLANCY_NATIVE_F16` there, [`super::NativeF16::Checked`]): the console operations the
//! translation would give the card, run on it both ways at the start and compared bit for bit.
//!
//! Each [`Probe`] is console code. [`programs`] translates them by the same lowering as the
//! title's programs, once in 32 bits (what every AMD host runs otherwise) and once in 16; the
//! host (`clancy_gpu::f16check`) runs both over [`records`] and gives the results to [`compare`].
//! One differing bit anywhere and the card keeps the 32-bit forms, but for one thing no form of
//! the code settles: which NaN comes out of an operation on two. The driver orders an
//! operation's operands as it likes, and the card gives the first NaN's payload and sign: the
//! 32-bit forms themselves give one or the other by the code around them. There both results
//! must be quiet NaNs, whichever, where the operands it reads (not the other halves of the
//! record) hold two NaNs ([`settled`]).
//!
//! The records hold every place a conversion to 16 bits decides at: for each half from zero to
//! infinity its value, the tie with the next one and the floats on either side of that tie, in
//! both signs; every half; NaNs of many payloads, infinities and f32 denormals; and pairs whose
//! f32 sums and products round to a tie of the halves (rounding once or twice then differs).

use super::lower::HalfOp;
use super::{HostShader, NativeF16};
use crate::ShaderError;
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};

/// Dwords of a record: [`INPUTS`] the code reads, then its results.
pub const RECORD: usize = 16;
/// v1: an f32; v2 and v3: two halves each; v4: another f32.
const INPUTS: usize = 4;
/// The results a program of the check stores for a record.
const RESULTS: usize = RECORD - INPUTS;
/// Records of the check.
pub const RECORDS: usize = 1 << 19;
/// Threads of a group: one record each.
pub const GROUP: usize = 64;

/// One result of the check: console code that leaves it in the register it is given.
pub(super) struct Probe {
    pub name: &'static str,
    pub op: HalfOp,
    /// The input halves each half of the result reads, a bit each: bit 0 the low half of the
    /// first pair, 1 its high half, 2 and 3 those of the second ([`settled`]).
    pub reads: [u8; 2],
    pub code: fn(u8) -> Vec<u32>,
}

/// [`Probe::reads`] of an operation whose result is compared whole.
const ALL: [u8; 2] = [0b1111, 0b1111];

const fn vgpr(n: u8) -> u16 {
    256 + n as u16
}

const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
    0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
}

const fn vop2(op: u16, vdst: u8, src0: u16, vsrc1: u8) -> u32 {
    (op as u32) << 25 | (vdst as u32) << 17 | (vsrc1 as u32) << 9 | (src0 as u32 & 0x1FF)
}

/// A VOP3 instruction's modifiers.
#[derive(Clone, Copy, Default)]
struct Mods {
    opsel: u32,
    abs: u32,
    neg: u32,
    omod: u32,
    clamp: bool,
}

const PLAIN: Mods = Mods { opsel: 0, abs: 0, neg: 0, omod: 0, clamp: false };

fn vop3(op: u16, vdst: u8, src: [u16; 3], m: Mods) -> Vec<u32> {
    let [a, b, c] = src.map(|s| u32::from(s) & 0x1FF);
    vec![
        0x35 << 26 | u32::from(op) << 16 | u32::from(m.clamp) << 15 | m.opsel << 11 | m.abs << 8 | u32::from(vdst),
        m.neg << 29 | m.omod << 27 | c << 18 | b << 9 | a,
    ]
}

/// A packed (VOP3P) instruction; `hi`: `op_sel_hi`; `neg`: (`neg_lo`, `neg_hi`).
fn vop3p(op: u16, vdst: u8, src: [u16; 3], opsel: u32, hi: u32, neg: (u32, u32), clamp: bool) -> Vec<u32> {
    let [a, b, c] = src.map(|s| u32::from(s) & 0x1FF);
    vec![
        0x33 << 26
            | u32::from(op) << 16
            | u32::from(clamp) << 15
            | (hi >> 2 & 1) << 14
            | opsel << 11
            | neg.1 << 8
            | u32::from(vdst),
        neg.0 << 29 | (hi & 3) << 27 | c << 18 | b << 9 | a,
    ]
}

/// f32 inputs, and pairs of halves (`B` and `D` are the high ones of `A`'s and `C`'s registers).
const X: u16 = vgpr(1);
const AB: u16 = vgpr(2);
const CD: u16 = vgpr(3);
const Y: u16 = vgpr(4);
/// A register no input or result lies in.
const SPARE: u8 = 30;

/// `v_mov_b32 dst, 0`, then `code`: a 16-bit result keeps the other half of its register.
fn cleared(dst: u8, code: Vec<u32>) -> Vec<u32> {
    let mut all = vec![vop1(0x01, dst, 0x80)];
    all.extend(code);
    all
}

/// The low half of the pair `AB` and the high one, by `op` (VOP3).
fn both(op: u16, dst: u8, m: Mods) -> Vec<u32> {
    cleared(dst, vop3(op, dst, [AB, AB, 0], Mods { opsel: m.opsel | 0b10, ..m }))
}

fn unary(op: u16, dst: u8) -> Vec<u32> {
    cleared(dst, vec![vop1(op, dst, AB)])
}

fn three(op: u16, dst: u8, m: Mods) -> Vec<u32> {
    cleared(dst, vop3(op, dst, [AB, AB, CD], Mods { opsel: m.opsel | 0b10, ..m }))
}

/// `v_cvt_f16_f32` of what `first` leaves in the spare register.
fn then_narrow(first: Vec<u32>, dst: u8) -> Vec<u32> {
    let mut code = first;
    code.extend(cleared(dst, vec![vop1(0x0A, dst, vgpr(SPARE))]));
    code
}

/// Every ordered and unordered comparison of the pair, a bit each.
fn compares(dst: u8) -> Vec<u32> {
    let mut code = vec![vop1(0x01, dst, 0x80)];
    for op in (0xC9..=0xCF).chain(0xE8..=0xEE) {
        // v_cmp_<op>_f16 vcc, a, b; v_cndmask_b32 spare, 0, 1, vcc; dst = dst << 1 | spare
        code.extend(vop3(op, 106, [AB, AB, 0], Mods { opsel: 0b10, ..PLAIN }));
        code.extend(vop3(0x101, SPARE, [0x80, 0x81, 106], PLAIN));
        code.extend(vop3(0x36F, dst, [vgpr(dst), 0x81, vgpr(SPARE)], PLAIN));
    }
    code
}

/// The operations of the check. Those an AMD host never takes in their 16-bit form
/// (`lower::checked_half_op`) are kept here for the tests, which say why.
#[rustfmt::skip]
pub(super) const PROBES: &[Probe] = &[
    Probe { name: "v_cvt_f16_f32", op: HalfOp::Narrow, reads: ALL, code: |d| cleared(d, vec![vop1(0x0A, d, X)]) },
    Probe { name: "v_cvt_f16_f32 -|y| into the high half", op: HalfOp::Narrow, reads: ALL, code: |d| {
        cleared(d, vop3(0x18A, d, [Y, 0, 0], Mods { opsel: 0b1000, abs: 1, neg: 1, ..PLAIN }))
    } },
    Probe { name: "v_cvt_f16_f32 mul:2 clamp", op: HalfOp::Narrow, reads: ALL, code: |d| {
        cleared(d, vop3(0x18A, d, [X, 0, 0], Mods { omod: 1, clamp: true, ..PLAIN }))
    } },
    Probe { name: "v_mul_f32, v_cvt_f16_f32", op: HalfOp::Narrow, reads: ALL, code: |d| then_narrow(vec![vop2(0x08, SPARE, X, 4)], d) },
    Probe { name: "v_add_f32, v_cvt_f16_f32", op: HalfOp::Narrow, reads: ALL, code: |d| then_narrow(vec![vop2(0x03, SPARE, X, 4)], d) },
    Probe { name: "v_fma_f32, v_cvt_f16_f32", op: HalfOp::Narrow, reads: ALL, code: |d| then_narrow(vop3(0x14B, SPARE, [X, Y, X], PLAIN), d) },
    Probe { name: "v_cvt_f32_f16", op: HalfOp::Widen, reads: ALL, code: |d| vec![vop1(0x0B, d, AB)] },
    Probe { name: "v_cvt_f32_f16 of the high half, negated", op: HalfOp::Widen, reads: ALL, code: |d| {
        vop3(0x18B, d, [AB, 0, 0], Mods { opsel: 1, neg: 1, ..PLAIN })
    } },
    // (forms a compiler may take for their operand: a signalling NaN then stays one)
    Probe { name: "v_cvt_f32_f16, v_cvt_f16_f32", op: HalfOp::Narrow, reads: ALL, code: |d| then_narrow(vec![vop1(0x0B, SPARE, AB)], d) },
    Probe { name: "v_mul_f16 by 1.0", op: HalfOp::Arithmetic, reads: [0b0001, 0], code: |d| cleared(d, vop3(0x135, d, [AB, 242, 0], PLAIN)) },
    Probe { name: "v_add_f16 of 0", op: HalfOp::Arithmetic, reads: [0b0001, 0], code: |d| cleared(d, vop3(0x132, d, [AB, 0x80, 0], PLAIN)) },
    Probe { name: "v_max_f16 with itself", op: HalfOp::MinMax, reads: [0b0001, 0], code: |d| cleared(d, vop3(0x139, d, [AB, AB, 0], PLAIN)) },
    // x * y + a(16), into the low half
    Probe { name: "v_fma_mixlo_f16", op: HalfOp::Narrow, reads: ALL, code: |d| cleared(d, vop3p(0x21, d, [X, Y, AB], 0, 0b100, (0, 0), false)) },
    // a(16) * b(16) + c(16), as an f32
    Probe { name: "v_fma_mix_f32", op: HalfOp::Widen, reads: ALL, code: |d| vop3p(0x20, d, [AB, AB, CD], 0b010, 0b111, (0, 0), false) },
    Probe { name: "v_add_f16", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x132, d, PLAIN) },
    Probe { name: "v_sub_f16", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x133, d, PLAIN) },
    Probe { name: "v_subrev_f16 |a|, -b clamp", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| {
        both(0x134, d, Mods { abs: 1, neg: 2, clamp: true, ..PLAIN })
    } },
    Probe { name: "v_add_f16 -a, b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x132, d, Mods { neg: 1, ..PLAIN }) },
    Probe { name: "v_add_f16 a, -b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x132, d, Mods { neg: 2, ..PLAIN }) },
    Probe { name: "v_add_f16 -a, -b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x132, d, Mods { neg: 3, ..PLAIN }) },
    Probe { name: "v_sub_f16 -a, b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x133, d, Mods { neg: 1, ..PLAIN }) },
    Probe { name: "v_sub_f16 a, -b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x133, d, Mods { neg: 2, ..PLAIN }) },
    Probe { name: "v_sub_f16 -a, -b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x133, d, Mods { neg: 3, ..PLAIN }) },
    Probe { name: "v_subrev_f16 |a|, b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x134, d, Mods { abs: 1, ..PLAIN }) },
    Probe { name: "v_mul_f16 -a, b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x135, d, Mods { neg: 1, ..PLAIN }) },
    Probe { name: "v_mul_f16 a, -|b|", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x135, d, Mods { neg: 2, abs: 2, ..PLAIN }) },
    Probe { name: "v_mul_f16 -a, -b", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x135, d, Mods { neg: 3, ..PLAIN }) },
    Probe { name: "v_min_f16 -a, b", op: HalfOp::MinMax, reads: [0b0011, 0], code: |d| both(0x13A, d, Mods { neg: 1, ..PLAIN }) },
    Probe { name: "v_max_f16 |a|, -b", op: HalfOp::MinMax, reads: [0b0011, 0], code: |d| both(0x139, d, Mods { abs: 1, neg: 2, ..PLAIN }) },
    Probe { name: "v_pk_mul_f16 of both signs", op: HalfOp::Arithmetic, reads: [0b0101, 0b1010], code: |d| vop3p(0x10, d, [AB, CD, 0], 0, 0b11, (0b01, 0b10), false) },
    Probe { name: "v_mul_f16", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| both(0x135, d, PLAIN) },
    Probe { name: "v_mul_f16 -a, |b| clamp", op: HalfOp::Arithmetic, reads: [0b0011, 0], code: |d| {
        both(0x135, d, Mods { abs: 2, neg: 1, clamp: true, ..PLAIN })
    } },
    Probe { name: "v_pk_add_f16", op: HalfOp::Arithmetic, reads: [0b0101, 0b1010], code: |d| vop3p(0x0F, d, [AB, CD, 0], 0, 0b11, (0b01, 0b10), false) },
    Probe { name: "v_pk_mul_f16", op: HalfOp::Arithmetic, reads: [0b1001, 0b0110], code: |d| vop3p(0x10, d, [AB, CD, 0], 0b10, 0b01, (0, 0), false) },
    Probe { name: "v_min_f16", op: HalfOp::MinMax, reads: [0b0011, 0], code: |d| both(0x13A, d, PLAIN) },
    Probe { name: "v_max_f16", op: HalfOp::MinMax, reads: [0b0011, 0], code: |d| both(0x139, d, PLAIN) },
    Probe { name: "v_min3_f16", op: HalfOp::MinMax, reads: [0b0111, 0], code: |d| three(0x351, d, PLAIN) },
    Probe { name: "v_max3_f16", op: HalfOp::MinMax, reads: [0b0111, 0], code: |d| three(0x354, d, PLAIN) },
    Probe { name: "v_med3_f16", op: HalfOp::MinMax, reads: [0b0111, 0], code: |d| three(0x357, d, PLAIN) },
    Probe { name: "v_pk_min_f16", op: HalfOp::MinMax, reads: [0b0101, 0b1010], code: |d| vop3p(0x11, d, [AB, CD, 0], 0, 0b11, (0, 0), false) },
    Probe { name: "v_pk_max_f16", op: HalfOp::MinMax, reads: [0b0101, 0b1010], code: |d| vop3p(0x12, d, [AB, CD, 0], 0, 0b11, (0, 0), false) },
    Probe { name: "v_cmp_*_f16", op: HalfOp::Compare, reads: ALL, code: compares },
    Probe { name: "v_fract_f16", op: HalfOp::Whole, reads: ALL, code: |d| unary(0x5F, d) },
    Probe { name: "v_trunc_f16", op: HalfOp::Whole, reads: ALL, code: |d| unary(0x5D, d) },
    Probe { name: "v_floor_f16", op: HalfOp::Whole, reads: ALL, code: |d| unary(0x5B, d) },
    Probe { name: "v_ceil_f16", op: HalfOp::Whole, reads: ALL, code: |d| unary(0x5C, d) },
    Probe { name: "v_rndne_f16", op: HalfOp::Whole, reads: ALL, code: |d| unary(0x5E, d) },
    Probe { name: "v_cvt_f16_u16", op: HalfOp::FromInt, reads: ALL, code: |d| unary(0x50, d) },
    Probe { name: "v_cvt_f16_i16", op: HalfOp::FromInt, reads: ALL, code: |d| unary(0x51, d) },
    Probe { name: "v_fma_f16", op: HalfOp::Fused, reads: [0b0111, 0], code: |d| three(0x34B, d, PLAIN) },
    Probe { name: "v_pk_fma_f16", op: HalfOp::Fused, reads: [0b0101, 0b1010], code: |d| vop3p(0x0E, d, [AB, CD, AB], 0, 0b111, (0, 0), false) },
    Probe { name: "v_rcp_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x54, d) },
    Probe { name: "v_sqrt_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x55, d) },
    Probe { name: "v_rsq_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x56, d) },
    Probe { name: "v_log_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x57, d) },
    Probe { name: "v_exp_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x58, d) },
    Probe { name: "v_sin_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x60, d) },
    Probe { name: "v_cos_f16", op: HalfOp::Estimate, reads: ALL, code: |d| unary(0x61, d) },
];

/// A console compute program that runs `body` once a record: the record's inputs in v1 to v4,
/// what `body` leaves in v8 and on (`results` registers) stored after them. The records are one
/// raw buffer, the only view of the one table.
pub(super) fn record_program(body: &[u32], results: usize) -> Result<HostShader, ShaderError> {
    record_program_at(0, body, results)
}

/// [`record_program`], the records' view at entry `entry` of its table.
pub(super) fn record_program_at(entry: u32, body: &[u32], results: usize) -> Result<HostShader, ShaderError> {
    const S_ENDPGM: u32 = 0xBF81_0000;
    let mubuf = |op: u32, vdata: u8, offset: usize| {
        // offen, soffset 0, the descriptor in s[8:11], the record's place in v0
        [0x38 << 26 | op << 18 | 1 << 12 | offset as u32, 0x80 << 24 | 2 << 16 | u32::from(vdata) << 8]
    };
    let mut words = vec![
        0xBE81_0380,                             // s_mov_b32 s1, 0
        0x3D << 26 | 0x02 << 18 | 8 << 6,        // s_load_dwordx4 s[8:11], s[0:1], 32 * entry
        125 << 25 | 32 * entry,
        0x8F02_8602,                             // s_lshl_b32 s2, s2, 6
        vop2(0x25, 0, 2, 0),                     // v_add_nc_u32 v0, s2, v0
        vop2(0x1A, 0, 0x86, 0),                  // v_lshlrev_b32 v0, 6, v0
    ];
    words.extend(mubuf(0x0E, 1, 0)); // buffer_load_dwordx4 v[1:4]
    words.extend_from_slice(body);
    for k in 0..results {
        words.extend(mubuf(0x1C, 8 + k as u8, 4 * (INPUTS + k))); // buffer_store_dword
    }
    words.push(S_ENDPGM);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 32,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 8 * entry,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
            slot: 0,
        }],
        // two user SGPRs, then the group's number in x
        io: StageIo::Cs(ComputeIo { rsrc2: 2 << 1 | 1 << 7, threads: [GROUP as u32, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = crate::spill::build(&native)?;
    let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
    super::translate_built(&c, &native, &p)
}

/// The probes in the check's programs: those whose 16-bit form an AMD host takes.
fn checked() -> Vec<&'static Probe> {
    PROBES.iter().filter(|p| super::lower::checked_half_op(p.op)).collect()
}

/// One program of `probes`' codes, with 16-bit operations in form `form`.
pub(super) fn program_of(probes: &[&Probe], form: NativeF16) -> Result<HostShader, ShaderError> {
    assert!(probes.len() <= RESULTS);
    let body: Vec<u32> = probes.iter().zip(8u8..).flat_map(|(p, dst)| (p.code)(dst)).collect();
    super::with_native_f16(form, || record_program(&body, probes.len()))
}

/// The check's programs, in pairs: the 32-bit form and the 16-bit one.
pub fn programs() -> Result<Vec<[HostShader; 2]>, ShaderError> {
    checked()
        .chunks(RESULTS)
        .map(|probes| Ok([program_of(probes, NativeF16::Off)?, program_of(probes, NativeF16::Checked)?]))
        .collect()
}

/// Whether result `w` of `p` in 32 bits and `h` in 16 say the same for the record's inputs: each
/// half of the result the same bits, or, of a sum, a product, a minimum or a maximum whose
/// operands (those `p.reads` names, of that half) hold two NaNs or more, a quiet NaN in both.
/// Of one NaN, or none, the half's own bits.
fn settled(p: &Probe, inputs: &[u32], w: u32, h: u32) -> bool {
    let of_two = matches!(p.op, HalfOp::Arithmetic | HalfOp::MinMax);
    let halves = |x: u32| [x & 0xFFFF, x >> 16];
    let operands = [inputs[1] & 0xFFFF, inputs[1] >> 16, inputs[2] & 0xFFFF, inputs[2] >> 16];
    let (w, h) = (halves(w), halves(h));
    (0..2).all(|k| {
        let nans = (0..4).filter(|&i| p.reads[k] >> i & 1 != 0 && operands[i] & 0x7FFF > 0x7C00).count();
        w[k] == h[k] || of_two && nans >= 2 && w[k] & h[k] & 0x7E00 == 0x7E00
    })
}

/// What the results of program pair `pair` say, given the records after each form ran: how many
/// results were compared, or the first that differ.
pub fn compare(pair: usize, wide: &[u32], half: &[u32]) -> Result<usize, String> {
    let probes = checked();
    let probes = probes.chunks(RESULTS).nth(pair).ok_or("no such program of the check")?;
    if wide.len() != half.len() || wide.is_empty() || !wide.len().is_multiple_of(RECORD) {
        return Err("the records did not come back".to_owned());
    }
    let (wide, half) = (wide.as_chunks::<RECORD>().0, half.as_chunks::<RECORD>().0);
    let mut first = None;
    let mut differ = 0usize;
    for (w, h) in wide.iter().zip(half) {
        if w[..INPUTS] != h[..INPUTS] {
            return Err("the records' inputs did not come back".to_owned());
        }
        for (k, p) in probes.iter().enumerate() {
            if !settled(p, &w[..INPUTS], w[INPUTS + k], h[INPUTS + k]) {
                differ += 1;
                first.get_or_insert((p.name, *w, h[INPUTS + k], w[INPUTS + k]));
            }
        }
    }
    match first {
        None => Ok(wide.len() * probes.len()),
        Some((name, record, got, want)) => Err(format!(
            "{differ} results differ, the first {name} of {:08x?}: {got:08x} in 16 bits, {want:08x} in 32",
            &record[..INPUTS]
        )),
    }
}

/// A stream of numbers, the same every time.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u32 {
        // (splitmix64)
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ z >> 31) as u32
    }
}

/// The value of the half `h` (sign clear), as an f32's bits; for the infinity, what the half
/// after the greatest finite one would be.
fn widened(h: u32) -> u32 {
    if h < 0x400 {
        // (units of 2^-24)
        (h as f32 * f32::from_bits(0x3380_0000)).to_bits()
    } else {
        (h << 13) + 0x3800_0000
    }
}

/// The f32s at which a conversion to 16 bits decides: around each finite half, its tie with the
/// next, and what is no number, no half or too small ([`records`]).
fn decisions() -> Vec<u32> {
    let mut all = Vec::with_capacity(1 << 18);
    for h in 0..0x7C00u32 {
        let (at, next) = (widened(h), widened(h + 1));
        // The tie is exact in an f32: 12 bits of a 24-bit mantissa.
        let tie = ((f32::from_bits(at) + f32::from_bits(next)) * 0.5).to_bits();
        for x in [at, tie - 1, tie, tie + 1] {
            all.extend([x, x | 0x8000_0000]);
        }
    }
    for x in [0x477F_E000, 0x477F_FFFF, 0x4780_0000, 0x7F7F_FFFF, 0x7F80_0000, 1, 0x007F_FFFF, 0x0080_0000] {
        all.extend([x, x | 0x8000_0000]);
    }
    // NaNs: quiet and signalling, each payload bit alone, and some of every bit.
    for bit in 0..23 {
        for quiet in [0, 0x40_0000] {
            let x = 0x7F80_0000 | 1 << bit | quiet;
            all.extend([x, x | 0x8000_0000, 0x7FFF_FFFF ^ 1 << bit]);
        }
    }
    all
}

/// The records' dwords, the results' 0.
pub fn records() -> Vec<u32> {
    let decisions = decisions();
    // The halves with something particular about them, by pairs.
    const EDGES: [u32; 24] = [
        0x0000, 0x8000, 0x0001, 0x8001, 0x0002, 0x03FF, 0x83FF, 0x0400, 0x8400, 0x0401, 0x3800, 0x3BFF, 0x3C00, 0xBC00, 0x3C01,
        0x4000, 0x7BFF, 0xFBFF, 0x7C00, 0xFC00, 0x7C01, 0xFD55, 0x7E00, 0xFFFF,
    ];
    let mut n = Numbers(0);
    let mut out = vec![0u32; RECORDS * RECORD];
    for (i, r) in out.as_chunks_mut::<RECORD>().0.iter_mut().enumerate() {
        let edge = |k: usize| EDGES[k % EDGES.len()];
        if i < decisions.len() {
            // Every decision once, each beside another, and every half once and more.
            r[0] = decisions[i];
            r[3] = decisions[(i * 7919 + 13) % decisions.len()];
            r[1] = (i as u32 & 0xFFFF) | (n.next() & 0xFFFF_0000);
            r[2] = n.next();
        } else if i % 4 == 0 {
            let k = i / 4;
            r[0] = n.next();
            r[3] = n.next();
            r[1] = edge(k) | edge(k / 24) << 16;
            r[2] = edge(k / 576) | edge(k / 24) << 16;
        } else {
            // f32s from 2^-12 to 2^4, so that sums and products land among the halves; halves of
            // near exponents, so that their sums round.
            let near = |x: u32| x & 0x807F_FFFF | (115 + (x >> 23 & 0xF)) << 23;
            let half = |x: u32| x & 0x8FFF | 0x3000;
            r[0] = near(n.next());
            r[3] = near(n.next());
            let (a, b) = (n.next(), n.next());
            r[1] = half(a) | half(a >> 16) << 16;
            r[2] = half(b) | half(b >> 16) << 16;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_records_hold_every_place_a_conversion_decides_at() {
        let d = decisions();
        assert!(d.len() < RECORDS / 2, "{}", d.len());
        // 1.0 and the tie above it, 65504 and the tie that rounds to infinity, 2^-24 and half of it.
        for x in [0x3F80_0000, 0x3F80_0FFF, 0x3F80_1000, 0x3F80_1001, 0x477F_E000, 0x477F_EFFF, 0x477F_F000, 0x3380_0000, 0x3300_0000, 0x3300_0001] {
            assert!(d.contains(&x) && d.contains(&(x | 0x8000_0000)), "{x:#010x}");
        }
        for h in [0, 1, 0x3FF, 0x400, 0x3C00, 0x7BFF, 0x7C00] {
            let x = f32::from_bits(widened(h));
            assert_eq!(f64::from(x), if h < 0x400 { f64::from(h) * 2f64.powi(-24) } else { f64::from(1024 + (h & 0x3FF)) * 2f64.powi((h >> 10) as i32 - 25) });
        }
        let r = records();
        assert_eq!(r.len(), RECORDS * RECORD);
        assert_eq!(r, records(), "the same every time");
        let mut halves = vec![false; 1 << 16];
        r.as_chunks::<RECORD>().0.iter().for_each(|r| halves[(r[1] & 0xFFFF) as usize] = true);
        assert!(halves.iter().all(|&h| h));
    }

    #[test]
    fn a_differing_bit_is_told_and_an_equal_run_passes() {
        let mut wide = vec![0u32; 2 * RECORD];
        wide[INPUTS] = 7;
        assert_eq!(compare(0, &wide, &wide), Ok(2 * RESULTS.min(checked().len())));
        let mut half = wide.clone();
        half[RECORD + INPUTS + 1] ^= 0x100;
        let why = compare(0, &wide, &half).unwrap_err();
        assert!(why.starts_with("1 results differ") && why.contains(checked()[1].name), "{why}");
        assert!(compare(0, &wide, &half[..RECORD]).is_err());
        // Of two NaNs, whichever, but quiet; of one, its own bits.
        let one = [0, 0x3C00_7E01, 0, 0];
        let two = [0, 0xFE02_7E01, 0, 0];
        let probe = |op, reads| Probe { name: "", op, reads, code: |_| Vec::new() };
        let (sum, min) = (probe(HalfOp::Arithmetic, [0b0011, 0]), probe(HalfOp::MinMax, [0b0011, 0]));
        assert!(settled(&sum, &two, 0x7E01, 0xFE02) && settled(&min, &two, 0x7E01, 0xFE02));
        assert!(!settled(&sum, &two, 0x7E01, 0xFC02), "a signalling one");
        assert!(!settled(&sum, &two, 0x7E01, 0x3C00), "a number");
        assert!(!settled(&sum, &one, 0x7E01, 0x7E02));
        assert!(!settled(&probe(HalfOp::Widen, ALL), &two, 0x7E01, 0xFE02));
        assert!(!settled(&probe(HalfOp::Compare, ALL), &two, 1, 0));
        // A NaN in a half the operation does not read is no second NaN.
        let unread = [0, 0x3C00_7E01, 0x7E03, 0];
        assert!(!settled(&sum, &unread, 0x7E01, 0x7E02));
        assert!(settled(&probe(HalfOp::Arithmetic, [0b0101, 0]), &unread, 0x7E01, 0x7E03));
        // Each half of a packed result by its own operands.
        let packed = probe(HalfOp::Arithmetic, [0b0101, 0b1010]);
        let lanes = [0, 0x3C00_7E01, 0x3C00_7E02, 0];
        assert!(settled(&packed, &lanes, 0x3C00_7E01, 0x3C00_7E02));
        assert!(!settled(&packed, &lanes, 0x3C00_7E01, 0x3C01_7E02), "the high half has no NaN");
        assert!(compare(0, &[], &[]).is_err());
        assert!(compare(99, &wide, &wide).is_err());
    }

    #[test]
    fn the_programs_take_16_bit_operations_only_in_their_16_bit_form() {
        use crate::dxbc::{Container, FourCC};
        let programs = programs().expect("the check translates");
        assert_eq!(programs.len(), checked().len().div_ceil(RESULTS));
        for (n, pair) in programs.iter().enumerate() {
            for (form, shader) in pair.iter().enumerate() {
                let c = Container::parse(&shader.dxil).unwrap();
                let flags = u64::from_le_bytes(c.part(FourCC::SFI0).unwrap().data[..8].try_into().unwrap());
                assert_eq!(flags & 0x4_0000 != 0, form == 1, "program {n}, form {form}");
                if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
                    v.validate(&mut shader.dxil.clone()).unwrap_or_else(|e| panic!("program {n}, form {form}: {e}"));
                }
            }
        }
    }

    #[cfg(windows)]
    fn hosts() -> Vec<(&'static str, super::super::host::Host)> {
        [("card", false), ("WARP", true)]
            .into_iter()
            .filter_map(|(name, warp)| Some((name, super::super::host::Host::with_warp(warp).ok()?)))
            .collect()
    }

    /// A program that reads its table's list through a constant buffer (`CLANCY_TABLE_CBV`) finds
    /// the views the raw list gives it, wherever the list lies: at a multiple of 64 KiB, in the
    /// middle of one and up to its end, for entries on each of a row's four places.
    #[cfg(windows)]
    #[test]
    fn a_list_read_as_constants_names_the_views_the_raw_list_does() {
        use super::super::host::Lists;
        use super::super::{SLOT_TABLES, TABLE_WINDOW, lower};
        // v_mov_b32 v8, v1; v9, v4
        let body = [vop1(0x01, 8, X), vop1(0x01, 9, Y)];
        let records: Vec<u32> = (0..(GROUP * RECORD) as u32).map(|i| if i as usize % RECORD < INPUTS { i + 1 } else { 0 }).collect();
        let wait = std::time::Duration::from_secs(60);
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let hosts = hosts();
        for entry in [0u32, 1, 2, 3, 6, 21] {
            let raw = record_program_at(entry, &body, 2).unwrap();
            let constant = lower::with_table_cbv(|| record_program_at(entry, &body, 2)).unwrap();
            assert!(raw.root_srvs.contains(&SLOT_TABLES) && !raw.root_cbvs.contains(&SLOT_TABLES));
            assert!(constant.root_cbvs.contains(&SLOT_TABLES) && !constant.root_srvs.contains(&SLOT_TABLES));
            assert_eq!(raw.user_data, constant.user_data);
            if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
                v.validate(&mut constant.dxil.clone()).unwrap_or_else(|e| panic!("entry {entry}: {e}"));
            }
            let len = (entry + 1).next_multiple_of(4) * 4;
            for at in [0, 16, TABLE_WINDOW, TABLE_WINDOW + 0x230, 2 * TABLE_WINDOW - len] {
                let mut words = vec![0u32; 3 * TABLE_WINDOW as usize / 4];
                // (a view that shows nothing everywhere else)
                words.fill(1);
                words[(at / 4 + entry) as usize] = 5;
                let lists = Lists { words, at, window: u64::from(at / TABLE_WINDOW * TABLE_WINDOW), view: 5 };
                for (name, host) in &hosts {
                    for (form, shader) in [("raw", &raw), ("constant", &constant)] {
                        let got = host.run_records_in(shader, &records, wait, &lists).unwrap();
                        let ok = got.as_chunks::<RECORD>().0.iter().all(|r| r[INPUTS..INPUTS + 2] == [r[0], r[3]]);
                        assert!(ok, "{name}: {form}, entry {entry}, the list at {at:#x}");
                    }
                }
            }
        }
    }

    /// Each operation on this PC's card and on WARP: how many of its results differ between the
    /// 32-bit form and the 16-bit one (every form there is, those an AMD host never takes too).
    /// For people: `cargo test -p clancy-shader --release each_operation -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore = "runs on the PC's card, for its report"]
    fn each_operation_in_both_forms() {
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let records = records();
        let wait = std::time::Duration::from_secs(60);
        for (name, host) in hosts() {
            for p in PROBES {
                let run = |form| host.run_records(&program_of(&[p], form).expect(p.name), &records, wait).expect(p.name);
                // (as an AMD host takes it, where it does)
                let form = if super::super::lower::checked_half_op(p.op) { NativeF16::Checked } else { NativeF16::All };
                let (wide, half) = (run(NativeF16::Off), run(form));
                let differ: Vec<_> = wide
                    .as_chunks::<RECORD>()
                    .0
                    .iter()
                    .zip(half.as_chunks::<RECORD>().0)
                    .filter(|(w, h)| w[INPUTS] != h[INPUTS])
                    .collect();
                let unsettled = differ.iter().filter(|(w, h)| !settled(p, &w[..INPUTS], w[INPUTS], h[INPUTS])).count();
                let nans = differ
                    .iter()
                    .filter(|(w, h)| [w[INPUTS], h[INPUTS]].iter().all(|r| r & 0x7FFF > 0x7C00 || r >> 16 & 0x7FFF > 0x7C00))
                    .count();
                let first: Vec<String> = differ
                    .iter()
                    .take(3)
                    .map(|(w, h)| format!("{:08x?} 32: {:08x} 16: {:08x}", &w[..INPUTS], w[INPUTS], h[INPUTS]))
                    .collect();
                println!("{name:<5} {:<9} {:<42} {:>7} differ ({nans} NaN), {unsettled} count {}", format!("{:?}", p.op), p.name, differ.len(), first.join("; "));
            }
        }
    }

    /// The check as a card runs it at the start.
    #[cfg(windows)]
    #[test]
    #[ignore = "runs on the PC's card"]
    fn the_check_on_this_card() {
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, host) in hosts() {
            let since = std::time::Instant::now();
            let records = records();
            for (n, pair) in programs().unwrap().iter().enumerate() {
                let [wide, half] = [0, 1].map(|k| host.run_records(&pair[k], &records, std::time::Duration::from_secs(60)).unwrap());
                println!("{name}: program {n}: {:?}", compare(n, &wide, &half));
            }
            println!("{name}: {:?}", since.elapsed());
        }
    }
}
