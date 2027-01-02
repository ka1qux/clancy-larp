//! The engine's functions around structures for rays ([`super::super::rays`]): their memory, their sizes, those of the game's files, and what
//! builds, copies and unpacks them.
use super::super::rays::Inputs;
use super::*;

/// What is known of the engine here.
pub(super) mod place {
    /// Which half of the memory for records of structures that are built every frame is filled, and how far each is.
    pub(crate) const TRANSIENT_HALF: usize = 0x75A_4824;
    pub(crate) const TRANSIENT: usize = 0x75A_4810;
    /// Structures to be given back, by list: how many, and (behind four bytes) where they are, of [`GONE`] bytes each.
    pub(crate) const LISTS_GONE: usize = 0x840_A4D4;
    pub(crate) const GONE: usize = 0x30;
    /// The engine's import of the builder's question how big a structure gets.
    pub(crate) const SIZES: usize = 0x679_3F98;
    /// Where the engine copies the bytes of a file's structure into memory of its own, to bring them up to date from then on.
    pub(crate) const BYTES_COPIED: usize = 0x4EE_17BD;
    pub(crate) const BYTES_COPIED_CALL: [u8; 5] = [0xE8, 0x9E, 0xED, 0x05, 0x01];
    /// Where the engine asks for memory it cannot do without: it stops itself when there is none.
    pub(crate) const INSISTED: usize = 0x56A_BF96;
    pub(crate) const INSISTED_CALL: [u8; 5] = [0xE8, 0x95, 0x92, 0x9C, 0xFA];
    /// The one function that says how many materials of what rays may hit fit in a frame. Tables are made and filled by what it says. This is its
    /// answer for the smaller console, half of the other's.
    pub(crate) const MATERIALS_FIT: usize = 0x4EE_01C7;
    pub(crate) const MATERIALS_FIT_SMALL: [u8; 5] = [0xB8, 0x00, 0x20, 0x00, 0x00];
    pub(crate) const MATERIALS_FIT_LARGE: [u8; 5] = [0xB8, 0x00, 0x40, 0x00, 0x00];
    /// Of this frame: how many there are (16 bits), how many structures of files are new and how many may be, and the bytes of the engine's own.
    pub(crate) const MATERIALS_USED: usize = 0x840_D918;
    pub(crate) const FILES_NEW: usize = 0x840_D8E8;
    pub(crate) const FILES_NEW_MOST: usize = 0x840_D908;
    pub(crate) const BYTES_COUNTED: usize = 0x840_DB10;
    /// The most of those bytes, and how many of them wait to be given back.
    pub(crate) const BYTES_MOST: usize = 0x842_07F0;
    pub(crate) const BYTES_GOING: usize = 0x842_0800;
    /// The five places that take the latter from the former, each of seven bytes, before they look whether one more fits ([`keep_room`](super::keep_room)).
    pub(crate) const GOING_TAKEN_OFF: [(usize, [u8; 7]); 5] = [
        (0x29_1FE7, [0x4C, 0x2B, 0x15, 0x12, 0xE8, 0x18, 0x08]),
        (0x29_385E, [0x48, 0x2B, 0x0D, 0x9B, 0xCF, 0x18, 0x08]),
        (0x4EE_1547, [0x48, 0x2B, 0x15, 0xB2, 0xF2, 0x53, 0x03]),
        (0x503_C7D9, [0x48, 0x2B, 0x15, 0x20, 0x40, 0x3E, 0x03]),
        (0x4EE_28F6, [0x48, 0x2B, 0x15, 0x03, 0xDF, 0x53, 0x03]),
    ];
    /// Where the engine asks of a structure of a file that is new in the frame whether its geometry comes with it; it is counted among the new ones then, if
    /// there may be one more. (What the engine makes itself is counted there too, but goes past this call.) And the function that answers.
    pub(crate) const COMES_WITH: usize = 0x29_301D;
    pub(crate) const COMES_WITH_CALL: [u8; 5] = [0xE8, 0xCE, 0x5E, 0x07, 0x00];
    pub(crate) const HAS_GEOMETRY: usize = 0x30_8EF0;
}

