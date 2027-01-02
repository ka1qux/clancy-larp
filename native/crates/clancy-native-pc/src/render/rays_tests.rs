//! The memory of structures and its books, sizes, and the programs that unpack geometry against what a processor makes of the same bytes.
//! (Builds and what rays hit: `structures_tests.rs`.)
use super::*;
use crate::render::testgpu::{Gpu, committed};

fn rays() -> Option<(Gpu, Rays)> {
    let gpu = Gpu::get()?;
    let rays = Rays::new(&gpu.device, &crate::render::mapper::Mapper::new(&gpu.device).unwrap()).expect("structures for rays");
    Some((gpu, rays))
}

#[test]
fn nothing_of_the_engines_can_lie_at_a_structures_number() {
    let Some((gpu, r)) = rays() else { return };
    let at = r.structures.va;
    assert!(at >= ENGINES || (r._numbers.is_some() && Numbers::keep(at + SPAN / 2, 1 << 16).is_none()), "{at:#x}");
    // Where something lies already another place is found.
    let mapper = crate::render::mapper::Mapper::new(&gpu.device).unwrap();
    let mut taken = None;
    let (field, _numbers) = apart(|| {
        let field = Field::new(&gpu.device, &mapper, SPAN, false)?;
        if taken.is_none() && field.va < ENGINES {
            taken = Some((field.va, Numbers::keep(field.va + SPAN / 2, 1 << 16)));
        }
        Ok(field)
    })
    .unwrap();
    assert!(taken.is_none_or(|(first, _)| first != field.va));
}

#[test]
fn memory_goes_to_who_gives_it_back() {
    let Some((gpu, r)) = rays() else { return };
    let quiet = r.structures.bytes().0;
    let a = r.take(1000).unwrap();
    let b = r.take(300).unwrap();
    assert!(r.holds(a) && r.holds(b) && !r.holds(0) && !r.holds(a.wrapping_sub(1 << 40)));
    assert_eq!((a % ALIGN, b % ALIGN, r.at(a), r.at(b), r.at(a + 256)), (0, 0, Some((1000, None)), Some((300, None)), None));
    // It is dealt out again only when no list can use it any more.
    assert!(r.given_back(a, "") && !r.given_back(0x1234_5600, ""));
    assert_eq!(r.at(a), None);
    assert_ne!(r.take(1000).unwrap(), a);
    (0..=super::super::field::FRAMES).for_each(|_| r.frame());
    assert_eq!(r.take(1000).unwrap(), a);

    // A stretch the engine deals out: pieces are its own to give back, the whole is ours.
    let stretch = r.take_stretch(1 << 20).unwrap();
    assert_eq!(r.at(stretch), None);
    assert!(r.piece(stretch, 4096) && r.piece(stretch + 8192, 256) && !r.piece(0x7000, 16));
    assert_eq!(r.at(stretch + 8192), Some((256, None)));
    assert!(r.whereabouts(stretch + 8192 + 128).ends_with("128 bytes into one of 256") && r.whereabouts(stretch + 65536 - 256).contains("dealt out to nobody"));
    assert!(!r.given_back(stretch + 8192, ""), "the engine's books have to hear of it");
    assert!(r.whereabouts(stretch + 8192).ends_with("given back 0 frames ago"));
    assert_eq!(r.at(stretch + 8192), None);
    assert!(r.piece(stretch + 8192, 512));
    assert!(!r.given_back(stretch, ""), "its first piece");
    assert!(r.given_back(stretch, ""), "all of it");
    assert_eq!(r.at(stretch + 8192), None);

    for at in [b, a] {
        r.given_back(at, "");
    }
    (0..=super::super::field::FRAMES).for_each(|_| r.frame());
    // (The second thousand is still taken.)
    assert_eq!(r.structures.bytes().0, quiet + 1024, "{}", r.line());
    let said = gpu.complaints();
    assert!(said.is_empty(), "{}", said.join(" | "));
}

/// The API's description of a geometry of triangles with the engine's formats in it.
pub(super) fn triangles(formats: [u32; 2], counts: [u32; 2], numbers_at: u64, corners_at: u64, stride: u64) -> Geometry {
    let both = |a: [u32; 2]| u64::from(a[0]) | u64::from(a[1]) << 32;
    Geometry([1 << 32, 0, both(formats), both(counts), numbers_at, corners_at, stride])
}

