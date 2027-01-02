//! The shadow-mask atlas of the constant-cost local shadows is
//! written and read as `round(63 sqrt(v)) << 2 | min(class, 3)` by every
//! program of it, so that the tiled lighting's byte / 255 reads the
//! visibility. The translated writers' rules store the value above the class,
//! and no replacement of the atlas keeps the console's `class << 6 | value`.
//!
//! Here, not in `src/`: `emit/by_hash.rs` is among `clancy_native_shader::sources`, and
//! a test added to it would change the key of every kept translation. The rules are read
//! from the text of `emit/by_hash/code.rs`, whose table is the crate's own.

use std::path::Path;

/// The words of every rule of `code.rs` whose `fnv` is `fnv`, in table order.
fn rule_words(fnv: &str) -> Vec<u32> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/emit/by_hash/code.rs");
    let text = std::fs::read_to_string(path).unwrap();
    let mut words = Vec::new();
    for rule in text.split("Code {").skip(1) {
        if !rule.contains(&format!("fnv: {fnv},")) {
            continue;
        }
        let list = rule.split("words: &[").nth(1).unwrap();
        // Up to the list's `]`, past the comments (which name registers as `s[36:37]`).
        for line in list.lines().map(|l| l.split("//").next().unwrap().trim()) {
            let (line, end) = match line.split_once(']') {
                Some((line, _)) => (line, true),
                None => (line, false),
            };
            for word in line.split(',').map(str::trim).filter(|w| !w.is_empty()) {
                let hex = word.trim_start_matches("0x").replace('_', "");
                words.push(u32::from_str_radix(&hex, 16).unwrap());
            }
            if end {
                break;
            }
        }
    }
    assert!(!words.is_empty(), "no rule with fnv {fnv}");
    words
}

/// `words` in SP3 syntax.
fn text(words: &[u32]) -> Vec<String> {
    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.extend(0xBF81_0000u32.to_le_bytes()); // s_endpgm, so the decoder ends there
    let insts = clancy_native_shader::gfx10::decode(&bytes).unwrap();
    insts[..insts.len() - 1]
        .iter()
        .map(|i| i.text(false))
        .collect()
}

#[test]
fn translated_writers_keep_the_visibility_in_the_high_bits() {
    // e6ac855a4cddb16d (ScreenSpaceOnlyCheckerboard) shifts the value it
    // stores with class 0 and puts the value above the class in the one it
    // encodes.
    assert_eq!(
        text(&rule_words("0x342a_9848_c7dc_1377")),
        [
            "s_and_b32 s39, s80, exec_lo",
            "s_mov_b32 s36, exec_lo",
            "v_fma_f32 v9, lit(0x427c0000), v9, 0.5",
            "v_cvt_u32_f32 v5, v9",
            "v_lshlrev_b32 v5, 2, v5",
            "v_lshl_or_b32 v6, v6, 2, v7",
        ]
    );
    // The Checkerboard rule merges two `s_and_b32`: the title's words it
    // replaces decode as s0 = s80 & exec_lo, s36 = exec_lo, s39 = exec_lo & s0,
    // so s39 (and SCC, s39 != 0) is s80 & exec_lo, what the merged one computes.
    assert_eq!(
        text(&[0x8700_7E50, 0xBEA4_037E, 0x8727_007E]),
        [
            "s_and_b32 s0, s80, exec_lo",
            "s_mov_b32 s36, exec_lo",
            "s_and_b32 s39, exec_lo, s0",
        ]
    );
    // eb9a057a81d18c42 (ScreenSpaceOnlyFullRes) shifts the value it stores
    // with class 0, with the exec save it drops read from the one it keeps.
    assert_eq!(
        text(&rule_words("0x40c3_10aa_bce1_82f4")),
        [
            "s_mov_b64 s[36:37], exec",
            "v_fma_f32 v5, lit(0x427c0000), v5, 0.5",
            "v_cvt_u32_f32 v5, v5",
            "v_lshlrev_b32 v5, 2, v5",
            "s_mov_b64 exec, s[36:37]",
        ]
    );
}