slots! { O_MEMORY O_MEMORY_BACK O_FILE O_GONE O_STRETCH }

thread_local! {
    /// The engine takes the stretch it deals out by itself.
    static STRETCH: Cell<bool> = const { Cell::new(false) };
    /// What became of the new structure of a file the engine is at ([`comes_with`]).
    static TURN: Cell<Option<Turn>> = const { Cell::new(None) };
}

/// Whether a new structure of a file comes into the frame.
#[derive(Clone, Copy)]
enum Turn {
    Comes,
    /// It does not. So many new ones may be in a frame, which the engine is not to know until it is done with this one.
    Waits(u32),
}

fn put<T>(at: usize, value: T) {
    // SAFETY: the callers': a field or variable of the engine's, on a thread that may write it.
    unsafe { (at as *mut T).write_unaligned(value) };
}

/// Memory for a structure: how much, and whether from the heap for everything (else a piece of the engine's own stretch).
extern "system" fn memory(bytes: u64, of_heap: u8) -> u64 {
    let Some(s) = STATE.get() else { return 0 };
    let rays = &s.r.rays;
    // (With ray tracing off a structure is as big as nothing.)
    if bytes == 0 && !rays.on() {
        return 0;
    }
    if of_heap != 0 {
        let at = if STRETCH.get() { rays.take_stretch(bytes) } else { rays.take(bytes) };
        return at.unwrap_or_else(|| {
            s.r.why("no memory for a structure");
            0
        });
    }
    if let Some(at) = rays.instead_of_piece(bytes) {
        return at;
    }
    let at = original!(O_MEMORY, fn(u64, u8) -> u64, bytes, of_heap);
    if at == 0 || rays.piece(at, bytes) {
        return at;
    }
    s.r.why("no memory behind a structure");
    original!(O_MEMORY_BACK, fn(u64) -> (), at);
    0
}

/// The same where the engine stops itself if there is none. With ray tracing off a structure takes nothing, which is no answer there: it gets the least
/// there is, and nothing is built in it.
extern "system" fn insisted(bytes: u64, of_heap: u8) -> u64 {
    let Some(s) = STATE.get() else { return 0 };
    memory(at_least(bytes, s.r.rays.on(), s.r.rays.least), of_heap)
}

fn at_least(bytes: u64, on: bool, least: u64) -> u64 {
    if bytes == 0 && !on { least } else { bytes }
}

/// It is given back.
extern "system" fn memory_back(at: u64) {
    if at != 0 && STATE.get().is_some_and(|s| s.r.rays.given_back(at, "given back")) {
        return;
    }
    original!(O_MEMORY_BACK, fn(u64) -> (), at);
}

/// The engine makes the stretch out of which it deals memory for structures by itself.
extern "system" fn stretch(bytes: u64) {
    STRETCH.set(true);
    original!(O_STRETCH, fn(u64) -> (), bytes);
    STRETCH.set(false);
    tracing::info!("PC renderer: the engine has {} MiB for structures it makes itself", bytes >> 20);
}

/// The API's answer to how big a structure gets: the device, the description, a stream of it (none here), where the answer goes.
pub(in crate::render) extern "system" fn sizes(_: usize, description: usize, _: usize, to: *mut [u64; 3]) {
    let mut answer = [0; 3];
    // SAFETY: the engine's description, alive for the call.
    listening("a structure's sizes", |s| answer = unsafe { s.r.rays.sizes_of(description) });
    // SAFETY: the engine's room for the answer.
    unsafe { to.write_unaligned(answer) };
}