#[test]
fn what_is_kept_beside_a_structure_follows_it() {
    let Some((_gpu, r)) = rays() else { return };
    let is = Built { flags: ALLOW_COMPACTION, sum: 7, small: false, top: false };
    let (a, b) = (r.take(4096).unwrap(), r.take(4096).unwrap());
    // SAFETY: the mapping of the test's own.
    let place = |at: u64| unsafe { ((r.places.cpu + ((at - r.structures.va) / ALIGN * 4) as usize) as *const u32).read() };
    assert_eq!((place(a), r.beside(a)), (NOWHERE, None));
    let first = r.built(a, is, 5000, false);
    assert!(first != 0 && first != NOWHERE);
    assert_eq!((place(a), r.beside(a)), (first, Some(first.into())));
    assert_eq!(r.built(a, is, 4900, false), first, "the same place as long as it serves");
    let more = r.built(a, is, 6000, false);
    assert_ne!(more, first);
    r.made_small(a, b);
    assert_eq!((place(b), r.beside(b), r.beside(a), r.at(b)), (more, Some(more.into()), None, Some((4096, Some(Built { small: true, ..is })))));
    // Built, with nothing kept: the list says so, for those who only ask whether there is a structure. Given back, it says there is none.
    assert_eq!((r.built(b, is, 0, false), place(b)), (NOWHERE, UNKEPT));
    // A structure of instances has its bytes beside it, and is none an instance may name.
    let top = r.take(4096).unwrap();
    assert!(r.built(top, is, 100, true) != NOWHERE && r.beside(top).is_some());
    assert_eq!(place(top), NOWHERE);
    // (Not before the card is through with the frames that name it.)
    r.given_back(b, "");
    for _ in 1..super::super::field::FRAMES {
        r.frame();
        assert_eq!(place(b), UNKEPT, "a list of instances on its way still finds it");
    }
    r.frame();
    assert_eq!(place(b), NOWHERE);
    // Pieces of the engine's stretch are dealt out again when it likes. One built at the same place meanwhile stays; one that lies over another
    // ends it at once.
    let stretch = r.take_stretch(1 << 20).unwrap();
    assert!(r.piece(stretch, 1024));
    r.built(stretch, is, 0, false);
    r.given_back(stretch, "");
    assert!(r.piece(stretch, 1024));
    assert_eq!(place(stretch), UNKEPT);
    r.built(stretch, is, 0, false);
    (0..=super::super::field::FRAMES).for_each(|_| r.frame());
    assert_eq!(place(stretch), UNKEPT, "the new one's");
    r.piece(stretch + 1024, 1024);
    r.built(stretch + 1024, is, 0, false);
    r.given_back(stretch + 1024, "");
    assert!(r.piece(stretch + 1536, 1024));
    assert_eq!((place(stretch), place(stretch + 1024)), (UNKEPT, NOWHERE));
    // A smaller one built at the beginning of what lay there stays, too, when the rest is dealt out.
    let third = stretch + 4096;
    assert!(r.piece(third, 2048));
    r.built(third, is, 0, false);
    r.given_back(third, "");
    assert!(r.piece(third, 1024));
    r.built(third, is, 0, false);
    assert!(r.piece(third + 1024, 1024));
    assert_eq!(place(third), UNKEPT, "the smaller one's");
    (0..=super::super::field::FRAMES).for_each(|_| r.frame());
    assert_eq!(place(third), UNKEPT);
    assert_eq!(r.built(0x1230_0000, is, 100, false), NOWHERE, "memory of somebody else");
}