/// What the two translated writers store for the lighting (`LAMP_BYTES` in `emit/by_hash.rs`) is our own programs' `lit_byte` of class 0 to within a step
/// of it, for every byte they pack; and no light and all of it are the same in both, or the tiles of one kind would stand out from the others'.
#[test]
fn translated_writers_give_the_lighting_its_own_byte() {
    // `lit_byte` of shaders/replace/shadow_atlas_byte.hlsli, class 0.
    let lit = |p: u32| 4 * (((p >> 2 & 63).pow(2) * 255 + 3969) / (4 * 3969)).min(63) + 1;
    let theirs = |p: u32| (p | 3).pow(2) >> 8 & !3 | 1;
    for p in 0..256 {
        let share = 255.0 * ((p >> 2) as f32 / 63.0).powi(2);
        assert!(theirs(p).abs_diff(lit(p)) <= 4 && (theirs(p) as f32 - share).abs() < 3.2, "{p}: {} for {}", theirs(p), lit(p));
        // (Of class 0 to the tracers, which begin anew from it.)
        assert!(theirs(p) % 4 == 1 && theirs(p) <= 253);
    }
    assert_eq!([0, 252].map(theirs), [0, 252].map(lit));
}

#[test]
fn replacements_keep_the_visibility_in_the_high_bits() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for hash in [
        "96ccb14ef981fd85",
        "0e64f14fae060d04",
        "002e93a6cc2aa355",
        "07c93bfb77fecebb",
        "dbdbf36298727135",
        "b1eb5db361c10621",
        "c07823591d4c66c0",
    ] {
        let text = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        let code: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        let stores = code.iter().filter(|l| l.contains("mad(63.0f")).count();
        let ours = code
            .iter()
            .filter(|l| l.contains("mad(63.0f") && l.contains("<< 2u) |"))
            .count();
        assert!(
            stores > 0 && stores == ours,
            "{hash}: {ours} of {stores} stores ours"
        );
        let class_at_6 = code.iter().any(|l| l.contains(">> 6u) & 3u"));
        assert!(!class_at_6, "{hash} reads the class at bit 6");
    }
}

fn replacement(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace").join(name)).unwrap()
}

/// One lane chooses a tile's entry in the atlas: the others read it from that lane, not from group memory that no
/// barrier has made theirs. And the tile's flags are written once, by that lane, after both waves of the group read them.
#[test]
fn every_lane_of_a_tile_has_the_tiles_entry_and_flags() {
    for (name, was) in [
        ("002e93a6cc2aa355", "_79[512u]"),
        ("dbdbf36298727135", "_77[512u]"),
        ("0e64f14fae060d04", "_91[_19578]"),
        ("96ccb14ef981fd85", "_92[_22651]"),
    ] {
        let text = replacement(&format!("{name}.compute.hlsl"));
        assert_eq!(text.matches("uint atlas_entry = shadow_rays_tile_entry(tile_entry, ").count(), 1, "{name}");
        assert!(!text.contains(was), "{name}");
    }
    let text = replacement("07c93bfb77fecebb.compute.hlsl");
    let writes: Vec<_> = text.lines().filter(|l| l.contains("heap_rwtex2d_float(") && l.contains("] = ")).collect();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(writes[0].contains("asfloat(tile_flags)"));
    assert!(!text.contains("[uint2(_274, _275)] = 0.0f.xxxx"), "the flags are cleared while the other wave reads them");
}

/// The filters keep the mean of nine values, which fits the byte; their sum does not.
#[test]
fn the_filters_of_nine_values_keep_their_mean() {
    for name in ["b1eb5db361c10621", "c07823591d4c66c0"] {
        assert_eq!(replacement(&format!("{name}.compute.hlsl")).matches(") * (1.0f / 9.0f);").count(), 1, "{name}");
    }
}