/// A structure of one of the game's files is there: the engine's own function has written down where it is (its entry, which it returns).
#[allow(clippy::too_many_arguments, reason = "the engine's")]
extern "system" fn of_file(
    a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64, i: u64, j: u64, k: u64, l: u64, m: u64, n: u64, o: u64, p: u64, q: u64, r: u64, s: u64, t: u64, u: u64,
) -> usize {
    // SAFETY: the engine's variables, on the thread that fills them.
    let before = STATE.get().map(|s| unsafe { s.used() });
    let entry = original!(
        O_FILE,
        fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> usize,
        a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, q, r, s, t, u
    );
    if let Some((s, before)) = STATE.get().zip(before) {
        // SAFETY: as above.
        unsafe { s.turned(before, entry) };
    }
    // SAFETY: an entry of the engine's, which this thread has just written.
    listening("a file's structure", |s| unsafe { s.of_file(entry) });
    entry
}

/// Whether a file's structure that is new in the frame comes with its geometry. One that is to wait for a later frame finds that there may be no new ones in
/// this one: the engine leaves it out as it does with those above its own limit, before it has written anything down of it.
extern "system" fn comes_with(file: usize) -> u8 {
    let Some(s) = STATE.get() else { return 0 };
    // SAFETY: the engine's own function, with what the engine asks it; its variables, on the thread that fills them.
    unsafe {
        let with = std::mem::transmute::<usize, extern "system" fn(usize) -> u8>(s.base + place::HAS_GEOMETRY)(file);
        if with != 0 {
            s.takes_turns(file);
        }
        with
    }
}

/// Structures nobody uses any more are given back, list by list.
extern "system" fn gone(list: u32) {
    // SAFETY: the engine's own call, before it empties the list.
    listening("structures' end", |s| unsafe {
        s.how_full();
        s.gone(list);
    });
    original!(O_GONE, fn(u32) -> (), list);
}

/// In place of the copy of a file's structure into memory the engine has taken for it. Ours is built there from the geometry instead.
extern "system" fn bytes_copied(to: usize, from: usize, bytes: usize) -> usize {
    let ours = STATE.get().is_some_and(|s| s.r.rays.holds(to as u64) || s.r.rays.holds(from as u64));
    if ours {
        // (The entry forgets where the first one was.)
        listening("a file's structure", |s| {
            s.r.rays.given_back(from as u64, "copied away");
        });
    } else {
        // SAFETY: the engine's own copy.
        unsafe { std::ptr::copy_nonoverlapping(from as *const u8, to as *mut u8, bytes) };
    }
    to
}

/// The bytes the engine counts of an entry in each frame it is in: those of a file's structure, if it has one, and those of the engine's own beside it.
fn counted_as(of_file: u64, bytes: u32, own: u64) -> u64 {
    (if of_file != 0 { bytes.into() } else { 0 }) + (own & 0xffff_ffff_ffff)
}

/// An instance's flags for the API, from the engine's: seen from both sides, or which side is the front; nothing or everything of it is
/// opaque. (The engine has one more, for a way through structures only the console's builder makes.)
extern "system" fn instance_flags(of: u32) -> u64 {
    let side = if of & 4 != 0 { 1 } else { u64::from(of >> 2 & 2) };
    side | if of & 1 != 0 { 4 } else { u64::from(of << 2 & 8) }
}

impl State {
    /// The bytes of a structure in a file are of no use here. The entry names memory of ours in place of where they would be unpacked, and
    /// the engine has it "unpacked" there: built, from the geometry its record describes. One without a record is not there at all.
    ///
    /// Entries live in two tables: what a frame uses is moved over from the last one's, what stays behind is given back ([`State::gone`]).
    /// So an entry is known by what is in it; one that stands where another was says nothing about that one.
    ///
    /// # Safety
    /// `entry` is nothing or an entry of the engine's this thread may write.
    unsafe fn of_file(&self, entry: usize) {
        let rays = &self.r.rays;
        // SAFETY: the caller's.
        unsafe {
            if entry == 0 || get::<u32>(entry) >> 9 & 1 == 0 || rays.holds(get(entry + 0x20)) {
                return;
            }
            let record = get::<usize>(entry + 0x28);
            if record == 0 {
                self.r.why("a structure of a file without its geometry");
            }
            let at = if record == 0 || !rays.on() { None } else { rays.take_for_a_file(rays.size_of_a_file(record + 0x28)) };
            put(entry + 0x20, at.unwrap_or(0));
            if at.is_none() {
                put(entry + 0x18, 0u64);
            }
        }
    }