#[test]
fn a_structure_is_as_big_as_what_the_card_takes_for_it() {
    let Some((gpu, r)) = rays() else { return };
    let size = |g: &[Geometry], flags| {
        let of = Inputs::new(BOTTOM, flags, g.len() as u32, g.as_ptr() as u64);
        // SAFETY: a description and geometries of the test's.
        unsafe { r.sizes_of(std::ptr::from_ref(&of) as usize) }
    };
    let plain = triangles([NUMBERS_16, FLOATS_3], [300, 200], 0x10, 0x20, 12);
    let own = triangles([PACKED, SMALL], [300, 200], 0x10, 0x20, 0x8008);
    assert!(own.packed() && own.small() && own.turned() && own.stride() == 8 && own.triangles() == 100);
    let [result, notes, _] = size(&[plain], FAST_TRACE);
    assert!(result > 4096 && notes > 0 && result % ALIGN == 0, "{result} {notes}");
    assert_eq!(size(&[own], FAST_TRACE), size(&[plain], FAST_TRACE), "the engine's formats are a PC's when it is built");
    assert!(size(&[plain, plain], FAST_TRACE)[0] > result);
    assert_eq!(size(&[plain], FAST_TRACE | 0x100), size(&[plain], FAST_TRACE), "flags a PC does not have");
    // Descriptions behind a list of addresses.
    let list = [&raw const plain as u64, &raw const own as u64];
    let of = Inputs { layout: 1, ..Inputs::new(BOTTOM, 0, 2, list.as_ptr() as u64) };
    // SAFETY: as above.
    assert_eq!(unsafe { of.geometries() }, [plain, own]);
    let tops = Inputs::new(TOP, FAST_BUILD, 500, 0x1000);
    assert_eq!(tops.wanted(), FAST_TRACE);
    assert!(r.sizes(&tops, &[])[0] >= 64 * 500);
    // Numbers change from frame to frame, what it is made of does not.
    let sum = |g: Geometry, flags| Inputs::new(BOTTOM, flags, 1, 0).sum(&[g]);
    let mut moved = plain;
    moved.0[5] += 512;
    assert_eq!(sum(plain, 1), sum(moved, 1));
    moved.0[3] += 3;
    assert!(sum(plain, 1) != sum(moved, 1) && sum(plain, 1) != sum(plain, 5));
    // Boxes may lie elsewhere the next time, and as many as before they must be.
    let boxes = |count, at| Geometry([1, count, at, 24, 0, 0, 0]);
    assert!(!boxes(8, 0x1000).of_triangles());
    assert_eq!(sum(boxes(8, 0x1000), 1), sum(boxes(8, 0x2000), 1));
    assert_ne!(sum(boxes(8, 0x1000), 1), sum(boxes(9, 0x1000), 1));
    let said = gpu.complaints();
    assert!(said.is_empty(), "{}", said.join(" | "));
}

#[test]
fn what_is_brought_up_to_date_is_built_fast_on_intels_newer_cards() {
    use crate::render::card::{Intel, TEST_INTEL};
    let wanted = |kind, flags| Inputs::new(kind, flags, 1, 0).wanted();
    let moving = ALLOW_UPDATE | FAST_TRACE | ALLOW_COMPACTION;
    let as_asked = || {
        assert_eq!(wanted(BOTTOM, moving), moving);
        assert_eq!(wanted(BOTTOM, moving | PERFORM_UPDATE), moving);
    };
    as_asked();
    for (card, fast) in [(Intel::First, false), (Intel::Other, true)] {
        TEST_INTEL.set(Some(card));
        if fast {
            assert_eq!(wanted(BOTTOM, moving), ALLOW_UPDATE | FAST_BUILD | ALLOW_COMPACTION);
            assert_eq!(wanted(BOTTOM, moving | PERFORM_UPDATE), wanted(BOTTOM, moving), "the first build and an update are of one kind");
        } else {
            as_asked();
        }
        assert_eq!(wanted(BOTTOM, FAST_TRACE), FAST_TRACE, "never updated");
        assert_eq!(wanted(BOTTOM, ALLOW_UPDATE), ALLOW_UPDATE);
        assert_eq!([wanted(TOP, FAST_TRACE | ALLOW_UPDATE), wanted(TOP, FAST_BUILD)], [FAST_TRACE | ALLOW_UPDATE, FAST_TRACE], "of instances");
    }
    TEST_INTEL.set(None);
}

/// Numbers that look like chance and are the same every time.
fn chance(seed: &mut u64) -> u32 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 33) as u32
}

/// Runs one of the programs over bytes: its constants, how many groups, how many words it writes.
fn run(gpu: &Gpu, r: &Rays, which: Program, source: &[u8], words: &[u32], groups: u32, out: usize) -> Vec<u32> {
    let from = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, source.len() as u64 + 16, D3D12_RESOURCE_FLAG_NONE);
    let to = own_buffer(&gpu.device, 4 * out as u64 + 256).unwrap();
    gpu.write_buffer(&from, 0, source);
    // SAFETY: buffers of the test's; a program of ours, with its parameters.
    gpu.run(|l| unsafe {
        l.SetComputeRootSignature(&r.signature);
        l.SetPipelineState(r.program(which));
        l.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, from.GetGPUVirtualAddress());
        l.SetComputeRootShaderResourceView(2, from.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(3, to.GetGPUVirtualAddress());
        l.Dispatch(groups, 1, 1);
    });
    gpu.read_buffer(&to, 0, 4 * out as u64).chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
}

