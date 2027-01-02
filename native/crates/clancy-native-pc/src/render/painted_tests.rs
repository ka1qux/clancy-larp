//! What [`super::super::painted`] reads of a draw, and what a draw paints while a picture is on its way.
use super::super::super::files::Landing;
use super::super::super::files_tiles::{self as tiles, tests as tiled};
use super::super::super::handles::{Kind, Range};
use super::super::super::desc::Stage;
use super::super::super::pack::Pack;
use super::super::super::{records, rootsig};
use super::super::painted::*;
use super::{ARENA, Data, Desk, Duration, HIGH, PIXEL, TARGET, VERTEX, api, compiled, put, COMPUTE, Object, READS_PICTURE, RESULTS, ROOT_UAV};
use crate::render::recorder::{Name, Pipe, Relaxed, Says, TITLE, Work, at, block, engine};

fn constants(records: u32, first: u32, end: u32) -> [u32; CONSTANTS] {
    let mut c = [0; CONSTANTS];
    (c[RECORDS], c[FIRST], c[END]) = (records, first, end);
    c
}

#[test]
fn a_draw_names_what_lies_underneath_and_the_pictures_of_its_layers() {
    let layer = |n: u32| {
        let mut w = [0xffff_ffff; LAYER];
        (0..PICTURES as u32).for_each(|p| w[4 * p as usize] = 0xf800_0000 | (1000 * (n + 1) + p));
        Some(w)
    };
    let of = |n: u32| (0..5).map(move |p| 1000 * (n + 1) + p);
    let mut c = constants(9, 2, 4);
    (c[8], c[24], c[9]) = (7, 0x0800_0005, 77);
    // (The one behind the last may be its mask.)
    let all = pictures(&c, layer).unwrap();
    assert_eq!((all.slots, all.layers, all.blank), ([5, 7].into_iter().chain(of(2)).chain(of(3)).chain(of(4)).collect(), 3, 0));
    // None behind the last there is; none at all; and no more than the program goes through.
    assert_eq!(pictures(&constants(4, 2, 4), layer).unwrap().slots, of(2).chain(of(3)).collect::<Vec<_>>());
    assert_eq!(pictures(&constants(4, 4, 4), layer).unwrap().slots, [0u32; 0]);
    assert_eq!(pictures(&constants(u32::MAX, 0, u32::MAX), |_| Some([0; LAYER])), Some(Painted { slots: vec![], layers: 129, blank: 129 }));
    // A number past the title's slots is none, and a record nobody can read is told.
    assert_eq!(pictures(&constants(1, 0, 1), |_| Some([TITLE; LAYER])).unwrap().slots, [0u32; 0]);
    assert_eq!(pictures(&constants(1, 0, 1), |_| None), None);
}

/// Covers everything, whatever it is given.
const COVERS: &str = "
    float4 main(uint n : SV_VertexID) : SV_Position { return float4(n == 1 ? 3 : -1, n == 2 ? -3 : 1, 0, 1); }";
/// As the game's programs do it: the first layer's first picture, by its number.
const PAINTS: &str = "
    cbuffer C : register(b128, space1) { uint4 c[8]; };
    ByteAddressBuffer layers : register(t0, space2);
    float4 main(float4 at : SV_Position) : SV_Target {
        if (c[7].z >= c[7].w) return 0;
        Texture2D<float4> picture = ResourceDescriptorHeap[layers.Load(304 * c[7].z) & 0x7ffffff];
        return picture.Load(int3(0, 0, 0)); }";

const SHAPE: [u32; 14] = [3, 0, 0, 0, 8, 0, 8, 1 | 1 << 16, 28, 1, 0, 0, TARGET, 0];

