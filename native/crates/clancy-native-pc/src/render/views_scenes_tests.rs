//! Which structure a slot of the heap shows, and when. (That rays go through it: `structures_tests.rs`.)
use super::*;
use crate::render::field::FRAMES as WAIT;
use crate::render::rays::Built;
use crate::render::testgpu::Gpu;

struct Bench {
    gpu: Gpu,
    v: Arc<Views>,
    rays: Arc<Rays>,
    memory: Vec<u64>,
}

const IS: Built = Built { flags: 0, sum: 1, small: false, top: true };

impl Bench {
    fn new(on: bool) -> Option<Bench> {
        let gpu = Gpu::get()?;
        let space = Arc::new(Space::new(&gpu.device).expect("space"));
        let rays = Arc::new(Rays::new(&gpu.device, space.mapper()).expect("structures for rays"));
        if !rays.on() {
            return None;
        }
        let textures = Arc::new(Textures::new(&gpu.device).expect("textures"));
        let tables = Arc::new(Mapped::new(&gpu.device, WORDS + 65536).expect("tables"));
        let v = Views::new(&gpu.device, space, textures, tables, Files::new(&gpu.device).expect("the books")).expect("views");
        // SAFETY: nobody else uses it yet. (The files hold a weak one.)
        unsafe { (*Arc::as_ptr(&v).cast_mut()).scenes = Scenes::switched(on) };
        let of = Arc::downgrade(&v);
        rays.on_end_of_a_top(Box::new(move || of.upgrade().into_iter().for_each(|v| v.scenes_now())));
        Some(Bench { gpu, v, rays, memory: vec![0; 4 * TITLE as usize] })
    }
    fn at(&self, slot: u32) -> u64 {
        self.memory.as_ptr() as u64 + 32 * u64::from(slot)
    }
    fn put(&self, slot: u32, words: Words) {
        // SAFETY: memory of this test's, which nobody reads meanwhile.
        unsafe { (self.at(slot) as *mut Words).write(words) };
    }
    /// The engine makes a view of the structure at `address`.
    fn view(&self, slot: u32, address: u64) {
        let mut desc = [0u32; 10];
        (desc[1], desc[2], desc[4], desc[5]) = (STRUCTURE, 0x1688, address as u32, (address >> 32) as u32);
        self.put(slot, records::of_object(false, Name::default(), Some(&desc), slot).expect("a record"));
        // SAFETY: a record in memory of this test's.
        unsafe { self.v.record(slot, self.at(slot)) };
    }
    /// It copies that record into a ready table.
    fn copy(&self, from: u32, to: u32) {
        // SAFETY: as above.
        unsafe {
            self.put(to, get::<Words>(self.at(from) as usize));
            self.v.entry(to, self.at(to));
        }
    }
    fn nothing(&self, slot: u32) {
        let desc = [28, 4, 0x1688, 0, 1, 0, 0, 0, 0, 0];
        self.put(slot, records::of_object(false, Name::default(), Some(&desc), slot).expect("a record"));
        // SAFETY: as above.
        unsafe { self.v.record(slot, self.at(slot)) };
    }
    fn take(&self) -> u64 {
        self.rays.take(65536).expect("memory for a structure")
    }
    fn build(&self, at: u64, top: bool) {
        self.rays.built(at, Built { top, ..IS }, 0, top);
    }
    fn frames(&self, n: u64) {
        for _ in 0..n {
            self.v.frame();
            self.rays.frame();
            self.v.scenes_now();
        }
    }
    /// The mark the programs find.
    fn mark(&self, slot: u32) -> u32 {
        u32::from_le_bytes(self.gpu.read_buffer(&self.v.shifts.resource, 4 * u64::from(slot), 4).try_into().unwrap())
    }
    /// The structure the slot shows.
    fn shows(&self, slot: u32) -> Option<u64> {
        self.v.scene_in(slot).map(|(_, shown)| shown)
    }
    fn quiet(&self) {
        let said = self.gpu.complaints();
        assert!(said.is_empty(), "{}", said.join(" | "));
    }
}

