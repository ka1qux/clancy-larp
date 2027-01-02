//! The recorder's part of [`super::super::rays`]: structures are built, brought up to date, made smaller, and bound.
use super::super::rays::{self, ALLOW_COMPACTION, ALLOW_UPDATE, Built, Geometry, Inputs, NOWHERE, PACKED_HEAD, Program as Step, SMALL_HEAD, TOP};
use super::super::records;
use super::*;
use crate::system::pieces;

/// Room for builds to work in, at first: each context that records has some. A build that needs more gets it, and builds that do not fit beside each
/// other run one after the other.
const BENCH: u64 = 32 << 20;
/// The same on a card with little memory ([`super::super::card::small`]): there are eight of them, and what is left over in one is of use to nobody else.
const BENCH_SMALL: u64 = 8 << 20;
/// A larger one, made for one large build, goes when none has asked for so much in that time: kept for good, those of all recorders held up to 512 MiB
/// of the card in players' sessions, where 256 do.
const LARGE_FOR: Duration = Duration::from_secs(20);
/// `CLANCY_NATIVE_BUILDS_ROOM_MB`: so many MiB at first on every card.
fn bench_bytes() -> u64 {
    static SAID: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let said = *SAID.get_or_init(|| std::env::var("CLANCY_NATIVE_BUILDS_ROOM_MB").ok().and_then(|v| v.trim().parse().ok()).filter(|mib| (1..=256).contains(mib)));
    begins_with(said, super::super::card::small())
}
fn begins_with(said: Option<u64>, small: bool) -> u64 {
    said.map_or(if small { BENCH_SMALL } else { BENCH }, |mib| mib.next_power_of_two() << 20)
}
/// Threads of a group of our programs, and what one thread of the unpacking of triangles does.
const THREADS: u32 = 64;
const TRIANGLES_A_THREAD: u32 = 2;

/// `CLANCY_NATIVE_RAY_INPUTS_ANEW=0`: a structure's input that no buffer is announced for is not copied where another copy lies in the same 64 KiB.
fn inputs_anew() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| super::super::stays_on("CLANCY_NATIVE_RAY_INPUTS_ANEW"))
}

/// Memory of the card's for what lies between the engine's data and a structure: unpacked triangles and corners, the builder's own notes, and
/// the sizes structures can be made smaller to. What one build wrote there is of no use to the next.
pub(super) struct Bench {
    buffer: ID3D12Resource,
    va: u64,
    bytes: u64,
    used: u64,
    /// When a build asked for more than there is at first ([`bench_bytes`]) last.
    large: Instant,
}

impl Bench {
    /// Whether another one is to take its place for a build of `bytes`: it is too small, or has been larger than needed for long and nothing lies on it.
    /// `first`: how large they are at first.
    fn is_over(&self, bytes: u64, first: u64, now: Instant) -> bool {
        bytes > self.bytes || (self.used == 0 && self.bytes > first && bytes <= first && now.saturating_duration_since(self.large) >= LARGE_FOR)
    }
}

/// A structure the engine wants built.
struct Job {
    of: Inputs,
    to: u64,
    /// It is there already and its corners moved.
    again: bool,
    /// The engine's buffer that takes the size it can be made smaller to (0: none).
    size_to: usize,
    of_file: bool,
}

/// One of our programs, with what it reads and writes.
struct Run {
    step: Step,
    words: Vec<u32>,
    from: [u64; 2],
    to: u64,
    /// The second thing it writes, if it does.
    beside: u64,
    groups: u32,
}

/// Builds that can run beside each other, and what has to run before them.
#[derive(Default)]
struct Batch {
    unpacking: Vec<Run>,
    /// What reads the same as the builds.
    beside: Vec<Run>,
    builds: Vec<Build>,
}

struct Build {
    to: u64,
    of: Inputs,
    again: bool,
    /// Instances, where they are on the card.
    instances: u64,
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    notes: u64,
    /// Where on the bench its smaller size goes, and the engine's buffer for that.
    size: Option<(u64, usize)>,
    /// The same for ours, if a file's is to be made smaller ([`rays::Rays::to_be_packed`]).
    packs: Option<u64>,
}

/// An address on the card as our programs take one: on 16 bytes, and what is left of it.
fn split(va: u64) -> (u64, u32) {
    (va & !15, (va & 15) as u32)
}