/// A layer's picture that is still on its way when the character is painted: without the wait the slot's last picture is painted, for good; with it, its own.
#[test]
fn a_character_is_painted_with_its_own_pictures() {
    let (Some(covers), Some(paints), Some(reads)) = (compiled("vs_6_0", COVERS), compiled("ps_6_6", PAINTS), compiled("cs_6_0", READS_PICTURE)) else { return };
    let data = Data { cbvs: vec![[128, 1, 3]], constant_reads: vec![[1, 24, 128, 0]], roots: [vec![128], vec![], vec![]], srvs: vec![[0, 1, 0, 11]], ..Data::of(PIXEL) };
    let looks = Data { srvs: vec![[0, 0, 0, 2]], roots: [vec![], vec![], vec![ROOT_UAV]], ..Data::of(COMPUTE) };
    let programs = [(0x51, 1, 0, Data::of(VERTEX).written(), covers), (0x52, 2, 0, data.written(), paints), (0x54, 3, 0, looks.written(), reads)];
    let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let parts = vec![(10, words(&[3, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0])), (14, words(&[3])), (15, words(&[28, 0, 0, 0, 0, 0, 0, 0, 1]))];
    let objects = [Object { programs: vec![(0, 0x51), (1, 0x52)], parts }, Object { programs: vec![(5, 0x54)], parts: vec![] }];
    let Some(mut d) = Desk::new("painted", &programs, &objects) else { return };
    let files = d.r.views.files.clone();
    let key = tiled::described(3, 256, 256, 1, 9, 28);
    let layout = tiles::layout(&key).expect("a layout");
    // Pictures, of which each has its own first texel.
    let asked = || files.hand_out(&Range { kind: Kind::Whole, desc: key, first: 0, cpu_read: false, shifted: false, content: None });
    let read = |handle: u64, seed: u32| {
        let (bytes, pieces) = tiled::painted(&layout, seed);
        let at = files.read_into(handle, 0, layout.size) as usize;
        // SAFETY: memory of the read.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, layout.size as usize) };
        let Landing::Texture(memory, 0) = files.landing(at, layout.size as usize) else { panic!("no place") };
        files.bytes_landed(&memory, 0, layout.size as usize, true);
        files.issued(handle);
        u32::from_le_bytes(pieces[&(0, 0)][..4].try_into().unwrap())
    };
    let bring = |seed: u32| {
        let handle = asked();
        (handle, read(handle, seed))
    };
    const SLOT: u32 = 50;
    let shows = |d: &Desk, handle: u64| {
        let mut desc = [0; 16];
        (desc[0], desc[1], desc[2], desc[5]) = (28, 4, 0x1688, u32::MAX);
        (desc[10], desc[11]) = (handle as u32, (handle >> 32) as u32);
        d.r.views.describe(SLOT, &Says::Placed { unordered: false, resource: key, desc });
    };

    let pipeline = d.m.take(0x40);
    put(pipeline + 0x1d, 0x80u8);
    put(pipeline + 0x38, 1usize);
    let table = d.layout(4, &[(4, 0)], &[], &[(1, 3)]);
    let layout_of = d.m.take(0x90);
    put(layout_of + 0x30, table);
    put(layout_of + 0x50, [TABLE, 0xff, 0xff, 0xff]);
    put(layout_of + 0x80, pipeline);
    d.set(at::LAYOUT, layout_of);
    d.set(at::PIPELINE, pipeline);
    d.set(at::TOPOLOGY, 4u8);
    let picture = api::plain(SHAPE, 0);
    d.r.views.own(30, picture, &SHAPE, None, false);
    let onto = d.onto(0, picture, false, None);
    d.set(at::TARGETS, onto);
    d.set(at::TARGET_COUNT, 1u32);
    d.set(at::VIEWPORT, [0f32, 0.0, 8.0, 8.0, 0.0, 1.0]);
    d.set(at::SCISSOR, [0i32, 0, 8, 8]);
    // One layer, the third record.
    d.arena_words(0x100, &constants(3, 2, 3));
    d.constants(1, ARENA + 0x100, 128);
    d.write(HIGH + 2 * RECORD, &[SLOT | 0xf000_0000]);
    let record = records::of_object(false, Name::of(api::buffer(HIGH, 3 * RECORD)), None, records::NOWHERE);
    let record = d.m.of(record.expect("a record of the view"));
    d.bind(0, 4, record);

    // What reads the picture afterwards.
    let of_reads = d.layout(1, &[(6, 0)], &[], &[]);
    let program = d.m.take(0x130);
    put(program + 0xe8, of_reads);
    put(program + 0x108, [0u8, 0xff, 0xff, 0xff]);
    put(program + 0x112, [ROOT_UAV, 1]);
    put(program + 0x120, 2usize);
    d.set(at::PROGRAM, program);
    d.set(Pipe::Compute.values().3, RESULTS);
    d.bind(0, 6, d.record(30));
    let said = d.m.take(64);
    put(said + 0x10, [2u32, 6]);
    put(said + 0x18, picture);
    put(said + 0x20, [u32::MAX, 0, 0, 0, 0, 0]);

    let paint = |d: &mut Desk| {
        d.raise(engine::PIPELINE | engine::TARGETS | engine::table_bits(0));
        // SAFETY: the context is as the engine leaves it before a draw, and this is its thread.
        unsafe { d.rec.draw(Work::Vertices { count: 3, instances: 1, first: 0 }) };
        let b = engine::GRAPHICS_BLOCK;
        d.set(b + block::GROUPS, [1u32, 1]);
        d.set(b + block::GROUPS + 8, said);
        d.set(b + block::GROUP_COUNT, 1u32);
        d.raise(engine::table_bits(0));
        // SAFETY: as above.
        unsafe { d.rec.dispatch([1, 1, 1], None) };
        d.results(1)[0]
    };
    let counts = || [&DRAWS, &CAME, &LATE, &UNREAD].map(|n| n.load(Relaxed));
    let (before, old) = bring(3);
    shows(&d, before);
    files.settle();
    assert_eq!((paint(&mut d), counts()), (old, [1, 0, 0, 0]), "{} {:?} {:?}", d.r.line(), d.r.programs.why(), d.gpu.complaints());

    // Another character's picture comes into the slot, and is not there yet.
    let (handle, own) = bring(7);
    assert_ne!(old, own);
    shows(&d, handle);
    IMPATIENT.set(true);
    assert_eq!((paint(&mut d), counts()), (old, [2, 0, 1, 0]), "painted with what the slot showed before");
    IMPATIENT.set(false);
    // (Later than any named view is waited for.)
    let in_time = |d: &mut Desk| {
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(60));
                files.settle();
            });
            paint(d)
        })
    };
    assert_eq!((in_time(&mut d), counts()), (own, [3, 1, 1, 0]), "painted with its own");

    // One whose view was written before its bytes were there: the slot does not say that something comes.
    let handle = asked();
    shows(&d, handle);
    let own = read(handle, 11);
    assert!(!d.r.views.is_coming(SLOT));
    assert_eq!((in_time(&mut d), counts()), (own, [4, 2, 1, 0]), "painted with its own");
    d.rec.segment();
    d.r.frame();
    d.quiet();
}

/// Of the game's programs these are known, and no others.
#[test]
#[ignore = "needs the game's programs"]
fn the_games_own_programs_are_known() {
    let pack = Pack::open(&crate::render::pack::tests::real()).expect("the pack");
    let paint: Vec<u64> = pack
        .programs()
        .filter(|(_, stage)| *stage == Stage::Pixel)
        .filter(|&(hash, stage)| {
            let b = pack.program(hash, stage).expect("a program").bindings;
            rootsig::build(&[(stage, &b)], false).is_ok_and(|s| paints(&s.plan).is_some())
        })
        .map(|p| p.0)
        .collect();
    assert_eq!(paint.len(), 332);
    for known in [0xc0a7_fe77_b186_2e10, 0x0d15_75a3_96df_e513, 0xb7cf_d8dd_a91e_bb6b] {
        assert!(paint.contains(&known), "{known:x}");
    }
}
