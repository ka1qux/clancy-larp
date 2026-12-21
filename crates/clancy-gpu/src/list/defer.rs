//! Deferred translation of the title's command lists (`CLANCY_DEFER_LISTS`,
//! off by default).
//!
//! Off, every call of the title's on one of its lists is translated where
//! it is made, on the title's recording thread, into the list's host list
//! (`crate::draw`, `crate::barriers`). On a processor the title keeps busy
//! that translation is most of its recording threads' time. On, the hot
//! calls are written as compact records into a buffer the list owns, and a
//! few threads of ours translate them into the host list, in order, while
//! the title records on.
//!
//! # Which calls are deferred
//!
//! Draws, indexed draws, dispatches (plain, `DispatchX`, mesh), the
//! pipeline, topology, viewports, scissors, blend factor, stencil
//! reference, depth bounds, quad sample mask, descriptor heaps, descriptor
//! tables, root constants, root views, vertex and index buffers, render
//! targets, legacy and enhanced barriers, the list's upload blocks
//! (`allocate_upload`: the memory is handed out at once, only the draw
//! state's note of it waits) and the close.
//!
//! Every other call (copies, clears, resolves, queries, indirect
//! executions, value writes and waits, pipeline syncs, markers, the reset,
//! and every call of the layer's own that reaches the list through
//! `crate::list`'s accessors) first has the list translated up to where it
//! stands ([`Core::settle`]) and then runs as before, where it is made.
//! So is an enhanced barrier call whose groups cannot be copied whole
//! ([`snapshot_groups`]).
//!
//! # What is copied at the call
//!
//! Everything the call passes by pointer: viewports, scissors, the blend
//! factor, root constants, vertex and index buffer views, render target
//! handles, barriers and barrier groups with their records, heap lists.
//! Everything the call reads from memory or state that is the title's
//! thread's or that the title may write again right after the call: the
//! render and depth target views' records (title descriptor memory read at
//! the call on the console as on PC), the note the title's table fill left
//! for the thread (`crate::tablefill::noted`), the size the engine stored
//! for a root view on the thread (`crate::rootsize::bound`). Counters and
//! notes that time the title's calls (`count_draw`, `crate::pipeline::bound`)
//! are made at the call too.
//!
//! What the GPU reads when the list runs is read when the record is
//! translated, as the inline path reads it when the call is made: the
//! entries of shader-visible descriptor tables, root view and vertex
//! memory, upload blocks. On the console the GPU reads those when it runs
//! the list, after the submission, so the title writes none of them
//! between the call and the submission that it means the GPU not to see;
//! translation is always done before the submission is sent.
//!
//! # Lifetimes
//!
//! Every object a record names (pipeline, heaps, the resources of
//! barriers and of target views) gets a reference at the call ([`Held`]).
//! The references are let go only on a thread of the title's (the one
//! that settles the list after its close, resets it, or releases it),
//! never on a worker, and only once the list is translated through its
//! close, so an object the draw state still names from an earlier record
//! stays alive for every later one. The list itself is reached by workers
//! only through [`Work::target`] under the list's work lock: the list's
//! drop clears it under that lock ([`Core::forget`]), waiting for a worker
//! in the middle of a batch.
//!
//! # Ordering
//!
//! One thread records a list at a time (D3D12's rule, the title's), so
//! records are appended in call order. Translation takes them out under
//! the list's work lock, oldest first, and holds that lock for as long as
//! it translates, so at most one thread translates a list at a time and
//! the host list sees the calls in the order they were made. Lists are
//! independent: two lists translate on two workers at once, as two of the
//! title's threads record them at once today.
//!
//! # Flush points and the submission
//!
//! [`Core::settle`] takes the work lock (waiting for a worker in the middle
//! of a batch, whose priority is raised above normal while anyone waits)
//! and translates whatever is left on the calling thread. It is called by
//! every accessor of `crate::list` that hands out the host list or draw
//! state, by every non-deferred call, by the reset and by the submission
//! (`crate::queue`'s execute settles every list it is given before it
//! takes anything from them). A call made while translating (a record's
//! own translation reaching an accessor) settles nothing.
//!
//! # Fallbacks
//!
//! Without workers (none could be started) lists are not deferred at all;
//! the switch says why once. A list made with the switch on stays deferred
//! for its life; calls the records do not cover are translated inline as
//! above.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, TryLockError};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::Barrier;
use crate::descriptor::RtvRecord;
use crate::draw::{IndexView, VertexView};
use crate::object::This;