impl Recorder {
    /// The engine builds structures: for each its record (its sizes, the buffer for its smaller size, what it is made of), where it goes, and
    /// whether it is there already (empty: none of them).
    ///
    /// # Safety
    /// As [`Recorder::begin`]; records of the engine's.
    pub(crate) unsafe fn build(&mut self, records: &[usize], to: &[u64], again: &[u8]) {
        let job = |(i, (&record, &to)): (usize, (&usize, &u64))| {
            let again = again.get(i).is_some_and(|&a| a != 0);
            // SAFETY: the caller's.
            let (of, size_to) = unsafe { (get::<Inputs>(record + 0x28), get::<usize>(record + 0x20)) };
            let small = !again && of.kind != TOP && of.flags & ALLOW_COMPACTION != 0;
            Job { of, to, again, size_to: if small { size_to } else { 0 }, of_file: false }
        };
        let jobs: Vec<Job> = records.iter().zip(to).enumerate().map(job).collect();
        // SAFETY: the caller's.
        unsafe { self.structures(&jobs) };
    }

    /// The engine unpacks structures of the game's files: they are built out of the geometry that came with them.
    ///
    /// # Safety
    /// As [`Self::build`].
    pub(crate) unsafe fn unpack(&mut self, to: &[u64], records: &[usize]) {
        let shared = self.shared();
        let rays = &shared.rays;
        let known = records.iter().zip(to).filter(|(record, to)| **record != 0 && **to != 0);
        // SAFETY: the caller's.
        let jobs: Vec<Job> =
            known.map(|(&record, &to)| Job { of: rays.of_a_file(unsafe { get(record + 0x28) }), to, again: false, size_to: 0, of_file: true }).collect();
        // SAFETY: the caller's.
        unsafe { self.structures(&jobs) };
    }

    /// The engine makes structures smaller: from where, to where.
    ///
    /// # Safety
    /// As [`Recorder::begin`].
    pub(crate) unsafe fn make_small(&mut self, from: &[u64], to: &[u64]) {
        // SAFETY: the caller's, all the way down.
        unsafe {
            if from.is_empty() || !self.shared().rays.on() || !self.begin() {
                return;
            }
            self.barriers();
            let r = self.shared();
            let list = self.list();
            self.mark(clock::STRUCTURES, || "structures for rays".into());
            self.tracker.memory();
            self.tracker.emit(&list);
            for (&from, &to) in from.iter().zip(to) {
                let (Some((_, Some(source))), Some((room, _))) = (r.rays.at(from), r.rays.at(to)) else {
                    r.why("a structure to be made smaller that was never built, or has no memory of ours");
                    continue;
                };
                if source.flags & ALLOW_COMPACTION == 0 || source.small {
                    r.why("a structure to be made smaller that was not built for it");
                    self.structures(&[Job { of: Inputs::of_nothing(), to, again: false, size_to: 0, of_file: false }]);
                    continue;
                }
                debug_assert!(room != 0);
                list.CopyRaytracingAccelerationStructure(to, from, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT);
                r.rays.made_small(from, to);
                r.rays.counts.made_small.fetch_add(1, Relaxed);
            }
            rays::barrier(&list);
            self.tracker.memory();
            self.worked = true;
        }
    }

    /// Files' structures whose sizes are known by now are made smaller ([`rays::Rays::to_be_packed`]).
    ///
    /// # Safety
    /// As [`Recorder::begin`], which was just called.
    unsafe fn pack(&mut self) {
        let r = self.shared();
        let copies = r.rays.to_be_packed();
        if copies.is_empty() {
            return;
        }
        let list = self.list();
        self.mark(clock::STRUCTURES, || "structures for rays".into());
        self.tracker.memory();
        self.tracker.emit(&list);
        for [from, to] in copies {
            // SAFETY: the caller's list; both places are there until it has run.
            unsafe { list.CopyRaytracingAccelerationStructure(to, from, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT) };
        }
        rays::barrier(&list);
        self.tracker.memory();
        self.worked = true;
    }