    /// The bytes of structures there is room for in a frame ([`keep_room`]).
    ///
    /// # Safety
    /// The engine's variables.
    unsafe fn most(&self) -> u64 {
        // SAFETY: the caller's.
        unsafe {
            let most = get::<u64>(self.base + place::BYTES_MOST);
            if ROOM_IS_KEPT.load(Relaxed) { most } else { most.saturating_sub(get(self.base + place::BYTES_GOING)) }
        }
    }

    /// How many materials and how many bytes the frame has so far.
    ///
    /// # Safety
    /// The engine's variables.
    unsafe fn used(&self) -> (u16, u64) {
        // SAFETY: the caller's.
        unsafe { (get(self.base + place::MATERIALS_USED), get(self.base + place::BYTES_COUNTED)) }
    }

    /// The engine is about to look whether one more new structure of a file may come into the frame.
    ///
    /// # Safety
    /// The engine's variables, on the thread that fills them.
    unsafe fn takes_turns(&self, file: usize) {
        // SAFETY: the caller's.
        unsafe {
            if !self.r.rays.waits(file, self.most()) {
                TURN.set(Some(Turn::Comes));
                return;
            }
            let new_most = self.base + place::FILES_NEW_MOST;
            TURN.set(Some(Turn::Waits(get(new_most))));
            put(new_most, 0u32);
        }
    }

    /// The engine is done with one of the frame's structures; `before`: what was [`used`](State::used) until then. One that waits has left its materials in
    /// the engine's list by now, which nobody names: the next one's go there instead. (Else hundreds that wait would fill that list with every frame.)
    ///
    /// # Safety
    /// As [`State::takes_turns`]; `entry` is nothing or the entry the engine has just made for it.
    unsafe fn turned(&self, before: (u16, u64), entry: usize) {
        match TURN.take() {
            None => {}
            // (The engine counts it from the next frame on. Until 3.1.11 what it had counted by now was asked, which is nothing: with room for two of them
            // two hundred came in, and as many went again.)
            // SAFETY: the caller's.
            Some(Turn::Comes) if entry != 0 => self.r.rays.came(unsafe { counted_as(get(entry + 0x20), get(entry + 0x38), get(entry + 0x40)) }),
            Some(Turn::Comes) => {}
            Some(Turn::Waits(new_most)) => {
                put(self.base + place::FILES_NEW_MOST, new_most);
                put(self.base + place::MATERIALS_USED, before.0);
            }
        }
    }

    /// How much of what the engine keeps for rays the frame took. What finds no room is left out of the frame, and its structure is given back: over
    /// a limit things come and go from frame to frame.
    ///
    /// # Safety
    /// The engine's variables.
    unsafe fn how_full(&self) {
        // SAFETY: the caller's.
        unsafe {
            let at = |place: usize| self.base + place;
            self.r.rays.full(
                u64::from(get::<u16>(at(place::MATERIALS_USED))),
                [get::<u32>(at(place::FILES_NEW)), get::<u32>(at(place::FILES_NEW_MOST))].map(u64::from),
                [get::<u64>(at(place::BYTES_COUNTED)), self.most()],
            );
        }
    }

    /// # Safety
    /// A list of the engine's, which this thread is about to empty.
    unsafe fn gone(&self, list: u32) {
        let list = self.base + place::LISTS_GONE + 16 * list as usize;
        // SAFETY: the caller's.
        unsafe {
            let (count, all) = (get::<u32>(list), get::<usize>(list + 4));
            for one in (0..count as usize).map(|i| all + place::GONE * i) {
                // (The engine gives back memory of its own itself; a file's belongs to the file.)
                if get::<u32>(one) & 1 != 0 && self.r.rays.given_back(get(one + 0x10), "its file is gone") {
                    put(one + 0x10, 0u64);
                }
            }
        }
    }
}