/// A packed buffer as the processor reads it, from what the console's format is: three corners a triangle.
fn unpacked(bytes: &[u8], count: u32, most: u32, turned: bool) -> Vec<u16> {
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let (blocks, described) = ((word(0) & 0x1ffff) as usize, word(4));
    let (list, numbers) = (12 + 16 * blocks, 12 + 16 * blocks + 4 * described as usize);
    (0..count)
        .flat_map(|t| {
            if t >= described {
                return [0; 3];
            }
            let w = word(list + 4 * t as usize);
            let block = (w >> 21) as usize;
            if block >= blocks {
                return [0; 3];
            }
            let record = 12 + 16 * block;
            let first = ((word(record) >> 14 & 1) << 16 | word(record + 4) & 0xffff) as usize;
            let mut c = [0, 7, 14].map(|shift| {
                let at = numbers + 2 * (first + (w >> shift & 0x7f) as usize);
                u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
            });
            if turned {
                c.swap(0, 2);
            }
            if c.iter().any(|&c| u32::from(c) >= most) { [0; 3] } else { c }
        })
        .collect()
}

#[test]
fn packed_triangles_come_out_as_they_were_put_in() {
    let Some((gpu, r)) = rays() else { return };
    let mut seed = 7;
    for (blocks, described, count, turned, shift) in [(3u32, 77u32, 77u32, false, 0usize), (9, 1001, 1001, true, 12), (2, 20, 31, false, 4), (300, 5000, 5000, false, 8), (0, 0, 5, true, 0)] {
        // Each block has places for 128 numbers; one of them lies past 65,536.
        let numbers = if blocks == 300 { 70_000 } else { 128 * blocks.max(1) };
        let mut bytes = vec![0u8; shift];
        let mut words = vec![blocks | 0xabc << 17, described, chance(&mut seed)];
        for b in 0..blocks {
            let first = if b == 299 { 66_000 } else { 128 * b };
            words.extend([(first >> 16) << 14 | 0x3fff, first & 0xffff | 0x7777 << 16, chance(&mut seed), chance(&mut seed)]);
        }
        for t in 0..described {
            // (One triangle names a block that is not there.)
            let block = if t == 3 { 2047 } else { chance(&mut seed) % blocks };
            words.push((0..3).fold(block << 21, |w, i| w | (chance(&mut seed) & 0x7f) << (7 * i)));
        }
        bytes.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        bytes.extend((0..numbers).flat_map(|_| ((chance(&mut seed) % 2000) as u16).to_le_bytes()));
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let most = 1990;
        let want = unpacked(&bytes[shift..], count, most, turned);
        let out = 3 * count.div_ceil(2) as usize;
        let constants = [count, shift as u32, bytes.len() as u32, most, u32::from(turned)];
        let got: Vec<u16> = run(&gpu, &r, Program::Triangles, &bytes, &constants, count.div_ceil(128), out).iter().flat_map(|w| [*w as u16, (*w >> 16) as u16]).collect();
        assert!(got[..want.len()] == want, "{blocks} blocks, {described} triangles");
        // The bytes end early: nothing is read behind them, and what is missing is nothing.
        let end = (shift + 12 + 16 * blocks as usize + 4 * described as usize) as u32;
        let none = run(&gpu, &r, Program::Triangles, &bytes, &[count, shift as u32, end, most, 0], count.div_ceil(128), out);
        assert!(none.iter().all(|&w| w == 0));
    }
    let said = gpu.complaints();
    assert!(said.is_empty(), "{}", said.join(" | "));
}