#[test]
fn a_slot_shows_the_empty_structure_until_the_card_is_through_with_the_first_build() {
    let Some(b) = Bench::new(true) else { return };
    let at = b.take();
    b.view(40, at);
    // (Written before anybody says what has been built: a view of nothing, and no mark.)
    assert_eq!((b.shows(40), b.mark(40)), (Some(0), 0));
    b.v.scenes_of(b.rays.clone());
    let empty = Some(b.rays.nothing);
    assert_eq!((b.shows(40), b.mark(40)), (empty, MARK));
    // The mark is in the list alone: neither the word in tables nor the shift a program is given has any of it.
    assert_eq!((b.v.shift(40), b.v.slot_word(40, true), b.v.word(40, true), b.v.word(40, false), b.v.va(40)), (0, 40, 40, 40, 0));
    b.frames(20);
    assert_eq!(b.shows(40), empty, "nobody has built anything");
    b.build(at, true);
    b.v.scenes_now();
    assert_eq!(b.shows(40), empty);
    b.frames(WAIT - 1);
    assert_eq!(b.shows(40), empty);
    b.frames(1);
    assert_eq!((b.shows(40), b.mark(40)), (Some(at), MARK));
    // Built again in the same place, as in every frame, it stays; and the same record again shows it at once.
    for _ in 0..3 {
        b.build(at, true);
        b.frames(1);
        assert_eq!(b.shows(40), Some(at));
    }
    b.view(40, at);
    assert_eq!((b.shows(40), b.mark(40)), (Some(at), MARK));
    b.quiet();
}

#[test]
fn a_structure_that_went_or_moved_is_shown_by_no_slot() {
    let Some(b) = Bench::new(true) else { return };
    b.v.scenes_of(b.rays.clone());
    let empty = Some(b.rays.nothing);
    let (at, other) = (b.take(), b.take());
    b.view(40, at);
    b.build(at, true);
    b.frames(WAIT);
    assert_eq!(b.shows(40), Some(at));
    // Given back: at once, not at the frame's end.
    assert!(b.rays.given_back(at, ""));
    assert_eq!((b.shows(40), b.mark(40)), (empty, MARK));
    b.frames(20);
    assert_eq!(b.shows(40), empty);
    // It is somewhere else now: that one's first build is waited for too.
    b.build(other, true);
    b.view(40, other);
    assert_eq!(b.shows(40), empty);
    b.frames(WAIT);
    assert_eq!(b.shows(40), Some(other));
    // One of triangles lies there (what stands for one of instances that could not be built): at once again. And the next of instances is a first one.
    b.build(other, false);
    assert_eq!(b.shows(40), empty);
    b.build(other, true);
    b.frames(WAIT - 1);
    assert_eq!(b.shows(40), empty);
    b.frames(1);
    assert_eq!(b.shows(40), Some(other));
    // Memory of somebody else, and none.
    for (slot, address) in [(41, 0x1230_0000u64), (42, 0), (43, other + 256)] {
        b.view(slot, address);
        b.frames(WAIT);
        assert_eq!((b.shows(slot), b.mark(slot)), (empty, MARK), "{address:#x}");
    }
    // The engine's own pieces of a stretch, and the whole of it given back.
    let stretch = b.rays.take_stretch(700 << 20).expect("a stretch");
    assert!(b.rays.piece(stretch + 65536, 65536));
    b.view(44, stretch + 65536);
    b.build(stretch + 65536, true);
    b.frames(WAIT);
    assert_eq!(b.shows(44), Some(stretch + 65536));
    assert!(b.rays.piece(stretch + 65536, 65536), "dealt out anew");
    assert_eq!(b.shows(44), empty);
    b.build(stretch + 65536, true);
    b.frames(WAIT);
    assert_eq!(b.shows(44), Some(stretch + 65536));
    // One that lies among all others in place of a piece is shown, and ends, as they do: by itself, and with the stretch.
    for (slot, with_the_stretch) in [(45, false), (46, true)] {
        let at = b.rays.instead_of_piece(65536).expect("a place among the others");
        b.view(slot, at);
        b.build(at, true);
        b.frames(WAIT - 1);
        assert_eq!(b.shows(slot), empty);
        b.frames(1);
        assert_eq!((b.shows(slot), b.mark(slot)), (Some(at), MARK));
        assert!(b.rays.given_back(if with_the_stretch { stretch } else { at }, ""));
        assert_eq!(b.shows(slot), empty);
    }
    assert_eq!(b.shows(44), empty);
    b.quiet();
}