/// So many of the engine's things in a row.
///
/// # Safety
/// They are there, for as long as the call of the engine's lasts.
unsafe fn row<'a, T>(at: *const T, count: u32) -> &'a [T] {
    if at.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the caller's.
    unsafe { std::slice::from_raw_parts(at, count as usize) }
}

/// The engine builds structures: their records, where they go, for each whether it is there already, how many; memory for the builder's notes
/// (ours come with the recorder); whether they are of geometry.
///
/// # Safety
/// The engine's own call.
unsafe fn builds(r: &mut Recorder, records: *const usize, to: *const u64, again: *const u8, count: u32, bottoms: u8) {
    // SAFETY: the caller's; variables of the engine's.
    unsafe {
        if bottoms == 0
            && let Some(s) = STATE.get()
        {
            // The records of structures of instances are made anew each frame, in one half of their memory and then the other.
            let half = !get::<u32>(s.base + place::TRANSIENT_HALF) & 1;
            put(s.base + place::TRANSIENT_HALF, half);
            put(s.base + place::TRANSIENT + 8 * half as usize, 0u64);
            s.r.rays.counts.corners.look(s.base);
        }
        r.build(row(records, count), row(to, count), if bottoms == 0 { &[] } else { row(again, count) });
    }
}

own! {
    build(b: usize, records: *const usize, to: *const u64, again: *const u8, count: u32, _notes: u64, _bytes: u64, bottoms: u8) of b.wrapping_sub(GRAPHICS_BLOCK), false, |r| builds(r, records, to, again, count, bottoms);
    async_build(b: usize, records: *const usize, to: *const u64, again: *const u8, count: u32, _notes: u64, _bytes: u64, bottoms: u8) of b.wrapping_sub(COMPUTE_BLOCK), true, |r| builds(r, records, to, again, count, bottoms);
    make_small(b: usize, from: *const u64, to: *const u64, count: u32) of b.wrapping_sub(GRAPHICS_BLOCK), false, |r| r.make_small(row(from, count), row(to, count));
    async_make_small(b: usize, from: *const u64, to: *const u64, count: u32) of b.wrapping_sub(COMPUTE_BLOCK), true, |r| r.make_small(row(from, count), row(to, count));
    unpack(b: usize, _from: *const u64, to: *const u64, records: *const usize, count: u32) of b.wrapping_sub(GRAPHICS_BLOCK), false, |r| r.unpack(row(to, count), row(records, count));
    async_unpack(b: usize, _from: *const u64, to: *const u64, records: *const usize, count: u32) of b.wrapping_sub(COMPUTE_BLOCK), true, |r| r.unpack(row(to, count), row(records, count));
}

pub(super) fn hooks() -> Vec<Hook> {
    use entry::*;
    table! {
        0x249_0110 RBP_R15_R14 build;
        0x249_08F0 R15_R14_R13 make_small;
        0x249_0A20 R15_R14_R13 unpack;
        0xFE_4E50 RBP_R15_R14 async_build;
        0xBD_96A0 R15_R14_R13 async_make_small;
        0xEA_6C60 R15_R14_R13 async_unpack;

        0x7_5440 WHICH_HEAP memory O_MEMORY;
        0xBF_AFB0 RSI_20 memory_back O_MEMORY_BACK;
        0x5B1_A6E0 RSI_RDI_RBX_30 stretch O_STRETCH;
        0x29_1A00 RBP_R15_R14 of_file O_FILE;
        0xBF_AEA0 R15_R14_RSI gone O_GONE;
        0x55A_CEB0 FLAGS instance_flags;
    }
}

static ROOM_IS_KEPT: AtomicBool = AtomicBool::new(false);