#[test]
fn small_corners_come_out_where_they_were() {
    let Some((gpu, r)) = rays() else { return };
    let mut seed = 11;
    for (order, stride, shift) in [(0u32, 8usize, 0usize), (1, 8, 4), (2, 12, 8), (77, 20, 12)] {
        let (begin, step) = ([-100.5f32, 20.25, 3.0], [1.0f32 / 1024.0, 0.5, 0.125]);
        let count = 150;
        let mut bytes = vec![0u8; shift];
        let head = [begin[0].to_bits(), begin[1].to_bits(), begin[2].to_bits(), order, step[0].to_bits(), step[1].to_bits(), step[2].to_bits(), 9];
        bytes.extend(head.iter().flat_map(|w| w.to_le_bytes()));
        let mut want = Vec::new();
        for _ in 0..count {
            let n = [chance(&mut seed) >> 8 & 0xff_ffff, chance(&mut seed) & 0xff_ffff, chance(&mut seed) & 0xffff];
            let at = bytes.len();
            bytes.extend((n[0] << 8 | n[1] & 0xff).to_le_bytes());
            bytes.extend((n[2] << 16 | n[1] >> 8).to_le_bytes());
            bytes.resize(at + stride, 0xcc);
            let p: [f32; 3] = std::array::from_fn(|i| n[i] as f32 * step[i] + begin[i]);
            want.extend(match order {
                0 => [p[2], p[1], p[0]],
                1 => [p[1], p[2], p[0]],
                _ => p,
            });
        }
        let got = run(&gpu, &r, Program::Corners, &bytes, &[count, shift as u32, bytes.len() as u32, stride as u32, 0], count.div_ceil(64), want.len());
        for (i, (got, want)) in got.iter().map(|&w| f32::from_bits(w)).zip(&want).enumerate() {
            assert!((got - want).abs() <= want.abs() * 1e-6, "number {i} of order {order}: {got} is not {want}");
        }
    }
    // What is no number, or nowhere near a world, is none, whole.
    let head = [0f32.to_bits(), f32::NAN.to_bits(), 0, 2, 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(), 0];
    let bytes: Vec<u8> = head.iter().chain(&[0u32, 0]).flat_map(|w| w.to_le_bytes()).collect();
    let got = run(&gpu, &r, Program::Corners, &bytes, &[1, 0, bytes.len() as u32, 8, 0], 1, 3);
    assert!(got.iter().all(|&w| f32::from_bits(w).is_nan()), "{got:x?}");
    let said = gpu.complaints();
    assert!(said.is_empty(), "{}", said.join(" | "));
}

/// A card that builds structures but traces from no ordinary program (DXR 1.0), and one with no ray tracing at all: the engine gets memory for the
/// structures it insists on, nothing is built, and there is an address for "no scene".
#[test]
fn a_card_without_rays_has_room_for_what_nobody_builds() {
    let Some(gpu) = Gpu::get() else { return };
    for tier in [0, D3D12_RAYTRACING_TIER_1_0.0] {
        let r = Rays::on_a_card(&gpu.device, &crate::render::mapper::Mapper::new(&gpu.device).unwrap(), tier, None).expect("the books of it");
        assert!(!r.on(), "tier {tier}");
        assert!(r.nothing % ALIGN == 0 && r.least > 0 && r.nothing != 0);
        let at = r.take(1000).unwrap();
        assert!(r.holds(at) && at != r.nothing && r.at(at) == Some((1000, None)));
        let all = [triangles([0, 6], [0, 3], 0, 0x1000, 12)];
        let sizes = r.sizes(&Inputs::new(BOTTOM, 0, 1, 0), &all);
        assert!(sizes[0] > 0 && (tier != 0 || sizes == [NOBODY; 3]), "tier {tier}: {sizes:?}");
        assert!(r.given_back(at, ""));
    }
    let said = gpu.complaints();
    assert!(said.is_empty(), "{}", said.join(" | "));
}

/// Says on which thread it was freed; may be held up there.
struct Told(std::sync::mpsc::Sender<std::thread::ThreadId>, Option<std::sync::mpsc::Receiver<()>>);

impl Drop for Told {
    fn drop(&mut self) {
        if let Some(held) = self.1.take() {
            let _ = held.recv();
        }
        let _ = self.0.send(std::thread::current().id());
    }
}

/// A frame's end hands buffers over and goes on, even while another is being freed; what the queue has no room for is freed at once, and nothing is left
/// when it is all over.
#[test]
fn buffers_of_builds_are_freed_beside_the_frame() {
    let (say, freed) = std::sync::mpsc::channel();
    let (go, held) = std::sync::mpsc::channel();
    let me = std::thread::current().id();
    let drops = Drops::new(true);
    drops.release(vec![Told(say.clone(), Some(held))]);
    // (The first may still lie in the queue.)
    for _ in 0..DROPS_WAITING + 2 {
        drops.release(vec![Told(say.clone(), None)]);
    }
    let here = freed.try_iter().inspect(|by| assert_eq!(*by, me)).count();
    assert!((2..=3).contains(&here), "{here}");
    go.send(()).unwrap();
    drop(drops);
    let there = freed.try_iter().inspect(|by| assert_ne!(*by, me)).count();
    assert_eq!(here + there, DROPS_WAITING + 3);
}