#[test]
fn a_slot_that_shows_something_else_has_no_mark() {
    let Some(b) = Bench::new(true) else { return };
    b.v.scenes_of(b.rays.clone());
    let at = b.take();
    b.build(at, true);
    b.frames(WAIT);
    // Another view is written there.
    b.view(40, at);
    assert_eq!((b.shows(40), b.mark(40)), (Some(at), MARK));
    b.nothing(40);
    assert_eq!((b.shows(40), b.mark(40)), (None, 0));
    b.frames(20);
    assert_eq!(b.mark(40), 0, "nobody writes it again");
    // The place is given back.
    b.view(40, at);
    // SAFETY: a record in memory of this test's.
    unsafe { b.v.given_back(40, b.at(40)) };
    assert_eq!((b.shows(40), b.mark(40)), (None, 0));
    b.quiet();
}

#[test]
fn a_ready_tables_copy_of_a_structure_has_a_slot_of_its_own() {
    let Some(b) = Bench::new(true) else { return };
    b.v.scenes_of(b.rays.clone());
    let empty = Some(b.rays.nothing);
    let (at, other) = (b.take(), b.take());
    b.view(40, at);
    b.copy(40, 5000);
    assert_eq!((b.v.of(5000), b.shows(5000), b.mark(5000)), (5000, empty, MARK));
    b.build(at, true);
    b.build(other, true);
    b.frames(WAIT);
    assert_eq!([40, 5000].map(|slot| b.shows(slot)), [Some(at); 2]);
    // The original is another structure's now, or none: the copy shows what it did.
    b.view(40, other);
    assert_eq!([40, 5000].map(|slot| b.shows(slot)), [Some(other), Some(at)]);
    assert!(b.rays.given_back(at, ""));
    assert_eq!([40, 5000].map(|slot| b.shows(slot)), [Some(other), empty]);
    // The copy's place borrows another view: its own slot, which a program may find by the number, has no mark any more.
    b.nothing(60);
    b.copy(60, 5000);
    assert_eq!((b.v.of(5000), b.shows(5000), b.mark(5000)), (60, None, 0));
    // And one that borrowed gets its own again for a structure.
    b.copy(40, 5000);
    assert_eq!((b.v.of(5000), b.shows(5000), b.mark(5000)), (5000, Some(other), MARK));
    // A place that lends its slot and becomes a structure's: who borrowed it does not show that.
    b.copy(60, 5001);
    assert_eq!(b.v.of(5001), 60);
    b.view(60, other);
    assert_eq!((b.v.of(5001), b.mark(5001), b.mark(60)), (5001, 0, MARK));
    b.quiet();
}

#[test]
fn turned_off_a_slot_shows_an_empty_texture_as_before() {
    let Some(b) = Bench::new(false) else { return };
    b.v.scenes_of(b.rays.clone());
    let at = b.take();
    b.view(40, at);
    b.copy(40, 5000);
    b.build(at, true);
    b.frames(WAIT + 1);
    assert_eq!((b.shows(40), b.mark(40), b.v.of(5000)), (None, 0, 40));
    b.quiet();
}

#[test]
fn threads_leave_no_slot_with_a_structure_that_is_gone() {
    let Some(b) = Bench::new(true) else { return };
    b.v.scenes_of(b.rays.clone());
    let places: Vec<u64> = (0..8).map(|_| b.take()).collect();
    std::thread::scope(|s| {
        let (b, places) = (&b, &places);
        for t in 0..2u32 {
            s.spawn(move || (0..3000).for_each(|n| if n % 7 == 6 { b.nothing(100 * t + n % 5) } else { b.view(100 * t + n % 5, places[(n % 8) as usize]) }));
        }
        s.spawn(move || (0..3000).for_each(|n| b.build(places[n % 8], n % 11 != 0)));
        s.spawn(move || (0..3000).for_each(|_| b.frames(1)));
    });
    places.iter().take(4).for_each(|&at| assert!(b.rays.given_back(at, "")));
    for slot in [0, 1, 2, 3, 4, 100, 101, 102, 103, 104] {
        match b.v.scene_in(slot) {
            None => assert_eq!(b.mark(slot), 0),
            Some((address, shown)) => {
                assert!(shown == b.rays.nothing || shown == address && b.rays.may_be_walked(address));
                assert!(!places[..4].contains(&shown));
                assert_eq!(b.mark(slot), MARK);
            }
        }
    }
    b.quiet();
}