    /// The structure an entry of a table names. One that was never built is one with nothing in it.
    ///
    /// # Safety
    /// As [`Recorder::begin`].
    pub(super) unsafe fn structure_of(&mut self, n: usize, i: usize, entry: u32) -> u64 {
        let r = self.shared();
        // SAFETY: the caller's.
        match unsafe { self.structure_named(n, i, entry) } {
            // (An address given out again, or one whose structure of instances could not be built and has an empty one of triangles: a program that gets
            // such a one for its rays may take the card with it.)
            Some(at) if r.rays.at(at).is_some_and(|(_, built)| built.is_some_and(|b| !b.top)) => {
                r.why("a structure of triangles where a program wants one of instances");
                r.rays.nothing
            }
            Some(at) if r.rays.at(at).is_some_and(|(_, built)| built.is_some()) => {
                r.rays.used(at);
                at
            }
            // (Nothing is shown there, or nobody built it. While a world loads the engine's programs name structures it has memory for and has never
            // had built: there is nothing in them.)
            other => {
                if let Some(at) = other
                    && r.rays.on()
                {
                    if r.rays.at(at).is_some() {
                        r.rays.counts.early.fetch_add(1, Relaxed);
                    } else {
                        r.why_of("a structure for rays where none has memory", || format!("{at:#x}"));
                    }
                }
                r.rays.nothing
            }
        }
    }

    /// The address in the record there, whether something is built at it or not.
    ///
    /// # Safety
    /// As [`Recorder::begin`].
    pub(super) unsafe fn structure_named(&mut self, n: usize, i: usize, entry: u32) -> Option<u64> {
        // SAFETY: the caller's; a record of ours has eight words.
        let at = unsafe {
            let record = self.cell(n, i, entry).record;
            if record == 0 { None } else { records::structure_of(&get::<records::Words>(record as usize)) }
        };
        at.filter(|&at| at != 0)
    }

    unsafe fn structures(&mut self, jobs: &[Job]) {
        // SAFETY: the caller's, all the way down.
        unsafe {
            if jobs.is_empty() || !self.shared().rays.on() || !self.begin() {
                return;
            }
            self.barriers();
            let r = self.shared();
            if jobs.iter().any(|j| j.of.kind == TOP) {
                self.pack();
            }
            let mut batch = Batch::default();
            for job in jobs {
                if let Err(why) = self.prepare(&mut batch, job) {
                    if r.rays.at(job.to).is_none() {
                        r.why_of(&why, || format!("{}: {} of {}{}", r.rays.whereabouts(job.to), if job.of.kind == TOP { "instances" } else { "geometries" }, job.of.count, if job.again { ", again" } else { "" }));
                    } else {
                        r.why(&why);
                    }
                    // Rays may come to it nevertheless: then there is nothing in it.
                    if let Some((room, None)) = r.rays.at(job.to)
                        && room >= r.rays.least
                        && job.of.count != 0
                    {
                        let _ = self.prepare(&mut batch, &Job { of: Inputs::of_nothing(), to: job.to, again: false, size_to: 0, of_file: false });
                    }
                }
            }
            self.finish(&mut batch);
            if listing::rays() {
                for job in jobs.iter().filter(|j| j.of.kind == TOP) {
                    let mut instances = vec![0u8; 64 * job.of.count as usize];
                    if r.space.read(r.space.title_address(job.of.at), instances.as_mut_ptr(), instances.len() as u64) {
                        listing::lay(format!("-top-{:x}.bin", job.to), instances);
                    }
                }
            }
            if listing::on() {
                let pipe = if self.compute_queue { Pipe::Async } else { Pipe::Compute };
                let what: Vec<String> = jobs.iter().map(|j| format!("{:#x}{} of {}", j.to, if j.again { " again" } else { "" }, j.of.count)).collect();
                self.write_down(pipe, &format!("structures {}", what.join(", ")), None, None, None);
            }
        }
    }

    /// Keeps all that rays can hit for files beside the frame's list, if it is wanted ([`listing::rays`]).
    ///
    /// # Safety
    /// As [`Recorder::begin`].
    pub(crate) unsafe fn keep_rays(&mut self) {
        // SAFETY: the caller's; buffers that live as long as the renderer.
        unsafe {
            if !listing::rays() || !self.begin() {
                return;
            }
            self.barriers();
            let (list, r) = (self.list(), self.shared());
            self.tracker.memory();
            self.tracker.emit(&list);
            for (end, buffer, bytes) in r.rays.all() {
                listing::keep(&list, &r.device, end.into(), buffer, 0, bytes);
            }
            listing::lay("-structures.txt".into(), r.rays.text().into_bytes());
            listing::lay("-past.txt".into(), r.rays.past().into_bytes());
            self.tracker.memory();
            self.worked = true;
        }
    }

