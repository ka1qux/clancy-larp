//! `CLANCY_LOOP_STUCK` (`lower.rs` `stuck_flag`): a lane stopped by the iteration limit of a
//! folded loop (`CLANCY_LOOP_EXIT`) marks itself, and every folded loop it runs after that
//! leaves at its next latch. Lowered with no GPU from a small console compute program with two
//! nested loops.
//!
//! The program (wave32, 64 threads a group): loop O runs 8 passes; on each, loop I runs once,
//! except on the lanes with `(tid & 3) | group == 0`, which never leave it by their own test.
//! Each lane stores `I << 8 | O`.

use super::{lower, validator};
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
use crate::{io, ir, resource, structure};

const EXEC_LO: u32 = 126;
const VCC_LO: u32 = 106;
/// A VGPR as a VOP source operand.
const V: u32 = 256;

const fn s_mov_b32(sdst: u32, src0: u32) -> u32 {
    0xBE80_0300 | sdst << 16 | src0
}

const fn s_and_b32(sdst: u32, src0: u32, src1: u32) -> u32 {
    0x8000_0000 | 0x0E << 23 | sdst << 16 | src1 << 8 | src0
}

/// SOPP; `offset` in dwords from the next instruction.
const fn sopp(op: u32, offset: i16) -> u32 {
    0xBF80_0000 | op << 16 | offset as u16 as u32
}

const fn v_mov_b32(vdst: u32, src0: u32) -> u32 {
    0x7E00_0200 | vdst << 17 | src0
}

const fn vop2(op: u32, vdst: u32, src0: u32, vsrc1: u32) -> u32 {
    op << 25 | vdst << 17 | (vsrc1 & 0xFF) << 9 | src0
}

const fn vopc(op: u32, src0: u32, vsrc1: u32) -> u32 {
    0x7C00_0000 | op << 17 | (vsrc1 & 0xFF) << 9 | src0
}

/// An inline integer constant as a source operand.
const fn k(n: u32) -> u32 {
    128 + n
}

const V_LSHLREV_B32: u32 = 0x1A;
const V_AND_B32: u32 = 0x1B;
const V_OR_B32: u32 = 0x1C;
const V_ADD_NC_U32: u32 = 0x25;
const V_CMP_EQ_U32: u32 = 0xC2;
const V_CMP_GT_U32: u32 = 0xC4;
const S_ENDPGM: u32 = 0x01;
const S_BRANCH: u32 = 0x02;
const S_CBRANCH_EXECZ: u32 = 0x08;
const S_BARRIER: u32 = 0x0A;

/// The program of the module notes. User SGPRs: s0..s3 root constants, s4 the table of the
/// output buffer; s5 the group id.
fn nested_program() -> Vec<u32> {
    nested(false)
}

/// [`nested_program`], with a group barrier in loop O after loop I when `meets`.
fn nested(meets: bool) -> Vec<u32> {
    let mut w = vec![s_mov_b32(21, 5), s_mov_b32(5, k(0))];
    // s_load_dwordx4 s[8:11], s[4:5], 0
    w.extend([0x3D << 26 | 0x02 << 18 | 8 << 6 | 4 >> 1, 125 << 25]);
    w.extend([
        v_mov_b32(1, k(0)),             // v1: loop I's count, over every pass of O
        v_mov_b32(6, k(0)),             // v6: loop O's count
        vop2(V_AND_B32, 2, k(3), V),    // v2 = tid & 3
        vop2(V_OR_B32, 2, 21, V + 2),   // v2 |= group
        s_mov_b32(20, EXEC_LO),         // s20: exec before the loops
        // O's header
        vop2(V_ADD_NC_U32, 6, k(1), V + 6),
        s_mov_b32(22, EXEC_LO), // s22: exec before I
        // I's header
        vop2(V_ADD_NC_U32, 1, k(1), V + 1),
        vopc(V_CMP_EQ_U32, k(0), V + 2), // stays while v2 == 0
        s_and_b32(EXEC_LO, EXEC_LO, VCC_LO),
        sopp(S_CBRANCH_EXECZ, 1), // to I's exit
        sopp(S_BRANCH, -5),       // I's latch, to I's header
        // I's exit
        s_mov_b32(EXEC_LO, 22),
    ]);
    if meets {
        w.push(sopp(S_BARRIER, 0));
    }
    let back = if meets { -13 } else { -12 };
    w.extend([
        vopc(V_CMP_GT_U32, k(8), V + 6), // stays while 8 > v6
        s_and_b32(EXEC_LO, EXEC_LO, VCC_LO),
        sopp(S_CBRANCH_EXECZ, 1), // to O's exit
        sopp(S_BRANCH, back),     // O's latch, to O's header
        // O's exit
        s_mov_b32(EXEC_LO, 20),
        vop2(V_LSHLREV_B32, 4, k(8), V + 1), // v4 = I << 8
        vop2(V_OR_B32, 4, V + 4, V + 6),     // v4 |= O
        v_mov_b32(5, 21),                    // v5 = group
        vop2(V_LSHLREV_B32, 5, k(6), V + 5), // v5 *= 64
    ]);
    w.extend([
        vop2(V_ADD_NC_U32, 5, V + 5, V),     // v5 += tid
        vop2(V_LSHLREV_B32, 5, k(2), V + 5), // v5 *= 4
    ]);
    // buffer_store_dword v4, v5, s[8:11], 0 offen
    w.extend([0xE000_0000 | 0x1C << 18 | 1 << 12, 0x80 << 24 | (8 >> 2) << 16 | 4 << 8 | 5]);
    w.push(sopp(S_ENDPGM, 0));
    w
}