/// The masks of materials decode the specular colour as the game does: x^2 (2 - x^2).
#[test]
fn material_masks_square_the_specular_before_the_decode() {
    for name in ["f0c91b4d2578f5bf.compute.hlsl", "f0c91b4d2578f5bf.compute.rooted.hlsl"] {
        let text = replacement(name);
        assert_eq!(text.matches("specSq * (2.0f - specSq)").count(), 1, "{name}");
        assert!(!text.contains("(2.0f - gbSpec"), "{name}");
    }
}

/// One program left on the packed byte would light the tiles of the others wrong. (What the bytes are: `renewed/lamps.rs` in the native renderer.)
#[test]
fn replacements_give_the_lighting_its_own_byte() {
    let shared = replacement("shadow_atlas_byte.hlsli");
    // (program, stores in the lighting's atlas, reads of the history)
    for (hash, stores, reads) in [
        ("96ccb14ef981fd85", 4, 8),
        ("0e64f14fae060d04", 4, 4),
        ("002e93a6cc2aa355", 2, 2),
        ("dbdbf36298727135", 2, 2),
        ("07c93bfb77fecebb", 1, 1),
        ("b1eb5db361c10621", 2, 0),
        ("c07823591d4c66c0", 2, 0),
    ] {
        let text = replacement(&format!("{hash}.compute.hlsl"));
        let count = |word: &str| text.lines().filter(|l| !l.trim_start().starts_with("//") && l.contains(word)).count();
        assert_eq!((count("lit_byte("), count("packed_byte("), count("#include \"shadow_atlas_byte.hlsli\"")), (stores, reads, 1), "{hash}");
        // As many as it packs, so none is left out.
        assert_eq!(count("mad(63.0f"), stores, "{hash}");
        assert!(shared.contains(hash), "{hash}");
    }
}

/// The two that trace several tiles in a wave take a tile's least, greatest and sums from the wave itself, over as many tiles as the wave has: two
/// ranges and the sums. (What comes out: `renewed/lamps.rs` in the native renderer.)
#[test]
fn a_tiles_figures_are_the_waves_own() {
    for (name, tile, tiles) in [("0e64f14fae060d04", "_261", 2u32), ("96ccb14ef981fd85", "_237", 4)] {
        let text = replacement(&format!("{name}.compute.hlsl"));
        assert!(!text.contains("groupshared"), "{name}");
        assert!(text.contains("[WaveSize(32)]") && text.contains("[numthreads(32, 1, 1)]"), "{name}");
        let calls = |of: &str| text.lines().filter(|l| l.contains(of) && l.trim_end().ends_with(&format!(", {tile}, {tiles}u);"))).count();
        assert_eq!((calls("shadow_rays_tile_range("), calls("shadow_rays_tile_sums(")), (2, 1), "{name}");
        // The tiles the lanes are of, by the programs' own order of the lanes: that many, all as large.
        let mut lanes = vec![0; tiles as usize];
        for lane in 0..32u32 {
            let (x, y) = (lane % 8, lane / 8);
            let column = ((y << 2) & 4 | x & 1) + (x >> 1 & 2);
            lanes[(if tiles == 2 { column >> 2 } else { (column >> 2) + (y & 2) }) as usize] += 1;
        }
        assert_eq!(lanes, vec![32 / tiles; tiles as usize], "{name}");
    }
}


/// No program of two waves of 32 to a group has its half from a counter that all waves add to: AMD's driver can add to it twice.
/// (b8f3f7979d6bbc50 has 32 waves to a group, and goes by the remainder, so that it stays within its memory.)
#[test]
fn no_wave_counts_for_its_half_of_the_group() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let counts: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "hlsl") && std::fs::read_to_string(p).unwrap().contains("(WaveGetLaneIndex() == 0u) ? 32u : 0u"))
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_owned()).collect();
    assert_eq!(counts, ["b8f3f7979d6bbc50.compute.hlsl"]);
}