    /// The card's address of bytes of the engine's (0: they are nowhere).
    fn on_card(&self, address: u64, len: u64) -> u64 {
        let space = &self.shared().space;
        let address = space.title_address(address);
        let missing = !space.backed(address, len) || inputs_anew() && space.only_copied(address, len);
        if address != 0 && missing && pieces::around(address as usize).is_none() {
            // (Streamed memory, and its buffer is gone: see [`Space::copy_for_now`](super::super::space::Space::copy_for_now). It is copied for each
            // build: that there is memory in the same 64 KiB says only that something of it was copied.)
            if let Err(why) = space.copy_for_now(address, len) {
                self.shared().why_of("a ray structure's input is gone", || why.clone());
                return 0;
            }
        } else {
            self.reach("a ray structure's input", address, len);
        }
        space.va(address)
    }

    /// Room on the bench, which was seen to have it.
    fn bench(&mut self, bytes: u64) -> u64 {
        let b = self.bench.as_mut().expect("a bench");
        let at = b.used;
        b.used = (at + bytes).next_multiple_of(256);
        debug_assert!(b.used <= b.bytes);
        b.va + at
    }

    /// Adds a job to those that can run beside each other. What is in the way of it runs first.
    unsafe fn prepare(&mut self, batch: &mut Batch, job: &Job) -> Result<(), String> {
        let r = self.shared();
        let all = &r.rays;
        let (room, before) = all.at(job.to).ok_or("a structure without memory of ours")?;
        let top = job.of.kind == TOP;
        if all.is_packed(job.to) {
            return Err("a structure built anew where a smaller one was made of it".into());
        }
        // SAFETY: the caller's: geometry the engine has described.
        let geometries = unsafe { job.of.geometries() };
        let sum = job.of.sum(&geometries);
        let again = job.again && before.is_some_and(|b| b.sum == sum && b.flags & ALLOW_UPDATE != 0 && all.may_be_updated(top, b.flags, job.of.wanted()));
        // (Asked now: what the engine was told once may have been for fewer instances.)
        let sizes = all.sizes(&job.of, &geometries);
        if !again && sizes[0] > room {
            return Err("a structure that takes more than its memory".into());
        }
        let notes = sizes[if again { 2 } else { 1 }].max(256).next_multiple_of(256);

        // Where everything is, before anything is written down of it.
        let instances = if top { self.on_card(job.of.at, 64 * u64::from(job.of.count)) } else { 0 };
        if top && job.of.count != 0 && instances == 0 {
            return Err("a structure whose instances are nowhere".into());
        }
        let mut places = Vec::with_capacity(geometries.len());
        for g in &geometries {
            let [numbers, corners] = g.bytes();
            let numbers_at = if g.counts().0 != 0 { self.on_card(g.numbers_at(), numbers) } else { 0 };
            // (What says how to read small corners lies in front of them.)
            let head = if g.small() { SMALL_HEAD } else { 0 };
            let corners_at = match if corners != 0 { self.on_card(g.corners_at() - head, head + corners) } else { 0 } {
                0 => 0,
                at => at + head,
            };
            if numbers != 0 && g.counts().0 != 0 && numbers_at == 0 || corners != 0 && corners_at == 0 {
                return Err("a structure whose triangles are nowhere".into());
            }
            places.push([numbers_at, corners_at]);
        }

        if top && crash::asked() {
            // SAFETY: the caller's.
            unsafe { self.look_at(job) };
        }
        let descriptions = if top { 64 * u64::from(job.of.count) } else { 0 };
        let needs = notes + 512 + descriptions + geometries.iter().map(|g| g.unpacked().iter().sum::<u64>()).sum::<u64>();
        // SAFETY: the caller's.
        unsafe { self.make_room(batch, needs, job.to) }?;
        let mut build = Build { to: job.to, of: job.of, again, instances, geometries: Vec::with_capacity(geometries.len()), notes: 0, size: None, packs: None };
        let triangles: u32 = geometries.iter().map(Geometry::triangles).sum();
        let kept = if top { 4 * u64::from(job.of.count) } else { 4 * (geometries.len() as u64 + 2) + 36 * u64::from(triangles) };
        let is = Built { flags: job.of.wanted(), sum, small: again && before.is_some_and(|b| b.small), top };
        let place = all.built(job.to, is, kept, top);

        let mut first = 0;
        for (i, (g, &[mut numbers_at, mut corners_at])) in geometries.iter().zip(&places).enumerate() {
            let [numbers, corners] = g.unpacked();
            if numbers != 0 {
                let to = self.bench(numbers);
                let (from, at) = split(numbers_at);
                let end = self.end_of(g.numbers_at(), at);
                let words = vec![g.triangles(), at, end, g.counts().1, u32::from(g.turned())];
                batch.unpacking.push(Run { step: Step::Triangles, words, from: [from; 2], to, beside: 0, groups: g.triangles().div_ceil(THREADS * TRIANGLES_A_THREAD) });
                numbers_at = to;
            } else if g.turned() {
                r.why("a geometry whose triangles are turned and not packed");
            }
            if corners != 0 {
                let to = self.bench(corners);
                let (from, at) = split(corners_at - SMALL_HEAD);
                let end = self.end_of(g.corners_at() - SMALL_HEAD, at);
                let words = vec![g.counts().1, at, end, g.stride() as u32, 0];
                batch.unpacking.push(Run { step: Step::Corners, words, from: [from; 2], to, beside: 0, groups: g.counts().1.div_ceil(THREADS) });
                corners_at = to;
            }
            // (Rows of four floats, in the record itself.)
            let rows = match g.transform() {
                0 => [1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                // SAFETY: the caller's.
                at => unsafe { get(at as usize) },
            };
            let moved = if g.transform() == 0 {
                0
            } else {
                let (at, to) = self.room(48, 16);
                // SAFETY: room for them.
                unsafe { to.cast::<[f32; 12]>().write_unaligned(rows) };
                r.views.tables.va + at
            };
            build.geometries.push(g.for_card([moved, numbers_at, corners_at]));
            if place != NOWHERE {
                let ((from, at), (others, numbers_from)) = (split(corners_at), split(numbers_at));
                let here = if g.counts().1 == 0 { 0 } else { g.triangles() };
                let mut words: Vec<u32> = rows.iter().map(|f| f.to_bits()).collect();
                words.extend([here, first, i as u32, geometries.len() as u32]);
                words.extend([g.corners_format(), if g.small() { 12 } else { g.stride() as u32 }, at, g.counts().1]);
                words.extend([g.number_bytes(), numbers_from, place, triangles]);
                let of_nothing = r.nothing.va;
                let from = [if from == 0 { of_nothing } else { from }, if others == 0 { of_nothing } else { others }];
                batch.beside.push(Run { step: Step::Positions, words, from, to: all.pool(), beside: 0, groups: here.div_ceil(THREADS).max(1) });
            }
            first += g.triangles();
        }
        if top && job.of.count != 0 {
            let (table, [low, high, entries, led]) = all.places();
            let (from, at) = split(instances);
            let words = vec![job.of.count, at, place, low, high, entries, led];
            let beside = self.bench(descriptions);
            build.instances = beside;
            batch.unpacking.push(Run { step: Step::Instances, words, from: [from, table], to: all.pool(), beside, groups: job.of.count.div_ceil(THREADS) });
        }
        build.notes = self.bench(notes);
        if job.size_to != 0 {
            build.size = Some((self.bench(8), job.size_to));
        } else if job.of_file && all.wants_size(&job.of, room) {
            build.packs = Some(self.bench(8));
        }
        batch.builds.push(build);

        let c = &all.counts;
        if top {
            c.of_instances.fetch_add(1, Relaxed);
            c.instances.fetch_add(job.of.count.into(), Relaxed);
        } else {
            if again { &c.updated } else { &c.built }.fetch_add(1, Relaxed);
            c.anew.fetch_add(u64::from(job.again && !again), Relaxed);
            c.of_files.fetch_add(u64::from(job.of_file), Relaxed);
            c.triangles.fetch_add(triangles.into(), Relaxed);
        }
        Ok(())
    }

    /// What the instances of a structure name that the builder must not see ([`crash`]): read from the card's memory, slowly.
    unsafe fn look_at(&self, job: &Job) {
        let r = self.shared();
        for i in 0..job.of.count {
            let mut d = [0u32; 16];
            // SAFETY: our own words; memory that was seen to be there.
            if !unsafe { r.space.read(r.space.title_address(job.of.at + 64 * u64::from(i)), d.as_mut_ptr().cast(), 64) } {
                r.why("instances that cannot be read");
                return;
            }
            let at = u64::from(d[14]) | u64::from(d[15]) << 32;
            let bad = match r.rays.at(at) {
                Some((_, Some(built))) if built.flags & !0x3f == 0 => None,
                Some((_, Some(_))) => Some("an instance of a structure with odd flags"),
                Some((_, None)) => Some("an instance of a structure nobody built"),
                None if at == 0 => Some("an instance of no structure"),
                None if r.rays.holds(at) => Some("an instance of a structure that was given back or never taken"),
                None => Some("an instance of a structure that is not ours"),
            };
            if let Some(why) = bad {
                r.why_of(why, || format!("{i} of {} for {:#x}: {d:x?}", job.of.count, job.to));
            }
            if d[..12].iter().any(|f| f & 0x7f80_0000 == 0x7f80_0000) {
                r.why_of("an instance that lies nowhere", || format!("{i} of {} for {:#x}: {d:x?}", job.of.count, job.to));
            }
        }
    }

    /// How far a program of ours may read from an address of the engine's on, counted from the 16 bytes it lies in (`at` behind them).
    fn end_of(&self, address: u64, at: u32) -> u32 {
        let space = &self.shared().space;
        (space.room(space.title_address(address)) + u64::from(at)).min(0xffff_fff0) as u32 & !3
    }

    /// Sees to it that the bench has room for a build. (`to`: what is built there twice is built one after the other.)
    unsafe fn make_room(&mut self, batch: &mut Batch, bytes: u64, to: u64) -> Result<(), String> {
        let full = self.bench.as_ref().is_none_or(|b| b.used + bytes > b.bytes);
        if full || batch.builds.iter().any(|b| b.to == to) {
            // SAFETY: the caller's.
            unsafe { self.finish(batch) };
        }
        let (first, now) = (bench_bytes(), Instant::now());
        if self.bench.as_ref().is_none_or(|b| b.is_over(bytes, first, now)) {
            let r = self.shared();
            let bytes = bytes.next_power_of_two().max(first);
            let buffer = rays::own_buffer(&r.device, bytes)?;
            // SAFETY: a plain query.
            let va = unsafe { buffer.GetGPUVirtualAddress() };
            let counts = &r.rays.counts;
            counts.bench_bytes.fetch_add(bytes, Relaxed);
            if let Some(old) = self.bench.replace(Bench { buffer, va, bytes, used: 0, large: now }) {
                counts.bench_bytes.fetch_sub(old.bytes, Relaxed);
                r.rays.no_longer(old.buffer);
            } else {
                counts.benches.fetch_add(1, Relaxed);
            }
        } else if bytes > first
            && let Some(b) = &mut self.bench
        {
            b.large = now;
        }
        Ok(())
    }

    /// Records everything of a batch.
    unsafe fn finish(&mut self, batch: &mut Batch) {
        let batch = std::mem::take(batch);
        if let Some(b) = &mut self.bench {
            b.used = 0;
        }
        if batch.builds.is_empty() {
            return;
        }
        let r = self.shared();
        let list = self.list();
        self.mark(clock::STRUCTURES, || "structures for rays".into());
        self.tracker.memory();
        self.tracker.emit(&list);
        // SAFETY: the caller's list; buffers that live as long as it runs; programs of ours, whose root signature has these parameters.
        unsafe {
            let run = |runs: &[Run]| {
                let mut last = None;
                for step in runs {
                    if last != Some(step.step) {
                        last = Some(step.step);
                        list.SetPipelineState(r.rays.program(step.step));
                    }
                    list.SetComputeRoot32BitConstants(0, step.words.len() as u32, step.words.as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, step.from[0]);
                    list.SetComputeRootShaderResourceView(2, step.from[1]);
                    list.SetComputeRootUnorderedAccessView(3, step.to);
                    list.SetComputeRootUnorderedAccessView(4, if step.beside != 0 { step.beside } else { step.to });
                    list.Dispatch(step.groups, 1, 1);
                }
            };
            if !batch.unpacking.is_empty() || !batch.beside.is_empty() {
                list.SetComputeRootSignature(&r.rays.signature);
                self.state = 0;
                self.sets[1] = Set::default();
            }
            if !batch.unpacking.is_empty() {
                run(&batch.unpacking);
                rays::barrier(&list);
                r.rays.counts.unpacked.fetch_add(batch.unpacking.iter().filter(|r| r.step != Step::Instances).count() as u64, Relaxed);
            }
            run(&batch.beside);
            let at_once = r.rays.at_once();
            if at_once.is_some() && !batch.beside.is_empty() {
                rays::barrier(&list);
            }
            for (i, b) in batch.builds.iter().enumerate() {
                if at_once.is_some_and(|most| i != 0 && i % most == 0) {
                    rays::barrier(&list);
                }
                self.crumb(|| format!("build {:#x} kind {} of {} flags {:#x}{}", b.to, b.of.kind, b.of.count, b.of.wanted(), if b.again { " again" } else { "" }));
                let flags = if b.again { r.rays.again(b.of.wanted()) } else { b.of.wanted() };
                let count = if b.of.kind == TOP { b.of.count } else { b.geometries.len() as u32 };
                let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: b.to,
                    Inputs: rays::inputs(b.of.kind, flags, count, b.instances, &b.geometries),
                    SourceAccelerationStructureData: if b.again { b.to } else { 0 },
                    ScratchAccelerationStructureData: b.notes,
                };
                let size = b.size.map(|(at, _)| at).or(b.packs).map(|at| D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                    DestBuffer: at,
                    InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
                });
                list.BuildRaytracingAccelerationStructure(&desc, size.as_ref().map(std::slice::from_ref));
            }
            rays::barrier(&list);
            for b in batch.builds.iter().filter(|b| b.of.kind == TOP) {
                if self.take_instances(&list, b.to, b.instances, b.of.count) {
                    self.state = 0;
                    self.sets[1] = Set::default();
                }
            }
            // The engine's processor reads the sizes some frames from now. Until then they say nothing.
            let mut copied = false;
            for (at, object) in batch.builds.iter().filter_map(|b| b.size) {
                let address = r.space.title_address(self.arguments_in(object, 0));
                self.reach("a ray structure's size", address, 8);
                if let Some(p) = r.space.pointer(address) {
                    p.cast::<u64>().write_unaligned(0);
                }
                let (Some((buffer, to)), Some(bench)) = (r.space.place(address), &self.bench) else {
                    r.why("a structure's smaller size has nowhere to go");
                    continue;
                };
                list.CopyBufferRegion(buffer, to, &bench.buffer, at - bench.va, 8);
                copied = true;
            }
            for (at, structure) in batch.builds.iter().filter_map(|b| b.packs.map(|at| (at, b.to))) {
                if let (Some((buffer, to)), Some(bench)) = (r.rays.size_goes(structure), &self.bench) {
                    list.CopyBufferRegion(buffer, to, &bench.buffer, at - bench.va, 8);
                    copied = true;
                }
            }
            if copied {
                rays::barrier(&list);
            }
        }
        self.tracker.memory();
        self.worked = true;
    }
}

