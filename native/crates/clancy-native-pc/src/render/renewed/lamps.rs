//! The byte of the lamps' shadows that the lighting reads (`shaders/replace/shadow_atlas_byte.hlsli`): the same sums done here, on the card, and the programs that have it.
use windows::Win32::Graphics::Direct3D12::*;

use super::super::pipelines::tests::compiled;
use super::super::testgpu::{Gpu, committed};
use super::tiles::launch;
use super::*;

/// `lit_byte`.
fn lit_byte(p: u32) -> u32 {
    const ONE: u32 = 63 * 63;
    let (q, k) = (p >> 2 & 63, p & 3);
    let n = q * q * 255;
    match k {
        0 => 4 * ((n + ONE) / (4 * ONE)).min(63) + 1,
        1 if n >= 7 * ONE => 8 * ((n + ONE) / (8 * ONE)).min(31) + 3,
        _ if q == 63 => 255,
        _ => 2 * ((n + ONE) / (2 * ONE)),
    }
}

/// `packed_byte`.
fn packed_byte(b: u32) -> u32 {
    let young = b & 1 != 0 && b != 255;
    let k = match b {
        _ if !young => 3,
        _ if b & 3 == 1 => 0,
        _ => 1,
    };
    let q = match b {
        1 => 0,
        _ if young && b >= 247 => 63,
        _ => (63.0 * (b as f32 / 255.0).sqrt() + 0.5) as u32,
    };
    q << 2 | k
}

/// The lighting reads byte / 255: it gets the visibility itself, and a settled dark pixel is 0 as a tile without a place in the atlas is. The history
/// keeps the value and the class.
#[test]
fn the_lightings_byte_is_the_visibility_and_keeps_the_history() {
    let (lit, back) = ([0.008, 0.016, 0.004, 0.004], [0.014, 0.032, 0.007, 0.007]);
    let visibility = |p: u32| ((p >> 2) as f32 / 63.0).powi(2);
    for p in 0..256u32 {
        let (k, v, b) = ((p & 3) as usize, visibility(p), lit_byte(p));
        assert!(b < 256 && (b as f32 / 255.0 - v).abs() < lit[k], "{p}: {b}");
        let again = packed_byte(b);
        assert!((visibility(again) - v).abs() < back[k], "{p}: {again}");
        // (The tracers count class 2 as 3. A nearly dark class 1 has no byte of its own.)
        let class = match k {
            0 => 0,
            1 if v * 255.0 >= 7.0 => 1,
            _ => 3,
        };
        assert_eq!(again & 3, class, "{p}");
    }
    assert_eq!([0, 1, 2, 3].map(lit_byte), [1, 0, 0, 0]);
    assert_eq!([252, 253, 254, 255].map(lit_byte), [253, 251, 255, 255]);
}

/// The file the programs include, for every byte.
#[test]
fn the_card_comes_to_the_same_bytes() {
    let shared = include_str!("../../../../../pack/shaders/replace/shadow_atlas_byte.hlsli");
    let source = format!(
        "#define CLANCY_NATIVE_PLAIN_LAMPS
        {shared}
        RWByteAddressBuffer said : register(u0, space2);
        [numthreads(64, 1, 1)] void main(uint3 at : SV_DispatchThreadID) {{ said.Store2(at.x * 8u, uint2(lit_byte(at.x), packed_byte(at.x))); }}"
    );
    let (Some(gpu), Some(code)) = (Gpu::get(), compiled("cs_6_6", &source)) else { return };
    let buffer = |bytes| committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    // (The root view and the table want something to read, which the program does not.)
    let (root, said) = (buffer(65536), buffer(256 * 8));
    // SAFETY: a list that is being recorded.
    launch(&gpu, &code, [0; 8], &root, [&[&root], &[&said]], |l| unsafe { l.Dispatch(4, 1, 1) });
    let said = gpu.read_buffer(&said, 0, 256 * 8);
    for (n, both) in (0u32..).zip(said.as_chunks::<8>().0) {
        assert_eq!(u64::from_le_bytes(*both), u64::from(lit_byte(n)) | u64::from(packed_byte(n)) << 32, "{n}");
    }
}

