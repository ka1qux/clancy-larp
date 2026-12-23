//! Tests on a synthetic DLL: a PE32+ with a resource tree holding a weight map of made-up
//! records, run through the whole path (PE, resources, records, plans, packing, sums). The real
//! `nvngx_dlssnr.dll` is not in the tree: `the_players_dll_makes_the_tested_models` takes one from
//! `CLANCY_TEST_DLSSNR` (ignored by default).

use super::*;

/// A weight map of `records` (name, payload): the layout the DLL's resource holds.
fn weight_map(records: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, payload) in records {
        body.extend_from_slice(&(name.len() as u64).to_le_bytes());
        body.extend_from_slice(name.as_bytes());
        let ndim = 2u64;
        let inner = 36 + payload.len() as u64 + 4 * ndim;
        body.extend_from_slice(&inner.to_le_bytes()); // outer size
        body.extend_from_slice(&inner.to_le_bytes()); // inner size
        body.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes()); // host device
        body.extend_from_slice(payload);
        body.extend_from_slice(&1u32.to_le_bytes()); // type id
        body.extend_from_slice(&0u32.to_le_bytes()); // layout id
        body.extend_from_slice(&ndim.to_le_bytes());
        body.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0]);
    }
    let mut map = ((body.len() + 8) as u64).to_le_bytes().to_vec();
    map.extend_from_slice(&body);
    map
}

/// A PE32+ whose one section `.rsrc` holds a resource tree: a root directory with one entry named
/// `resource`, a subdirectory with one numbered entry, and its data, `data`.
fn synthetic_dll(resource: &str, data: &[u8]) -> Vec<u8> {
    const RAW: usize = 0x200;
    const VA: u32 = 0x1000;
    // The tree, offsets relative to its start.
    let mut tree = vec![0u8; 0x60];
    let dir = |tree: &mut Vec<u8>, at: usize, named: u16, ids: u16| {
        tree[at + 12..at + 14].copy_from_slice(&named.to_le_bytes());
        tree[at + 14..at + 16].copy_from_slice(&ids.to_le_bytes());
    };
    // Root at 0: one named entry -> subdirectory at 0x18.
    dir(&mut tree, 0, 1, 0);
    let name_at = 0x40u32;
    tree[16..20].copy_from_slice(&(0x8000_0000 | name_at).to_le_bytes());
    tree[20..24].copy_from_slice(&(0x8000_0000u32 | 0x18).to_le_bytes());
    // Subdirectory at 0x18: one id entry -> data entry at 0x30.
    dir(&mut tree, 0x18, 0, 1);
    tree[0x18 + 16..0x18 + 20].copy_from_slice(&1u32.to_le_bytes());
    tree[0x18 + 20..0x18 + 24].copy_from_slice(&0x30u32.to_le_bytes());
    // The name.
    let mut name = (resource.len() as u16).to_le_bytes().to_vec();
    for c in resource.encode_utf16() {
        name.extend_from_slice(&c.to_le_bytes());
    }
    tree.truncate(name_at as usize);
    tree.extend_from_slice(&name);
    while !tree.len().is_multiple_of(16) {
        tree.push(0);
    }
    let data_at = tree.len();
    tree.extend_from_slice(data);
    // The data entry at 0x30: RVA, size, code page, reserved.
    tree[0x30..0x34].copy_from_slice(&(VA + data_at as u32).to_le_bytes());
    tree[0x34..0x38].copy_from_slice(&(data.len() as u32).to_le_bytes());

    let mut pe = vec![0u8; RAW];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    pe[0x40..0x44].copy_from_slice(b"PE\0\0");
    pe[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[0x46..0x48].copy_from_slice(&1u16.to_le_bytes()); // sections
    pe[0x54..0x56].copy_from_slice(&240u16.to_le_bytes()); // optional header size
    let opt = 0x58;
    pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
    pe[opt + 128..opt + 132].copy_from_slice(&VA.to_le_bytes());
    pe[opt + 132..opt + 136].copy_from_slice(&(tree.len() as u32).to_le_bytes());
    let sec = opt + 240;
    pe[sec..sec + 5].copy_from_slice(b".rsrc");
    pe[sec + 8..sec + 12].copy_from_slice(&(tree.len() as u32).to_le_bytes());
    pe[sec + 12..sec + 16].copy_from_slice(&VA.to_le_bytes());
    pe[sec + 16..sec + 20].copy_from_slice(&(tree.len() as u32).to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&(RAW as u32).to_le_bytes());
    pe.extend_from_slice(&tree);
    pe
}

/// A payload of `n` bytes with no e4m3 NaN (0x7f, 0xff) in it, each byte telling its place.
fn payload(n: usize, seed: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + seed) % 0x7e) as u8).collect()
}