/// Records that may wait before a worker is asked to translate them, in
/// words: some tens of draws with their state.
const CHUNK_WORDS: usize = 1024;

/// A record's payload is at most this many words (24 bits of its header).
const MOST_WORDS: usize = (1 << 24) - 1;

/// Whether `CLANCY_DEFER_LISTS` asks for deferred translation (`1`, `on`,
/// `true`, `yes`; anything else, or unset, is off).
fn asked(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| {
        v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
    })
}

/// The workers for `cpus` logical processors: half of them, from 2 to 6;
/// `CLANCY_DEFER_WORKERS` (1 to 16) in place of that.
fn worker_count(cpus: usize, asked: Option<&str>) -> usize {
    asked
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| (1..=16).contains(n))
        .unwrap_or((cpus / 2).clamp(2, 6))
}

/// The shared workers, if the switch is on and they started; asked once.
fn shared() -> Option<&'static Arc<Pool>> {
    static POOL: OnceLock<Option<Arc<Pool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        if !asked(std::env::var("CLANCY_DEFER_LISTS").ok().as_deref()) {
            return None;
        }
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
        let count = worker_count(cpus, std::env::var("CLANCY_DEFER_WORKERS").ok().as_deref());
        match Pool::start(count, "clancy-lists") {
            Some(pool) => {
                tracing::info!(workers = count, "command lists: deferred translation on (CLANCY_DEFER_LISTS)");
                Some(pool)
            }
            None => {
                tracing::warn!(
                    "command lists: CLANCY_DEFER_LISTS refused: no translation thread could be started; lists are \
                     translated where they are recorded"
                );
                None
            }
        }
    })
    .as_ref()
}

/// A core for a new list at `target`, if deferred translation is on.
pub(super) fn core_for(target: usize, ops: Ops) -> Option<Arc<Core>> {
    shared().map(|pool| Core::new(target, ops, Some(pool.clone())))
}