/// What the engine would deal out of its stretch lies in the gaps of all others, goes as they do, and at the latest with the stretch.
#[test]
fn the_engines_own_pieces_fill_the_gaps_between_all_others() {
    const PIECES: u64 = 150;
    const STRETCH: u64 = 700 << 20;
    let memory = |among: bool| {
        let (gpu, mut r) = rays()?;
        r.among = among;
        assert_eq!(r.instead_of_piece(4096), None, "there is no stretch yet");
        let small = r.take_stretch(WIDE - (1 << 20)).unwrap();
        assert_eq!(r.instead_of_piece(4096), None, "a small one keeps its pieces");
        assert!(r.given_back(small, ""));
        (0..=super::super::field::FRAMES).for_each(|_| r.frame());
        let stretch = r.take_stretch(STRETCH).unwrap();
        // Others, of which every second went long ago.
        let others: Vec<u64> = (0..2 * PIECES).map(|_| r.take(90 << 10).unwrap()).collect();
        others.iter().step_by(2).for_each(|&at| assert!(r.given_back(at, "")));
        (0..=super::super::field::FRAMES).for_each(|_| r.frame());
        let before = r.structures.bytes().1;
        let pieces: Vec<u64> = (0..PIECES)
            .map(|n| {
                r.instead_of_piece(80 << 10).unwrap_or_else(|| {
                    let at = stretch + n * (80 << 10);
                    assert!(r.piece(at, 80 << 10));
                    at
                })
            })
            .collect();
        let (more, held) = (r.structures.bytes().1 - before, r.structures.bytes().0);
        assert!(r.line().contains(if among { " 0 MiB in pieces of the engine's 700 MiB and 11 among all others" } else { " 11 MiB in pieces of the engine's 700 MiB and 0 among all others" }), "{}", r.line());
        if among {
            assert_eq!(r.instead_of_piece(0), None, "the engine has nothing for nothing");
            assert!(pieces.iter().all(|at| !(stretch..stretch + (STRETCH)).contains(at)));
            // One that is given back is ours to hear of alone, and nobody gets its place before no list can use it.
            assert!(r.given_back(pieces[0], "") && r.at(pieces[0]).is_none());
            let next = r.instead_of_piece(80 << 10).unwrap();
            assert!(!pieces.contains(&next));
            // The stretch takes along what was left, and none of the others.
            assert!(r.given_back(stretch, ""));
            assert!(pieces[1..].iter().chain([&next]).all(|&at| r.at(at).is_none()) && others.iter().skip(1).step_by(2).all(|&at| r.at(at).is_some()));
            assert_eq!(r.instead_of_piece(4096), None);
            (0..=super::super::field::FRAMES).for_each(|_| r.frame());
            assert_eq!(held - r.structures.bytes().0, (STRETCH) + PIECES * (80 << 10));
        }
        let said = gpu.complaints();
        assert!(said.is_empty(), "{}", said.join(" | "));
        Some(more)
    };
    let (Some(own), Some(among)) = (memory(false), memory(true)) else { return };
    assert!(own >= 10 << 20 && among == 0, "{own} bytes more, {among} among all others");
}

/// The files' structures keep their addresses: where few are left the engine deals out pieces as ever.
#[test]
fn what_takes_the_place_of_pieces_leaves_addresses_to_the_others() {
    let Some((_gpu, mut r)) = rays() else { return };
    r.among = true;
    r.take_stretch(700 << 20).unwrap();
    let most = SPAN - LEFT_TO_OTHERS - r.structures.bytes().0;
    let held = r.structures.take_bare(most - (1 << 20)).unwrap();
    let at = r.instead_of_piece(1 << 20).expect("just room enough");
    assert_eq!(r.instead_of_piece(256), None);
    assert!(r.take_for_a_file(1 << 20).is_some(), "a file's finds room");
    assert!(r.given_back(at, ""));
    r.structures.leave_bare(held, most - (1 << 20), 0);
}