const PRE: usize = 21696;
const POST: usize = 21808;
/// A fused Swin layer of 32 channels, one head: the region law's total.
const SWIN32: usize = 4096 + 4096 + 96 + 3072 + 8192 + 16 + 1024 + 80;

const TYPES: &[&str] = &["CCTinlayoutFusedPreBlockSwin1H", "CCTinlayoutFusedSwin1H", "CCTinlayoutFusedPostBlockSwin1H"];
const LAYERS: &[Layer] = &[
    Layer { block: 0, layer: 0, kind: 0, inputs: 3, outputs: 32 },
    Layer { block: 1, layer: 0, kind: 1, inputs: 32, outputs: 32 },
    Layer { block: 2, layer: 0, kind: 2, inputs: 32, outputs: 3 },
];

fn records() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("block0.layer0.layer", payload(PRE, 1)),
        ("block1.layer0.layer", payload(SWIN32, 2)),
        ("block2.layer0.layer", payload(POST, 3)),
        ("other_weights", payload(100, 4)),
    ]
}

/// The entries the test packs, with the sums of what each must hold, worked out here apart from
/// the plans: raw entries are slices of their record.
fn expected() -> Vec<(&'static str, Vec<u8>)> {
    let r = records();
    let swin = &r[1].1;
    vec![
        ("inventory/weights/other_weights.bin", r[3].1.clone()),
        ("inventory/weights/block1.layer0.layer.bin", swin.clone()),
        ("unpacked/block1.layer0.layer.residual_scale.bin", swin[8192..8288].to_vec()),
        ("unpacked/block1.layer0.layer.attn_pos_bias.bin", swin[11360..19552].to_vec()),
        ("unpacked/block1.layer0.layer.attn_residual_scale.bin", swin[SWIN32 - 80..].to_vec()),
        ("unpacked-preblock/block0.layer0.layer.input_lift.bin", r[0].1[8208..9232].to_vec()),
        ("unpacked-postblock/block2.layer0.layer.skip_gain.bin", r[2].1[8336..8400].to_vec()),
    ]
}