/// All seven, or none of them; and the preparation before play is another one then.
#[test]
fn the_programs_of_the_atlas_go_together() {
    for (hash, forms) in LAMPS {
        assert_ne!(declared(forms[0]), declared(forms[1]), "{hash:016x}: which of the two a pack has cannot be told");
        for form in forms {
            assert!(on(all(false, true), hash, Stage::Compute, form).is_some() && on(all(false, false), hash, Stage::Compute, form).is_none(), "{hash:016x}");
        }
        // (A pack for a card that traces no rays gets the form without.)
        let traced = hash != 0xb1eb_5db3_61c1_0621 && hash != 0xc078_2359_1d4c_66c0;
        assert_eq!(forms.iter().map(|form| traces(form)).collect::<Vec<_>>(), [traced, false], "{hash:016x}");
    }
    assert_ne!(named_by(all(false, true)), named_by(all(false, false)));
    assert_eq!([None, Some(""), Some("1"), Some("0"), Some(" Off ")].map(is_off), [false, false, false, true, true]);
}

/// A player's pack has all seven as these bind them.
#[test]
#[ignore = "needs a pack (`CLANCY_NATIVE_TEST_PACK=<file>`)"]
fn a_players_pack_gets_all_of_them() {
    let pack = super::super::pack::Pack::open(&super::super::pack::tests::real()).unwrap();
    for (hash, forms) in LAMPS {
        let code = pack.program(hash, Stage::Compute).unwrap().code;
        assert!(forms.iter().any(|form| *form == &code[..]), "{hash:016x} is the pack's own");
        assert!(pack.own(hash, Stage::Compute, &code).is_some(), "{hash:016x} has nothing to go back to");
    }
}

/// The least, the greatest and the sums over a tile's lanes (`trace_shadow_rays.hlsli`), with the waves' lanes shared between two tiles and between four,
/// and some lanes gone before.
#[test]
fn a_tiles_figures_are_of_all_its_lanes_and_of_no_others() {
    const GROUPS: usize = 64;
    let shared = include_str!("../../../../../pack/shaders/replace/trace_shadow_rays.hlsli");
    let shared = &shared[shared.find("uint2 shadow_rays_tile_range(").unwrap()..shared.find("#include \"view_heap_layout.hlsli\"").unwrap()];
    let mut dice = 0x2545_f491u32;
    let mut roll = |n: u32| {
        dice ^= dice << 13;
        dice ^= dice >> 17;
        dice ^= dice << 5;
        dice % n
    };
    // Each lane's least and greatest, what it adds, and whether it is gone by then.
    let given: Vec<[u32; 4]> = (0..GROUPS * 32).map(|_| [roll(256), roll(256), roll(1 << 23), u32::from(roll(5) == 0)]).collect();
    for tiles in [2usize, 4] {
        let source = format!(
            "{shared}
            ByteAddressBuffer given : register(t0, space2);
            RWByteAddressBuffer said : register(u0, space2);
            [WaveSize(32)] [numthreads(32, 1, 1)] void main(uint3 at : SV_DispatchThreadID) {{
                uint4 own = given.Load4(at.x * 16u);
                if (own.w != 0u) return;
                uint tile = (at.x >> 2u) & {}u;
                uint2 range = shadow_rays_tile_range(own.x, own.y, tile, {tiles}u);
                said.Store4(at.x * 16u, uint4(range, shadow_rays_tile_sums(own.zy, tile, {tiles}u)));
            }}",
            tiles - 1
        );
        let (Some(gpu), Some(code)) = (Gpu::get(), compiled("cs_6_6", &source)) else { return };
        let bytes = (given.len() * 16) as u64;
        let buffer = |bytes| committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let (root, read, said) = (buffer(65536), buffer(bytes), buffer(bytes));
        gpu.write_buffer(&read, 0, &given.iter().flatten().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>());
        // SAFETY: a list that is being recorded.
        launch(&gpu, &code, [0; 8], &root, [&[&read], &[&said]], |l| unsafe { l.Dispatch(GROUPS as u32, 1, 1) });
        let said = gpu.read_buffer(&said, 0, bytes);
        let said: Vec<u32> = said.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect();
        for (n, own) in given.iter().enumerate().filter(|(_, own)| own[3] == 0) {
            let of = |n: usize| (n / 32, n / 4 % tiles);
            let all: Vec<&[u32; 4]> = given.iter().enumerate().filter(|(k, o)| of(*k) == of(n) && o[3] == 0).map(|(_, o)| o).collect();
            let want = [
                all.iter().map(|o| o[0]).min().unwrap(),
                all.iter().map(|o| o[1]).max().unwrap(),
                all.iter().map(|o| o[2]).sum(),
                all.iter().map(|o| o[1]).sum(),
            ];
            assert_eq!(said[n * 4..][..4], want, "{tiles} tiles, lane {n}: {own:?}");
        }
    }
}