/// What a list's translation calls: a record's translation on the list at
/// `target`, and the end of a run of records on a thread.
#[derive(Clone, Copy)]
pub(super) struct Ops {
    pub(super) translate: fn(usize, &Rec<'_>),
    pub(super) batch_done: fn(usize),
}

// ---------------------------------------------------------------------------
// Records

/// One call of the title's as a record: what its translation needs, every
/// slice in it copied into the list's buffer by [`encode`].
#[derive(Clone, Copy)]
pub(super) enum Rec<'a> {
    Pipeline(This),
    Topology(u32),
    Viewports(&'a [D3D12_VIEWPORT]),
    Scissors(&'a [RECT]),
    BlendFactor(Option<[f32; 4]>),
    StencilRef(u32),
    DepthBounds(f32, f32),
    QuadMask(u64),
    Heaps(&'a [This]),
    Table { compute: bool, slot: u32, handle: u64, noted: Option<u64> },
    Constants { compute: bool, slot: u32, offset: u32, values: &'a [u32] },
    View { compute: bool, slot: u32, address: u64, size: u64 },
    IndexBuffer(Option<IndexView>),
    VertexBuffers { start: u32, views: &'a [VertexView] },
    ClearVertexBuffers { start: u32, count: u32 },
    Targets { handles: &'a [u64], depth: u64, views: &'a [RtvRecord], depth_view: Option<RtvRecord> },
    UploadBlock { at: u64, len: u64 },
    Draw { vertices: u32, instances: u32, first: u32, first_instance: u32 },
    DrawIndexed { indices: u32, instances: u32, first: u32, base: i32, first_instance: u32 },
    Dispatch { x: u32, y: u32, z: u32, threads: bool },
    DispatchMesh { x: u32 },
    Barriers(&'a [Barrier]),
    /// Enhanced barrier groups as [`snapshot_groups`] copied them.
    BarrierGroups { count: u32, words: &'a [u64] },
    Close,
}

/// Types copied into and read in place from a record's words.
///
/// # Safety
/// Plain data of alignment at most 8, any bit pattern a value.
unsafe trait Plain: Copy {}
// SAFETY: plain words and pointers, alignments 4 and 8.
unsafe impl Plain for u32 {}
unsafe impl Plain for u64 {}
unsafe impl Plain for f32 {}
unsafe impl Plain for This {}
unsafe impl Plain for D3D12_VIEWPORT {}
unsafe impl Plain for RECT {}
unsafe impl Plain for VertexView {}
unsafe impl Plain for IndexView {}
unsafe impl Plain for RtvRecord {}
unsafe impl Plain for Barrier {}

const _: () = {
    assert!(align_of::<RtvRecord>() <= 8 && align_of::<Barrier>() <= 8 && align_of::<VertexView>() <= 8);
    assert!(align_of::<D3D12_VIEWPORT>() <= 8 && align_of::<RECT>() <= 8 && align_of::<IndexView>() <= 8);
};

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Pipeline = 1,
    Topology,
    Viewports,
    Scissors,
    BlendFactor,
    StencilRef,
    DepthBounds,
    QuadMask,
    Heaps,
    Table,
    Constants,
    View,
    IndexBuffer,
    VertexBuffers,
    ClearVertexBuffers,
    Targets,
    UploadBlock,
    Draw,
    DrawIndexed,
    Dispatch,
    DispatchMesh,
    Barriers,
    BarrierGroups,
    Close,
}

const OPS: [Op; 24] = [
    Op::Pipeline,
    Op::Topology,
    Op::Viewports,
    Op::Scissors,
    Op::BlendFactor,
    Op::StencilRef,
    Op::DepthBounds,
    Op::QuadMask,
    Op::Heaps,
    Op::Table,
    Op::Constants,
    Op::View,
    Op::IndexBuffer,
    Op::VertexBuffers,
    Op::ClearVertexBuffers,
    Op::Targets,
    Op::UploadBlock,
    Op::Draw,
    Op::DrawIndexed,
    Op::Dispatch,
    Op::DispatchMesh,
    Op::Barriers,
    Op::BarrierGroups,
    Op::Close,
];

fn pair(low: u32, high: u32) -> u64 {
    u64::from(low) | u64::from(high) << 32
}

fn halves(word: u64) -> (u32, u32) {
    (word as u32, (word >> 32) as u32)
}

/// Appends `items`' bytes to `words`, padded to a whole word.
fn put<T: Plain>(words: &mut Vec<u64>, items: &[T]) {
    let bytes = size_of_val(items);
    let start = words.len();
    words.resize(start + bytes.div_ceil(8), 0);
    // SAFETY: `bytes` bytes of plain data into as many fresh bytes of the
    // vector; the regions are distinct.
    unsafe {
        std::ptr::copy_nonoverlapping(items.as_ptr().cast::<u8>(), words[start..].as_mut_ptr().cast::<u8>(), bytes)
    };
}

/// `count` items of `T` at word `*at` of `payload` (moved past them), or
/// none if the payload is too short.
fn take<'a, T: Plain>(payload: &'a [u64], at: &mut usize, count: usize) -> Option<&'a [T]> {
    let bytes = count.checked_mul(size_of::<T>())?;
    let words = bytes.div_ceil(8);
    let rest = payload.get(*at..*at + words)?;
    *at += words;
    if count == 0 {
        return Some(&[]);
    }
    // SAFETY: `rest` holds `bytes` bytes, 8-aligned, which `put` wrote
    // from items of `T` (plain, alignment at most 8).
    Some(unsafe { std::slice::from_raw_parts(rest.as_ptr().cast::<T>(), count) })
}

/// Appends `rec` to `words`; false (nothing appended) for a record too
/// large for one header.
pub(super) fn encode(rec: &Rec<'_>, words: &mut Vec<u64>) -> bool {
    let start = words.len();
    words.push(0);
    let (op, arg) = match *rec {
        Rec::Pipeline(p) => {
            words.push(p as u64);
            (Op::Pipeline, 0)
        }
        Rec::Topology(t) => (Op::Topology, t),
        Rec::Viewports(v) => {
            put(words, v);
            (Op::Viewports, v.len() as u32)
        }
        Rec::Scissors(r) => {
            put(words, r);
            (Op::Scissors, r.len() as u32)
        }
        Rec::BlendFactor(f) => {
            if let Some(f) = f {
                put(words, &f[..]);
            }
            (Op::BlendFactor, u32::from(f.is_some()))
        }
        Rec::StencilRef(r) => (Op::StencilRef, r),
        Rec::DepthBounds(min, max) => {
            words.push(pair(min.to_bits(), max.to_bits()));
            (Op::DepthBounds, 0)
        }
        Rec::QuadMask(m) => {
            words.push(m);
            (Op::QuadMask, 0)
        }
        Rec::Heaps(h) => {
            put(words, h);
            (Op::Heaps, h.len() as u32)
        }
        Rec::Table { compute, slot, handle, noted } => {
            words.extend_from_slice(&[u64::from(compute) | u64::from(noted.is_some()) << 1, handle, noted.unwrap_or(0)]);
            (Op::Table, slot)
        }
        Rec::Constants { compute, slot, offset, values } => {
            words.push(pair(u32::from(compute), offset));
            words.push(values.len() as u64);
            put(words, values);
            (Op::Constants, slot)
        }
        Rec::View { compute, slot, address, size } => {
            words.extend_from_slice(&[u64::from(compute), address, size]);
            (Op::View, slot)
        }
        Rec::IndexBuffer(v) => {
            if let Some(v) = v {
                put(words, &[v][..]);
            }
            (Op::IndexBuffer, u32::from(v.is_some()))
        }
        Rec::VertexBuffers { start: first, views } => {
            words.push(views.len() as u64);
            put(words, views);
            (Op::VertexBuffers, first)
        }
        Rec::ClearVertexBuffers { start: first, count } => {
            words.push(u64::from(count));
            (Op::ClearVertexBuffers, first)
        }
        Rec::Targets { handles, depth, views, depth_view } => {
            words.push(depth);
            words.push(pair(views.len() as u32, u32::from(depth_view.is_some())));
            put(words, handles);
            put(words, views);
            if let Some(d) = depth_view {
                put(words, &[d][..]);
            }
            (Op::Targets, handles.len() as u32)
        }
        Rec::UploadBlock { at, len } => {
            words.extend_from_slice(&[at, len]);
            (Op::UploadBlock, 0)
        }
        Rec::Draw { vertices, instances, first, first_instance } => {
            words.extend_from_slice(&[pair(vertices, instances), pair(first, first_instance)]);
            (Op::Draw, 0)
        }
        Rec::DrawIndexed { indices, instances, first, base, first_instance } => {
            words.extend_from_slice(&[pair(indices, instances), pair(first, base as u32), u64::from(first_instance)]);
            (Op::DrawIndexed, 0)
        }
        Rec::Dispatch { x, y, z, threads } => {
            words.extend_from_slice(&[pair(x, y), u64::from(z)]);
            (Op::Dispatch, u32::from(threads))
        }
        Rec::DispatchMesh { x } => (Op::DispatchMesh, x),
        Rec::Barriers(b) => {
            put(words, b);
            (Op::Barriers, b.len() as u32)
        }
        Rec::BarrierGroups { count, words: groups } => {
            words.extend_from_slice(groups);
            (Op::BarrierGroups, count)
        }
        Rec::Close => (Op::Close, 0),
    };
    let len = words.len() - start - 1;
    if len > MOST_WORDS {
        words.truncate(start);
        return false;
    }
    words[start] = op as u64 | (len as u64) << 8 | u64::from(arg) << 32;
    true
}

/// The records in `words`, oldest first, as [`encode`] wrote them.
pub(super) struct Records<'a> {
    words: &'a [u64],
}

impl<'a> Records<'a> {
    pub(super) fn new(words: &'a [u64]) -> Self {
        Records { words }
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Rec<'a>;

    fn next(&mut self) -> Option<Rec<'a>> {
        let (&header, rest) = self.words.split_first()?;
        let len = (header >> 8 & MOST_WORDS as u64) as usize;
        let Some(payload) = rest.get(..len) else {
            // (Never: records are written whole.)
            self.words = &[];
            return None;
        };
        self.words = &rest[len..];
        decode(header, payload).or_else(|| {
            debug_assert!(false, "a deferred record that does not read back");
            self.words = &[];
            None
        })
    }
}

fn decode(header: u64, p: &[u64]) -> Option<Rec<'_>> {
    let op = *OPS.get((header as u8 as usize).checked_sub(1)?)?;
    let arg = (header >> 32) as u32;
    let n = arg as usize;
    let mut at = 0;
    let word = |i: usize| p.get(i).copied();
    Some(match op {
        Op::Pipeline => Rec::Pipeline(word(0)? as This),
        Op::Topology => Rec::Topology(arg),
        Op::Viewports => Rec::Viewports(take(p, &mut at, n)?),
        Op::Scissors => Rec::Scissors(take(p, &mut at, n)?),
        Op::BlendFactor => Rec::BlendFactor(if arg != 0 {
            let f: &[f32] = take(p, &mut at, 4)?;
            Some([f[0], f[1], f[2], f[3]])
        } else {
            None
        }),
        Op::StencilRef => Rec::StencilRef(arg),
        Op::DepthBounds => {
            let (min, max) = halves(word(0)?);
            Rec::DepthBounds(f32::from_bits(min), f32::from_bits(max))
        }
        Op::QuadMask => Rec::QuadMask(word(0)?),
        Op::Heaps => Rec::Heaps(take(p, &mut at, n)?),
        Op::Table => {
            let flags = word(0)?;
            Rec::Table {
                compute: flags & 1 != 0,
                slot: arg,
                handle: word(1)?,
                noted: (flags & 2 != 0).then_some(word(2)?),
            }
        }
        Op::Constants => {
            let (compute, offset) = halves(word(0)?);
            let count = word(1)? as usize;
            at = 2;
            Rec::Constants { compute: compute != 0, slot: arg, offset, values: take(p, &mut at, count)? }
        }
        Op::View => Rec::View { compute: word(0)? != 0, slot: arg, address: word(1)?, size: word(2)? },
        Op::IndexBuffer => Rec::IndexBuffer(if arg != 0 { Some(take::<IndexView>(p, &mut at, 1)?[0]) } else { None }),
        Op::VertexBuffers => {
            let count = word(0)? as usize;
            at = 1;
            Rec::VertexBuffers { start: arg, views: take(p, &mut at, count)? }
        }
        Op::ClearVertexBuffers => Rec::ClearVertexBuffers { start: arg, count: word(0)? as u32 },
        Op::Targets => {
            let depth = word(0)?;
            let (views, has_depth) = halves(word(1)?);
            at = 2;
            let handles = take(p, &mut at, n)?;
            let views = take(p, &mut at, views as usize)?;
            let depth_view = if has_depth != 0 { Some(take::<RtvRecord>(p, &mut at, 1)?[0]) } else { None };
            Rec::Targets { handles, depth, views, depth_view }
        }
        Op::UploadBlock => Rec::UploadBlock { at: word(0)?, len: word(1)? },
        Op::Draw => {
            let ((vertices, instances), (first, first_instance)) = (halves(word(0)?), halves(word(1)?));
            Rec::Draw { vertices, instances, first, first_instance }
        }
        Op::DrawIndexed => {
            let ((indices, instances), (first, base)) = (halves(word(0)?), halves(word(1)?));
            Rec::DrawIndexed { indices, instances, first, base: base as i32, first_instance: word(2)? as u32 }
        }
        Op::Dispatch => {
            let (x, y) = halves(word(0)?);
            Rec::Dispatch { x, y, z: word(1)? as u32, threads: arg != 0 }
        }
        Op::DispatchMesh => Rec::DispatchMesh { x: arg },
        Op::Barriers => Rec::Barriers(take(p, &mut at, n)?),
        Op::BarrierGroups => Rec::BarrierGroups { count: arg, words: p },
        Op::Close => Rec::Close,
    })
}

// ---------------------------------------------------------------------------
// Enhanced barrier groups

/// The most groups and records per group a call's groups are copied with
/// (`crate::barriers`' bounds); a call past them is translated inline.
const MOST_GROUPS: u32 = 256;
const MOST_RECORDS: u32 = 1024;
/// `D3D12_BARRIER_GROUP`'s kinds and their records' sizes.
const GROUP_TEXTURE: u32 = 1;
const GROUP_BUFFER: u32 = 2;
const TEXTURE_RECORD: usize = 64;
const BUFFER_RECORD: usize = 40;
/// Where a record names its resource: texture `(sync, access, layout)`
/// pairs before it, buffer `(sync, access)`.
const TEXTURE_RESOURCE_AT: usize = 24;
const BUFFER_RESOURCE_AT: usize = 16;

/// Copies `count` barrier groups at `groups` into `out` (each group's kind
/// and count in one word, then its records), and the resources they name
/// into `held`; false (with `out` as it was) for groups that are not all
/// of the two known kinds with records within bounds, which the call
/// translates inline.
pub(super) fn snapshot_groups(count: u32, groups: *const u8, out: &mut Vec<u64>, held: &mut Vec<This>) -> bool {
    if groups.is_null() || count == 0 || count > MOST_GROUPS {
        return false;
    }
    let start = (out.len(), held.len());
    for i in 0..count as usize {
        // SAFETY: the title passes `count` groups of 16 bytes: kind, count,
        // records.
        let (kind, records, at) = unsafe {
            let g = groups.add(16 * i);
            (g.cast::<u32>().read_unaligned(), g.add(4).cast::<u32>().read_unaligned(), g.add(8).cast::<*const u8>().read_unaligned())
        };
        let (size, resource_at) = match kind {
            GROUP_TEXTURE => (TEXTURE_RECORD, TEXTURE_RESOURCE_AT),
            GROUP_BUFFER => (BUFFER_RECORD, BUFFER_RESOURCE_AT),
            _ => (0, 0),
        };
        if size == 0 || at.is_null() || records == 0 || records > MOST_RECORDS {
            out.truncate(start.0);
            held.truncate(start.1);
            return false;
        }
        out.push(pair(kind, records));
        let bytes = size * records as usize;
        let first = out.len();
        out.resize(first + bytes / 8, 0);
        // SAFETY: the group holds `records` records of `size` bytes; the
        // destination is as long, fresh.
        unsafe { std::ptr::copy_nonoverlapping(at, out[first..].as_mut_ptr().cast::<u8>(), bytes) };
        for r in 0..records as usize {
            let resource = out[first + (r * size + resource_at) / 8];
            if resource != 0 {
                held.push(resource as This);
            }
        }
    }
    true
}

/// The groups a [`Rec::BarrierGroups`] copied, laid out as the title
/// passed them (`D3D12_BARRIER_GROUP`s) with their records in `words`:
/// valid while `words` is.
pub(super) fn groups_view(count: u32, words: &[u64]) -> Vec<[u64; 2]> {
    let mut groups = Vec::with_capacity(count as usize);
    let mut at = 0;
    while groups.len() < count as usize {
        let Some(&head) = words.get(at) else { break };
        let (kind, records) = halves(head);
        let size = if kind == GROUP_TEXTURE { TEXTURE_RECORD } else { BUFFER_RECORD };
        let len = size * records as usize / 8;
        if words.len() < at + 1 + len {
            break;
        }
        groups.push([head, words[at + 1..].as_ptr() as u64]);
        at += 1 + len;
    }
    groups
}

// ---------------------------------------------------------------------------
// References

/// A reference to one of our objects, taken at a call and let go when the
/// list no longer needs it.
pub(super) struct Held(This);

// SAFETY: the reference count is atomic; the object is let go through its
// own release, which any thread may call.
unsafe impl Send for Held {}

impl Held {
    pub(super) fn new(object: This) -> Self {
        crate::object::add_ref(object);
        Held(object)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: a live object of ours (this reference keeps it), whose
        // table's third slot is its release.
        unsafe {
            let release: extern "system" fn(This) -> u32 = std::mem::transmute(*(*self.0).table().add(2));
            release(self.0);
        }
    }
}

// ---------------------------------------------------------------------------
// A list's records and their translation

thread_local! {
    /// The thread is translating records: accessors called meanwhile do
    /// not settle the list again.
    static TRANSLATING: Cell<bool> = const { Cell::new(false) };
}

/// Marks the thread translating until dropped.
struct Translating(bool);

impl Translating {
    fn enter() -> Self {
        Translating(TRANSLATING.replace(true))
    }
}

impl Drop for Translating {
    fn drop(&mut self) {
        TRANSLATING.set(self.0);
    }
}

/// Records the title made and nobody has taken yet.
#[derive(Default)]
struct Pending {
    words: Vec<u64>,
    held: Vec<Held>,
}

/// The translating side of a list, behind its work lock.
pub(super) struct Work {
    /// The list's address; 0 once it is gone ([`Core::forget`]).
    target: usize,
    /// The batch being translated (the pending words swapped out).
    batch: Vec<u64>,
    /// References of records taken, let go at the settle after the close.
    held: Vec<Held>,
    /// The close was translated (since the last reopen).
    closed: bool,
}

/// What a deferred list keeps for its records and their translation.
pub(super) struct Core {
    pending: Mutex<Pending>,
    work: Mutex<Work>,
    /// Given to the workers and not yet taken by one.
    queued: AtomicBool,
    ops: Ops,
    pool: Option<Arc<Pool>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Core {
    pub(super) fn new(target: usize, ops: Ops, pool: Option<Arc<Pool>>) -> Arc<Self> {
        Arc::new(Core {
            pending: Mutex::default(),
            work: Mutex::new(Work { target, batch: Vec::new(), held: Vec::new(), closed: false }),
            queued: AtomicBool::new(false),
            ops,
            pool,
        })
    }

    /// Appends `rec`, with references to the non-null `objects` it names;
    /// false (nothing kept) for a record too large, which the caller
    /// translates inline after a settle.
    pub(super) fn push(self: &Arc<Self>, rec: &Rec<'_>, objects: &[This]) -> bool {
        let words = {
            let mut pending = lock(&self.pending);
            if !encode(rec, &mut pending.words) {
                return false;
            }
            for &o in objects {
                if !o.is_null() && pending.held.last().is_none_or(|h| h.0 != o) {
                    pending.held.push(Held::new(o));
                }
            }
            pending.words.len()
        };
        if words >= CHUNK_WORDS || matches!(rec, Rec::Close) {
            self.schedule();
        }
        true
    }

    /// Asks a worker to translate what is pending, unless one is asked.
    fn schedule(self: &Arc<Self>) {
        if let Some(pool) = &self.pool
            && !self.queued.swap(true, Ordering::AcqRel)
        {
            pool.put(self.clone());
        }
    }

    /// Translates everything recorded so far before returning: waits for a
    /// worker that is translating the list (raised meanwhile) and
    /// translates the rest on this thread. After the close is translated,
    /// the references the records held are let go here. Nothing while the
    /// thread translates.
    pub(super) fn settle(&self) {
        if TRANSLATING.get() {
            return;
        }
        let mut work = match self.work.try_lock() {
            Ok(work) => work,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                let waiters = self.pool.as_ref().map(|p| &p.waiters);
                if let Some(w) = waiters {
                    w.fetch_add(1, Ordering::AcqRel);
                }
                let work = lock(&self.work);
                if let Some(w) = waiters {
                    w.fetch_sub(1, Ordering::AcqRel);
                }
                work
            }
        };
        self.drain(&mut work, None);
        let done = if work.closed { std::mem::take(&mut work.held) } else { Vec::new() };
        drop(work);
        drop(done);
    }

    /// The list was reset: settled first, then what its records held is
    /// let go and its translation starts over.
    pub(super) fn reopened(&self) {
        self.settle();
        let mut work = lock(&self.work);
        work.closed = false;
        let done = std::mem::take(&mut work.held);
        drop(work);
        drop(done);
    }

    /// The list is going away: what is pending is dropped untranslated, a
    /// worker in the middle of a batch is waited for, and none translates
    /// for it again.
    pub(super) fn forget(&self) {
        let mut work = lock(&self.work);
        work.target = 0;
        let done = (std::mem::take(&mut work.held), std::mem::take(&mut *lock(&self.pending)));
        drop(work);
        drop(done);
    }

    /// Translates the pending records in order until none is left, the
    /// work lock held by the caller. `pool`: a worker's, whose priority is
    /// raised while a settle waits.
    fn drain(&self, work: &mut Work, pool: Option<&Pool>) {
        let _translating = Translating::enter();
        let mut raised = false;
        let mut any = false;
        loop {
            {
                let mut pending = lock(&self.pending);
                if pending.words.is_empty() {
                    break;
                }
                std::mem::swap(&mut pending.words, &mut work.batch);
                work.held.append(&mut pending.held);
            }
            if work.target != 0 {
                for rec in Records::new(&work.batch) {
                    if !raised && pool.is_some_and(|p| p.waiters.load(Ordering::Acquire) > 0) {
                        raised = raise(true);
                    }
                    if matches!(rec, Rec::Close) {
                        work.closed = true;
                    }
                    (self.ops.translate)(work.target, &rec);
                    any = true;
                }
            }
            work.batch.clear();
        }
        if any {
            (self.ops.batch_done)(work.target);
        }
        if raised {
            raise(false);
        }
    }
}

/// Sets the calling worker's priority above normal (`up`) or back to
/// normal; whether it was set.
fn raise(up: bool) -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    let priority = if up { THREAD_PRIORITY_ABOVE_NORMAL } else { THREAD_PRIORITY_NORMAL };
    // SAFETY: the calling thread's pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) != 0 }
}

// ---------------------------------------------------------------------------
// Workers

/// The translation threads and the lists given to them.
pub(super) struct Pool {
    lists: Mutex<VecDeque<Arc<Core>>>,
    ready: Condvar,
    /// Settles waiting for a worker now: workers translate above normal
    /// priority while any does.
    waiters: AtomicUsize,
    stop: AtomicBool,
}

impl Pool {
    /// Starts `count` workers at normal priority; `None` if not one started.
    pub(super) fn start(count: usize, name: &str) -> Option<Arc<Pool>> {
        let pool = Arc::new(Pool {
            lists: Mutex::default(),
            ready: Condvar::new(),
            waiters: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        });
        let mut started = 0;
        for i in 0..count {
            let p = pool.clone();
            match std::thread::Builder::new().name(format!("{name}-{i}")).spawn(move || p.serve()) {
                Ok(_) => started += 1,
                Err(e) => tracing::warn!("command lists: translation thread {i} of {count} not started: {e}"),
            }
        }
        (started > 0).then_some(pool)
    }

    fn put(&self, core: Arc<Core>) {
        lock(&self.lists).push_back(core);
        self.ready.notify_one();
    }

    /// The workers end once they find the queue empty.
    #[cfg(test)]
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.ready.notify_all();
    }

    fn serve(&self) {
        crate::overlay::warnings::note_recording_thread();
        loop {
            let core = {
                let mut lists = lock(&self.lists);
                loop {
                    if let Some(core) = lists.pop_front() {
                        break core;
                    }
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    lists = self.ready.wait(lists).unwrap_or_else(|e| e.into_inner());
                }
            };
            core.queued.store(false, Ordering::Release);
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut work = lock(&core.work);
                core.drain(&mut work, Some(self));
            }));
            if ran.is_err() {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::error!("command lists: a deferred translation failed on a worker (said once)"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