/// `words` as the console's compute program, lowered.
fn lower_words(words: &[u32]) -> lower::Lowered {
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        // 5 user SGPRs (s0..s4), the group id in s5
        io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 7, threads: [64, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    lower::lower(&lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("lower")
}

/// [`nested_program`] lowered with `CLANCY_LOOP_EXIT` and `CLANCY_LOOP_STUCK` as given.
fn lowered(exit: bool, stuck: bool) -> lower::Lowered {
    lowered_words(&nested_program(), exit, stuck)
}

fn lowered_words(words: &[u32], exit: bool, stuck: bool) -> lower::Lowered {
    super::TEST_LOOP_EXIT.set(Some(exit));
    super::TEST_LOOP_STUCK.set(Some(stuck));
    let l = lower_words(words);
    super::TEST_LOOP_EXIT.set(None);
    super::TEST_LOOP_STUCK.set(None);
    l
}

/// With both switches on, the folded latch branches of loops I and O share one flag of the
/// thread's own: each reads it to leave (`halt_folded`) and reads and writes it to set it
/// (`mark_stuck`), so O leaves at its next latch once I's limit stopped the lane. Without
/// `CLANCY_LOOP_STUCK`, or without `CLANCY_LOOP_EXIT`, there is no flag and the program is as
/// before. Each form passes the validator where dxil.dll is.
#[test]
fn nested_folded_loops_share_one_stuck_flag_only_with_the_switch_on() {
    let on = lowered(true, true);
    let off = lowered(true, false);
    let no_exit = lowered(false, true);
    assert_eq!(on.private_globals, [(4, 2)], "one flag: two folded branches, each 2 loads and 1 store");
    assert!(off.private_globals.is_empty(), "{:?}", off.private_globals);
    assert!(no_exit.private_globals.is_empty(), "{:?}", no_exit.private_globals);
    assert_ne!(on.dxil, off.dxil, "the flag changes the program");
    assert_eq!(off.dxil, lowered(true, false).dxil, "the same program without the flag every time");
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        for dxil in [&on.dxil, &off.dxil, &no_exit.dxil] {
            let mut copy = dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
    }
}

/// A loop where the group meets leaves by its own count alone, as before: a lane, or a whole
/// wave, stopped in an earlier loop would otherwise leave it before the others and leave them
/// waiting at its barrier. Loop I still has the flag (2 loads and a store); loop O, with the
/// barrier, has none of it, and lowers as with the switch off.
#[test]
fn a_loop_where_the_group_meets_does_not_read_the_flag() {
    let l = lowered_words(&nested(true), true, true);
    assert_eq!(l.private_globals, [(2, 1)]);
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        let mut copy = l.dxil.clone();
        v.validate(&mut copy).expect("DXIL validation failed");
    }
}

/// The lane-pairs form (two console lanes a host thread) never has the flag: the two would share
/// it. That form keeps its translation of before.
#[test]
fn the_lane_pairs_form_has_no_flag() {
    super::TEST_LOOP_STUCK.set(Some(true));
    assert!(lower::stuck_flag_on());
    assert!(!lower::with_lane_pairs(lower::stuck_flag_on));
    super::TEST_LOOP_STUCK.set(None);
}