/// The engine's room for structures is as large in every frame (`CLANCY_NATIVE_RAYS_STEADY=0`: as the engine has it).
///
/// It takes off what was given back and waits for some frames, as on a console that is still in the same memory. Here nearly all of it is of files, whose
/// structures have memory of ours, and what the engine deals out by itself never filled a quarter of its stretch. So nothing but harm came of it: whenever
/// some were given back the room shrank, others that had their place lost it and were given back too, and when the room was there again some frames later
/// hundreds came in at once and pushed out more. With a full room that never ended: a thousand structures and more were built a second, for a player who
/// stood still, and rays met other things in every tenth frame.
///
/// # Safety
/// As [`super::install`].
unsafe fn keep_room(base: usize) -> Result<(), String> {
    // (All or none: a room of two sizes would be worse than either.)
    // SAFETY: the caller's: bytes of the image's code.
    if let Some((at, _)) = place::GOING_TAKEN_OFF.iter().find(|(at, was)| unsafe { get::<[u8; 7]>(base + at) } != *was) {
        return Err(format!("other code at +{at:#x}"));
    }
    for (at, was) in &place::GOING_TAKEN_OFF {
        // (One instruction that does nothing, as long. What is compared behind it is made anew by that comparison.)
        // SAFETY: as above, and nothing of the engine's runs yet.
        unsafe { clancy_native_loader::patch(base + at, was, &[0x0F, 0x1F, 0x80, 0, 0, 0, 0]) }.map_err(|e| e.to_string())?;
    }
    ROOM_IS_KEPT.store(true, Relaxed);
    Ok(())
}

/// What is changed besides whole functions: the import, the one copy, and the one request for memory.
///
/// # Safety
/// As [`super::install`].
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    // SAFETY: the caller's: the image's table of imports, and a call in its code.
    unsafe {
        crate::engine::ray_rows::install(base, instance_flags);
        if let Err(why) = super::super::rays::room::install(base) {
            tracing::warn!("PC renderer: structures for rays keep the engine's room: {why}");
        }
        if super::super::stays_on("CLANCY_NATIVE_RAYS_STEADY")
            && let Err(why) = keep_room(base)
        {
            tracing::warn!("PC renderer: the room for structures shrinks by what was given back: {why}");
        }
        if super::super::rays::new_ones_wait()
            && let Err(why) = clancy_native_loader::call_site(base + place::COMES_WITH, &place::COMES_WITH_CALL, comes_with as *const () as usize)
        {
            tracing::warn!("PC renderer: new structures of files do not wait for room: {why}");
        }
        let was: [u8; 8] = get(base + place::SIZES);
        clancy_native_loader::patch(base + place::SIZES, &was, &(sizes as *const () as usize).to_le_bytes()).map_err(|e| format!("the import of a structure's sizes: {e}"))?;
        clancy_native_loader::call_site(base + place::INSISTED, &place::INSISTED_CALL, insisted as *const () as usize)
            .map_err(|e| format!("the memory the engine insists on: {e}"))?;
        clancy_native_loader::patch(base + place::MATERIALS_FIT, &place::MATERIALS_FIT_SMALL, &place::MATERIALS_FIT_LARGE)
            .map_err(|e| format!("how many materials rays may hit: {e}"))?;
        clancy_native_loader::call_site(base + place::BYTES_COPIED, &place::BYTES_COPIED_CALL, bytes_copied as *const () as usize)
            .map_err(|e| format!("the copy of a file's structure: {e}"))
    }
}

/// (An engine's description of a structure is the API's.)
const _: () = assert!(size_of::<Inputs>() == 24);

#[cfg(test)]
mod tests {
    #[test]
    fn memory_the_engine_insists_on_is_never_nothing_with_ray_tracing_off() {
        assert_eq!(super::at_least(0, false, 512), 512);
        assert_eq!(super::at_least(0x1000, false, 512), 0x1000);
        assert_eq!([0, 0x1000].map(|bytes| super::at_least(bytes, true, 512)), [0, 0x1000]);
    }
}