fn leaked(entries: Vec<(&'static str, String)>) -> &'static [Entry] {
    Box::leak(entries.into_iter().map(|(name, sha256)| Entry { name, sha256: Box::leak(sha256.into_boxed_str()) }).collect())
}

fn test_tables(entries: &'static [Entry]) -> Tables {
    Tables { types: TYPES, layers: LAYERS, entries, post_block: "block2.layer0.layer" }
}

fn dll() -> Vec<u8> {
    synthetic_dll("WEIGHTS_HT", &weight_map(&records()))
}

#[test]
fn a_synthetic_dll_makes_its_model_file() {
    let want = expected();
    let entries = leaked(want.iter().map(|(n, d)| (*n, sha256_hex(d))).collect());
    let file = build_with(&dll(), Network::SilverAardwold, &test_tables(entries)).expect("a model");
    assert!(is_model_file(&file));
    assert_eq!(&file[0..8], b"NRMODEL1");
    assert_eq!(u32::from_le_bytes(file[8..12].try_into().unwrap()) as usize, want.len());
    // Each entry where the index says, holding what it must.
    let mut p = 16;
    for (name, data) in &want {
        let len = u32::from_le_bytes(file[p..p + 4].try_into().unwrap()) as usize;
        assert_eq!(&file[p + 4..p + 4 + len], name.as_bytes());
        p += 4 + len;
        let off = u64::from_le_bytes(file[p..p + 8].try_into().unwrap()) as usize;
        let size = u64::from_le_bytes(file[p + 8..p + 16].try_into().unwrap()) as usize;
        p += 16;
        assert_eq!(off % 256, 0, "{name} on a 256-byte boundary");
        assert_eq!(&file[off..off + size], &data[..], "{name}");
    }
    // A truncated copy is not a model file.
    assert!(!is_model_file(&file[..file.len() - 1]));
    assert!(!is_model_file(b"NRMODEL1"));
}

#[test]
fn one_entry_that_differs_and_nothing_is_made() {
    let want = expected();
    let mut sums: Vec<_> = want.iter().map(|(n, d)| (*n, sha256_hex(d))).collect();
    sums[3].1 = "0".repeat(64);
    let err = build_with(&dll(), Network::SilverAardwold, &test_tables(leaked(sums))).unwrap_err();
    assert!(err.to_string().contains("1 weight files differ"), "{err}");
    assert!(err.to_string().contains("attn_pos_bias"), "{err}");
}

#[test]
fn an_entry_no_plan_makes_is_missing() {
    let entries = leaked(vec![("unpacked/nothing.bin", "0".repeat(64))]);
    let err = build_with(&dll(), Network::SilverAardwold, &test_tables(entries)).unwrap_err();
    assert!(err.to_string().contains("missing unpacked/nothing.bin"), "{err}");
}

#[test]
fn the_weights_are_looked_for_under_the_networks_own_resource() {
    let entries = leaked(vec![]);
    let err = build_with(&dll(), Network::SmallFp8, &test_tables(entries)).unwrap_err();
    assert!(err.to_string().contains("expected exactly one WEIGHTS_CC_SMALL_FP8 resource"), "{err}");
}

#[test]
fn a_damaged_weight_map_is_refused() {
    let mut map = weight_map(&records());
    map[0] ^= 1; // its size
    let err = build_with(&synthetic_dll("WEIGHTS_HT", &map), Network::SilverAardwold, &test_tables(leaked(vec![]))).unwrap_err();
    assert!(err.to_string().contains("weight map size mismatch"), "{err}");
    // A name that would be a path.
    let map = weight_map(&[("../evil", vec![1, 2, 3])]);
    let err = build_with(&synthetic_dll("WEIGHTS_HT", &map), Network::SilverAardwold, &test_tables(leaked(vec![]))).unwrap_err();
    assert!(err.to_string().contains("unsafe extraction name"), "{err}");
    // Not a PE, and a zip.
    let err = build(b"PK\x03\x04 a zip", Network::SilverAardwold).unwrap_err();
    assert!(err.to_string().contains("This is a zip"), "{err}");
    assert!(build(b"nothing", Network::SilverAardwold).is_err());
}

#[test]
fn a_layer_the_descriptor_lacks_stops_it() {
    let mut r = records();
    r.push(("block9.layer0.layer", payload(10, 5)));
    let dll = synthetic_dll("WEIGHTS_HT", &weight_map(&r));
    let err = build_with(&dll, Network::SilverAardwold, &test_tables(leaked(vec![]))).unwrap_err();
    assert!(err.to_string().contains("descriptor has no layer block9.layer0"), "{err}");
}

#[test]
fn block_and_layer_names() {
    assert_eq!(parse_block_layer("block12.layer3.layer"), Some((Some(12), Some(3))));
    assert_eq!(parse_block_layer("block012.layer0.layer"), Some((Some(12), Some(0))));
    assert_eq!(parse_block_layer("block99999999999.layer0.layer"), Some((None, Some(0))));
    for no in ["block.layer0.layer", "block1.layer.layer", "block1.layer0.layerx", "xblock1.layer0.layer", "block1.layer0"] {
        assert_eq!(parse_block_layer(no), None, "{no}");
    }
}

/// Every output byte comes from one source byte, no two from the same one, all within `range`.
fn is_bijection(p: &Producer<'_>, range: std::ops::Range<usize>) {
    let mut out = vec![false; p.size()];
    let mut src = vec![false; range.len()];
    p.map(|o, s| {
        assert!(!out[o], "output {o} written twice");
        out[o] = true;
        assert!(range.contains(&s), "source {s} outside {range:?}");
        assert!(!src[s - range.start], "source {s} read twice");
        src[s - range.start] = true;
    });
    assert!(out.iter().all(|&w| w), "an output byte left unwritten");
}

#[test]
fn the_matrix_layouts_move_every_byte_once() {
    let blob = vec![0u8; 3 * 1024 * 1024 + 128 + 4096];
    // Slices of 16 x 32, at an offset.
    is_bijection(&slice_deswizzle(&blob, 512, 64, 96, "t").unwrap(), 512..512 + 64 * 96);
    // The fused Swin tiles, grouped by `inner` (here the expand of a 32-channel layer).
    is_bijection(&swin_deswizzle(&blob, 0, 128, 32, 8, "t").unwrap(), 0..128 * 32);
    is_bijection(&swin_deswizzle(&blob, 4096, 32, 128, 2, "t").unwrap(), 4096..4096 + 32 * 128);
    // The ViT QKV's three matrices, each a third of the record past its header.
    for which in 0..3 {
        let p = Producer { which, ..Producer::new(Op::VitQkv, &blob) };
        let mut seen = std::collections::HashSet::new();
        p.map(|_, s| {
            assert!((128..128 + 3 * 1024 * 1024).contains(&s));
            assert!(seen.insert(s), "source {s} read twice");
        });
        assert_eq!(seen.len(), 1024 * 1024);
    }
    // The out projection: 1024 bytes from 1024.
    let p = Producer { op: Op::PostOutProject, ..copy_of(&blob, 100, 1124).unwrap() };
    is_bijection(&p, 100..1124);
}

#[test]
fn the_slice_layout_is_the_fragment_order() {
    // A 16 x 32 slice: k pairs within a lane, four lanes a row, the second 8 rows half a lane on.
    let blob: Vec<u8> = (0..512).map(|i| (i % 251) as u8).collect();
    let out = slice_deswizzle(&blob, 0, 16, 32, "t").unwrap().produce();
    let at = |n: usize, k: usize| out[n * 32 + k];
    assert_eq!(at(0, 0), blob[0]);
    assert_eq!(at(0, 1), blob[1]);
    assert_eq!(at(0, 2), blob[16]); // the next lane
    assert_eq!(at(0, 8), blob[2]);
    assert_eq!(at(1, 0), blob[64]); // lane 4
    assert_eq!(at(8, 0), blob[8]); // the second half of lane 0
}

#[test]
fn a_matrix_past_its_record_is_refused() {
    let blob = vec![0u8; 1000];
    assert!(slice_deswizzle(&blob, 0, 32, 32, "t").is_err());
    assert!(swin_deswizzle(&blob, 0, 32, 32, 2, "t").is_err());
    assert!(swin_deswizzle(&blob, 0, 32, 32, 0, "t").is_err(), "zero inner tiles");
    assert!(copy_of(&blob, -1, 4).is_err());
}

#[test]
fn the_versions_go_by_their_sums() {
    assert_eq!(DllVersion::of_sha256(DLL_310_9_16_SHA256), Some(DllVersion::V310_9_16));
    assert_eq!(DllVersion::of_sha256(&DLL_310_8_0_SHA256.to_uppercase()), Some(DllVersion::V310_8_0));
    assert_eq!(DllVersion::of_sha256(&"0".repeat(64)), None);
    assert_eq!(DllVersion::V310_9_16.networks(), &[Network::SilverAardwold, Network::SmallFp8]);
    assert_eq!(DllVersion::V310_8_0.networks(), &[Network::SilverAardwold]);
}

#[test]
fn another_file_is_not_taken() {
    let dir = std::env::temp_dir().join(format!("clancy-nrmodel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("nvngx_dlssnr.dll");
    std::fs::write(&path, dll()).unwrap();
    let err = make_models(&path, &dir).unwrap_err();
    assert!(err.to_string().contains("not nvngx_dlssnr.dll 310.9.16 or 310.8.0"), "{err}");
    assert!(make_models(&path, &dir.join("nowhere")).is_err());
    std::fs::write(&path, b"PK\x03\x04zip").unwrap();
    assert!(make_models(&path, &dir).unwrap_err().to_string().contains("zip"));
    assert!(!dir.join("CC_SILVER_AARDWOLD.bin").exists() && !dir.join("CC_SILVER_AARDWOLD.bin.tmp").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_networks_tables_hold_together() {
    for network in [Network::SilverAardwold, Network::SmallFp8] {
        let t = network.tables();
        let layers = Layers::new(&t);
        assert!(t.layers.iter().all(|l| l.kind < t.types.len()));
        let mut names = std::collections::HashSet::new();
        for e in t.entries {
            assert!(names.insert(e.name), "{} twice", e.name);
            assert_eq!(e.sha256.len(), 64);
            assert!(e.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
        }
        assert!(layers.at(parse_block_layer(t.post_block).unwrap()).is_ok(), "{network:?}: no last block");
        assert!(layers.at((Some(0), Some(0))).is_ok(), "{network:?}: no first block");
    }
    assert_eq!(Network::SilverAardwold.tables().entries.len(), 599);
    assert_eq!(Network::SmallFp8.tables().entries.len(), 255);
}

#[test]
fn sha256_of_a_known_text() {
    assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

/// With the player's own `nvngx_dlssnr.dll` (`CLANCY_TEST_DLSSNR=<path>`): the models it holds,
/// every entry matching the tested model's sums.
#[test]
#[ignore = "needs nvngx_dlssnr.dll 310.9.16 or 310.8.0 in CLANCY_TEST_DLSSNR"]
fn the_players_dll_makes_the_tested_models() {
    let dll = std::path::PathBuf::from(std::env::var_os("CLANCY_TEST_DLSSNR").expect("CLANCY_TEST_DLSSNR"));
    let dir = std::env::temp_dir().join(format!("clancy-nrmodel-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let made = make_models(&dll, &dir).expect("models");
    for path in &made {
        let data = std::fs::read(path).unwrap();
        assert!(is_model_file(&data), "{}", path.display());
        eprintln!("{}: {} bytes, SHA-256 {}", path.display(), data.len(), sha256_hex(&data));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_tree_of_shared_directories_is_bounded() {
    // Eight levels, each a directory of 16 entries all naming the next level's one directory:
    // 16^8 paths in 4 KB.
    const LEVELS: usize = 8;
    const STEP: usize = 0x100;
    let mut tree = vec![0u8; STEP * (LEVELS + 1)];
    for level in 0..LEVELS {
        let at = level * STEP;
        tree[at + 14..at + 16].copy_from_slice(&16u16.to_le_bytes());
        let next = if level + 1 < LEVELS { 0x8000_0000u32 | ((level + 1) * STEP) as u32 } else { (LEVELS * STEP) as u32 };
        for i in 0..16 {
            let e = at + 16 + 8 * i;
            tree[e..e + 4].copy_from_slice(&(i as u32).to_le_bytes());
            tree[e + 4..e + 8].copy_from_slice(&next.to_le_bytes());
        }
    }
    // The one data entry: 4 bytes at RVA 0x1000.
    let d = LEVELS * STEP;
    tree[d..d + 4].copy_from_slice(&0x1000u32.to_le_bytes());
    tree[d + 4..d + 8].copy_from_slice(&4u32.to_le_bytes());
    let len = tree.len() as u64;
    let pe = Pe { data: &tree, sections: vec![Section { rva: 0x1000, file_offset: 0, file_size: len }], resource_rva: 0x1000, resource_size: len };
    let started = std::time::Instant::now();
    let err = pe.resources("WEIGHTS_HT").unwrap_err();
    assert!(err.to_string().contains("too many entries"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

/// A CUDA ELF header whose section table, `count` entries, is `shoff` bytes past its start.
fn elf_header(shoff: u64, count: u16) -> [u8; 64] {
    let mut h = [0u8; 64];
    h[..6].copy_from_slice(b"\x7fELF\x02\x01");
    h[18..20].copy_from_slice(&190u16.to_le_bytes());
    h[40..48].copy_from_slice(&shoff.to_le_bytes());
    h[58..60].copy_from_slice(&64u16.to_le_bytes());
    h[60..62].copy_from_slice(&count.to_le_bytes());
    h
}

/// A section of no bytes whose name is `name` bytes into the names.
fn elf_section(name: u32) -> [u8; 64] {
    let mut s = [0u8; 64];
    s[..4].copy_from_slice(&name.to_le_bytes());
    s[4..8].copy_from_slice(&8u32.to_le_bytes());
    s
}

/// One ELF of `count` sections, each with a name of its own; the first holds the names.
fn whole_elf(count: u16) -> Vec<u8> {
    let names: Vec<u8> = (0..count).flat_map(|i| format!(".text.{i:05}\0").into_bytes()).collect();
    let mut elf = elf_header(64, count).to_vec();
    for i in 0..u32::from(count) {
        elf.extend_from_slice(&elf_section(i * 12));
    }
    elf[64 + 24..64 + 32].copy_from_slice(&(64 + 64 * u64::from(count)).to_le_bytes());
    elf[64 + 32..64 + 40].copy_from_slice(&(names.len() as u64).to_le_bytes());
    elf.extend_from_slice(&names);
    elf
}

#[test]
fn whole_cuda_elfs_pass_however_many() {
    // Nothing but ELFs, end to end: the tightest a real file could be.
    check_cuda_elfs(&whole_elf(300).repeat(200)).unwrap();
    let mut cut = whole_elf(300);
    cut.pop();
    assert!(check_cuda_elfs(&cut).is_err());
}

#[test]
fn forged_cuda_elfs_that_share_a_table_are_bounded() {
    // 50,000 headers all naming one table of 65,535 sections: 3 billion sections in 7 MB.
    const HEADERS: usize = 50_000;
    let table = HEADERS * 64;
    let names = table + 65_535 * 64;
    let mut data = Vec::with_capacity(names + 64);
    for i in 0..HEADERS {
        data.extend_from_slice(&elf_header((table - i * 64) as u64, u16::MAX));
    }
    for _ in 0..u16::MAX {
        data.extend_from_slice(&elf_section(0));
    }
    // The names are each header's own 64 bytes: the first ends at its first zero.
    data[table + 32..table + 40].copy_from_slice(&64u64.to_le_bytes());
    let started = std::time::Instant::now();
    let err = check_cuda_elfs(&data).unwrap_err();
    assert!(err.to_string().contains("larger than the file"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn forged_cuda_elf_sections_that_share_a_name_are_bounded() {
    // 65,535 sections all naming one name of 1 MB: 64 GB of names in 5 MB.
    let (count, long) = (u16::MAX, 1usize << 20);
    let mut data = elf_header(64, count).to_vec();
    for _ in 0..count {
        data.extend_from_slice(&elf_section(0));
    }
    let names = data.len() as u64;
    data[64 + 24..64 + 32].copy_from_slice(&names.to_le_bytes());
    data[64 + 32..64 + 40].copy_from_slice(&(long as u64 + 1).to_le_bytes());
    data.resize(data.len() + long, b'a');
    data.push(0);
    let started = std::time::Instant::now();
    let err = check_cuda_elfs(&data).unwrap_err();
    assert!(err.to_string().contains("larger than the file"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn a_tree_whose_entries_share_one_long_name_is_bounded() {
    // 60,000 entries all naming one name of 60,000 characters: 3.6 billion characters in 600 KB.
    const N: u16 = 60_000;
    let leaf = 16 + 8 * usize::from(N);
    let name = leaf + 16;
    let mut tree = vec![0u8; name + 2 + 2 * usize::from(N)];
    tree[12..14].copy_from_slice(&N.to_le_bytes());
    for i in 0..usize::from(N) {
        let e = 16 + 8 * i;
        tree[e..e + 4].copy_from_slice(&(0x8000_0000 | name as u32).to_le_bytes());
        tree[e + 4..e + 8].copy_from_slice(&(leaf as u32).to_le_bytes());
    }
    tree[leaf..leaf + 4].copy_from_slice(&0x1000u32.to_le_bytes());
    tree[name..name + 2].copy_from_slice(&N.to_le_bytes());
    let len = tree.len() as u64;
    let pe = Pe { data: &tree, sections: vec![Section { rva: 0x1000, file_offset: 0, file_size: len }], resource_rva: 0x1000, resource_size: len };
    let err = pe.resources("WEIGHTS_HT").unwrap_err();
    assert!(err.to_string().contains("too many entries"), "{err}");
}

#[test]
fn a_map_of_too_many_weight_records_is_refused() {
    let names: Vec<String> = (0..=MOST_RECORDS).map(|i| format!("r{i}")).collect();
    let most: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![1u8])).collect();
    assert_eq!(parse_weights(&weight_map(&most[..MOST_RECORDS])).unwrap().len(), MOST_RECORDS);
    let err = parse_weights(&weight_map(&most)).err().unwrap();
    assert!(err.to_string().contains("too many weight records"), "{err}");
}

/// Every cut of a good DLL, and every one of its header bytes changed: an error, never a panic, and
/// nothing taken by content.
#[test]
fn a_truncated_or_damaged_pe_is_refused_without_a_panic() {
    let want = expected();
    let tables = test_tables(leaked(want.iter().map(|(n, d)| (*n, sha256_hex(d))).collect()));
    let good = dll();
    assert!(build_with(&good, Network::SilverAardwold, &tables).is_ok());
    for len in (0..good.len()).step_by(7).chain([1, 2, 63, 64, 0x3c, 0x40, good.len() - 1]) {
        assert!(build_with(&good[..len], Network::SilverAardwold, &tables).is_err(), "cut at {len}");
        assert!(models_by_content(&good[..len]).is_err(), "cut at {len}");
    }
    for at in 0..0x400.min(good.len()) {
        for v in [0x00, 0xff, 0x7f, 0x80] {
            let mut bad = good.clone();
            bad[at] = v;
            let _ = build_with(&bad, Network::SilverAardwold, &tables);
            assert!(models_by_content(&bad).is_err(), "byte {at:#x} = {v:#x}");
        }
    }
}

/// Headers whose fields point anywhere (past the end, at themselves, at the largest values): refused.
#[test]
fn a_pe_whose_fields_point_anywhere_is_refused() {
    let mut mz = vec![0u8; 0x200];
    mz[0..2].copy_from_slice(b"MZ");
    for lfanew in [0u32, 0x3c, 0x1fc, 0x200, u32::MAX, 0x8000_0000] {
        let mut d = mz.clone();
        d[0x3c..0x40].copy_from_slice(&lfanew.to_le_bytes());
        if (lfanew as usize) + 4 <= d.len() {
            d[lfanew as usize..lfanew as usize + 4].copy_from_slice(b"PE\0\0");
        }
        assert!(models_by_content(&d).is_err(), "e_lfanew {lfanew:#x}");
    }
    assert!(models_by_content(b"").is_err());
    assert!(models_by_content(b"MZ").is_err());
    assert!(models_by_content(b"PK\x03\x04zip").unwrap_err().to_string().contains("zip"));
    assert!(models_by_content(&vec![0xffu8; 1 << 16]).is_err());
}

/// A DLL whose weights are not the tested model's: no model by content, and no file written.
#[test]
fn another_dll_makes_no_model_by_content() {
    let dir = std::env::temp_dir().join(format!("clancy-nrmodel-content-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("nvngx_dlssnr.dll");
    std::fs::write(&path, dll()).unwrap();
    assert!(make_models_by_content(&path, &dir).is_err());
    assert!(make_models_by_content(&path, &dir.join("nowhere")).is_err());
    assert!(!dir.join("CC_SILVER_AARDWOLD.bin").exists() && !dir.join("CC_SILVER_AARDWOLD.bin.tmp").exists());
    assert_eq!(Network::SilverAardwold.model_sha256(), Some(MODEL_SILVER_AARDWOLD_SHA256));
    assert_eq!(Network::SmallFp8.model_sha256(), None);
    assert_eq!(MODEL_SILVER_AARDWOLD_SHA256.len(), 64);
    assert!(MODEL_SILVER_AARDWOLD_SHA256.bytes().all(|c| c.is_ascii_hexdigit()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// With a copy of `nvngx_dlssnr.dll` whose own SHA-256 is not pinned (`CLANCY_TEST_DLSSNR_COPY=<path>`):
/// the model made by content is the tested one.
#[test]
#[ignore = "needs a copy of nvngx_dlssnr.dll in CLANCY_TEST_DLSSNR_COPY"]
fn a_changed_copy_makes_the_tested_model_by_content() {
    let dll = std::path::PathBuf::from(std::env::var_os("CLANCY_TEST_DLSSNR_COPY").expect("CLANCY_TEST_DLSSNR_COPY"));
    let data = std::fs::read(&dll).unwrap();
    let file = build(&data, Network::SilverAardwold).expect("every entry checks");
    eprintln!("CC_SILVER_AARDWOLD.bin: {} bytes, SHA-256 {}", file.len(), sha256_hex(&file));
    let made = models_by_content(&data).expect("the tested model");
    assert_eq!(made.len(), 1);
    assert!(is_model_file(&made[0].1));
}