/// (The least a packed buffer is, for a source that says nothing.)
const _: () = assert!(PACKED_HEAD == 12 && NOWHERE == u32::MAX);

#[cfg(test)]
mod tests {
    use super::super::super::testgpu::Gpu;
    use super::*;

    /// A bench made for a large build stays while such builds come, and while something lies on it; then a small one takes its place.
    #[test]
    fn a_large_bench_goes_when_nothing_large_was_built_for_a_while() {
        let Some(gpu) = Gpu::get() else { return };
        let buffer = rays::own_buffer(&gpu.device, 256).unwrap();
        let began = Instant::now();
        let mut b = Bench { buffer, va: 0, bytes: 4 * BENCH, used: 0, large: began };
        assert!(b.is_over(4 * BENCH + 1, BENCH, began) && !b.is_over(1, BENCH, began));
        let later = began + LARGE_FOR;
        assert!(b.is_over(BENCH, BENCH, later) && !b.is_over(BENCH + 1, BENCH, later));
        b.used = 256;
        assert!(!b.is_over(1, BENCH, later));
        (b.used, b.bytes) = (0, BENCH);
        assert!(!b.is_over(1, BENCH, later), "the usual one stays");
        assert!(b.is_over(1, BENCH_SMALL, later) && !b.is_over(BENCH_SMALL + 1, BENCH_SMALL, later), "on a small card that is a large one");
        assert_eq!(gpu.complaints(), Vec::<String>::new());
    }

    #[test]
    fn a_small_card_gives_less_room_to_builds_unless_somebody_says_how_much() {
        assert_eq!([begins_with(None, false), begins_with(None, true)], [BENCH, BENCH_SMALL]);
        assert_eq!([begins_with(Some(12), false), begins_with(Some(32), true)], [16 << 20, 32 << 20]);
    }
}
