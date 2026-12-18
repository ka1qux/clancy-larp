//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// The heap size by default: 128 MB.
const HEAP_DEFAULT: u64 = 128 << 20;

/// The heap size on a card with under [`SMALL_CARD`] of its own memory: the
/// buffers a frame makes come and go a few megabytes at a time, and a heap goes
/// back only when every piece of it is free (on a 6 GB card in a drive the
/// card's heaps of placed buffers held 380 MB free, with the card past its
/// budget). Half the size lets a heap empty sooner, and the spare kept empty is
/// half as large. Still twice [`MOST`].
const SMALL_CARD_HEAP: u64 = 64 << 20;
// Checked when the crate builds: twice the largest piece, and a whole number of steps.
const _: () = assert!(SMALL_CARD_HEAP >= 2 * MOST && SMALL_CARD_HEAP.is_multiple_of(STEP));
/// Cards under this get heaps of [`SMALL_CARD_HEAP`].
const SMALL_CARD: u64 = 10 << 30;

/// The heaps' size for the run ([`size_heaps`]).
static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// The heap size for a card of `dedicated` bytes of its own memory (0: unknown) and a size asked
/// for in `CLANCY_HEAP_MB` (MB; 32 to 512, a multiple of 32, else not asked).
fn heap_size_for(dedicated: u64, asked: Option<u64>) -> u64 {
    match asked.filter(|mb| (32..=512).contains(mb) && mb.is_multiple_of(32)) {
        Some(mb) => mb << 20,
        None if dedicated != 0 && dedicated < SMALL_CARD => SMALL_CARD_HEAP,
        None => HEAP_DEFAULT,
    }
}

/// Settles the heaps' size once, at the first heap, by the device's card: `CLANCY_HEAP_MB=<MB>`,
/// else [`SMALL_CARD_HEAP`] on a card under [`SMALL_CARD`], else [`HEAP_DEFAULT`]. A heap goes
/// back only once every piece in it is free, so heaps hold free space where pieces of short and
/// long life share them (a drive through the world left 1.2 GB free in 32 heaps of 128 MB);
/// smaller heaps empty more often. Not below [`MOST`], the largest piece.
fn size_heaps(device: &ID3D12Device) {
    SIZE.get_or_init(|| {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain queries of the device's adapter.
        let dedicated = unsafe {
            CreateDXGIFactory1::<IDXGIFactory4>()
                .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter>(device.GetAdapterLuid()))
                .and_then(|a| a.GetDesc())
                .map_or(0, |d| d.DedicatedVideoMemory as u64)
        };
        let asked = std::env::var("CLANCY_HEAP_MB").ok().and_then(|v| v.trim().parse::<u64>().ok());
        let size = heap_size_for(dedicated, asked);
        tracing::info!(mb = size >> 20, card_mb = dedicated >> 20, "placed buffers: heaps of this size");
        size
    });
}

/// The heaps' size ([`size_heaps`], settled before the first heap is made).
fn heap_size() -> u64 {
    SIZE.get().copied().unwrap_or(HEAP_DEFAULT)
}

/// The card's heaps of placed buffers with [`small_heaps`]: still the
/// largest piece ([`MOST`]).
const SMALL_HEAPS_CARD: u64 = 32 << 20;
/// The heaps of reserved buffers' tiles ([`Kind::CardTiles`]) with
/// [`small_heaps`]: two of streamed geometry's chunks of 4 MiB, or many of
/// ray tracing's of 1 MiB and 64 KiB. Each chunk lives as long as what it
/// backs; in smaller heaps fewer of them hold a heap.
const SMALL_HEAPS_TILES: u64 = 8 << 20;
/// PC-memory placed-buffer heap size (`Upload`, `ReadBack`, `Shared`) when
/// both `CLANCY_LOW_RAM` and `CLANCY_SESSION_GUARD` are active: still holds
/// the largest placed buffer (`MOST` = 32 MiB) while halving dead free space
/// and per-heap page-fault bursts.
const SMALL_PC_HEAP: u64 = 32 << 20;
// Checked when the crate builds: the largest piece fits, whole steps.
const _: () = assert!(SMALL_HEAPS_CARD >= MOST && SMALL_HEAPS_CARD.is_multiple_of(STEP));
const _: () = assert!(SMALL_HEAPS_TILES.is_multiple_of(STEP));
const _: () = assert!(SMALL_PC_HEAP >= MOST && SMALL_PC_HEAP.is_multiple_of(STEP));

/// `CLANCY_SMALL_HEAPS=1` on a card under [`SMALL_CARD`] (`crate::cardmem::small_card`, a
/// `--card-budget` under it counts): the card's heaps made from then on are smaller
/// ([`sized_for`]), and while the card's use is past its budget a quiet empty card heap goes
/// after one sweep, not [`QUIET_SWEEPS`] ([`sweeps_to_go`]). Off by default, and until the card
/// is known; settled once it is.
pub(crate) fn small_heaps() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(&on) = ON.get() {
        return on;
    }
    if crate::host::host_if_initialized().is_none() { return false; }
    if !*ASKED.get_or_init(|| crate::cardmem::guard_switch("CLANCY_SMALL_HEAPS")) {
        return false;
    }
    let Some(small) = crate::cardmem::small_card() else { return false };
    *ON.get_or_init(|| {
        tracing::info!(on = small, small_card = small, "placed buffers: smaller card heaps on a small card (CLANCY_SMALL_HEAPS)");
        small
    })
}

/// The size of a heap of `kind` made with the heaps' size `size`
/// ([`heap_size`]) and [`small_heaps`] `small`: never larger than `size`; the
/// kinds in the PC's memory keep it (upload memory's refills are sized by it).
fn sized_for(kind: Kind, size: u64, small: bool) -> u64 {
    match kind {
        Kind::Card if small => SMALL_HEAPS_CARD.min(size),
        Kind::CardTiles if small => SMALL_HEAPS_TILES.min(size),
        _ => size,
    }
}

/// Shrinks PC-memory heaps (`Upload`, `ReadBack`, `Shared`) to [`SMALL_PC_HEAP`]
/// when both low-RAM mode and session guard are active.
fn pc_heap_size(kind: Kind, size: u64, low_ram: bool, guard: bool) -> u64 {
    match kind {
        Kind::Upload | Kind::ReadBack | Kind::Shared if low_ram && guard => SMALL_PC_HEAP.min(size),
        _ => size,
    }
}

/// The size of a heap of `kind` made now for a piece of `len` bytes.
fn new_heap_size(kind: Kind, len: u64) -> u64 {
    let base = sized_for(kind, heap_size(), small_heaps());
    pc_heap_size(kind, base, crate::lowram::on(), crate::cardmem::session_guard()).max(len)
}

/// The largest buffer cut from a heap (larger ones are committed, as before).
const MOST: u64 = 32 << 20;
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// The card's memory, for the tiles of reserved buffers alone
    /// ([`tiles_kind`]).
    CardTiles = 4,
}

impl Kind {
    fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Kind::Card),
            1 => Some(Kind::Upload),
            2 => Some(Kind::ReadBack),
            3 => Some(Kind::Shared),
            4 => Some(Kind::CardTiles),
            _ => None,
        }
    }
}

/// The kind reserved buffers' tiles are taken from (`crate::sparse`): heaps
/// of their own ([`Kind::CardTiles`]); with `CLANCY_TILE_HEAPS=0` the card's
/// heaps every other placed buffer shares, as before. A tile chunk is of one size
/// and lives while the structure or geometry it backs does; the buffers cut
/// beside it (ray tracing's scratch, decoded inputs, indirect arguments) are
/// of every size and come and go every frame. Sharing heaps, a long-lived
/// chunk holds a heap the short-lived pieces left empty (a drive through the
/// world left 24-29% of the card's heaps free; apart, 20%: mv2, mv4).
pub(crate) fn tiles_kind() -> Kind {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("CLANCY_TILE_HEAPS").map_or(true, |v| v.trim() != "0");
        tracing::info!(on, "placed buffers: reserved buffers' tiles in heaps of their own (CLANCY_TILE_HEAPS)");
        on
    });
    if on { Kind::CardTiles } else { Kind::Card }
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if matches!(self, Kind::Card | Kind::CardTiles) { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }
}

struct Heap {
    heap: ID3D12Heap,
    /// Its bytes ([`new_heap_size`]).
    size: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
    // Sparse buffers use fixed-size chunks. Within a non-empty heap keep
    // one chunk size so every returned range can be used by its peers.
    tile_class: u64,
    /// The host's sweeps in a row that found this card heap with every piece
    /// free ([`let_go_quiet_spares`]); back to 0 when a piece is taken.
    quiet_sweeps: u8,
    /// Made ahead (`crate::ahead`) and no piece taken from it yet: counted
    /// in the reserve until one is or it goes.
    ahead: bool,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free_bytes == self.size
    }
}

/// Give memory pressure time to ease before another heap is asked for.
const HEAP_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Whether heaps of a kind may be made. Out of memory pauses creation for
/// [`HEAP_RETRY_DELAY`] and then lets one retry through at a time; any other
/// failure stops it for good. The number is the attempt's epoch: an attempt
/// begun before a failure cannot move the deadline or reopen creation,
/// whichever order the outstanding ones finish in.
enum HeapCreation {
    Ready(u64),
    Cooling(u64, Instant),
    Retrying(u64),
    Refused,
}

#[derive(Debug, PartialEq, Eq)]
enum CreationNotice {
    OutOfMemory,
    Refused,
}

impl HeapCreation {
    /// The epoch of an attempt allowed now, if one is. The caller holds the pool lock.
    fn begin(&mut self, now: impl FnOnce() -> Instant) -> Option<u64> {
        match *self {
            Self::Ready(epoch) => Some(epoch),
            Self::Cooling(epoch, until) if now() >= until => {
                *self = Self::Retrying(epoch);
                Some(epoch)
            }
            _ => None,
        }
    }

    fn failed(&mut self, attempt: u64, error: Option<HRESULT>, now: impl FnOnce() -> Instant) -> Option<CreationNotice> {
        if matches!(self, Self::Refused) {
            return None;
        }
        if error != Some(HRESULT(crate::object::E_OUTOFMEMORY)) {
            *self = Self::Refused;
            return Some(CreationNotice::Refused);
        }
        let notice = match *self {
            Self::Ready(epoch) if epoch == attempt => Some(CreationNotice::OutOfMemory),
            Self::Retrying(epoch) if epoch == attempt => None,
            _ => return None,
        };
        *self = Self::Cooling(attempt.wrapping_add(1), now() + HEAP_RETRY_DELAY);
        notice
    }

    fn succeeded(&mut self, attempt: u64) -> bool {
        if matches!(*self, Self::Retrying(epoch) if epoch == attempt) {
            *self = Self::Ready(attempt);
            true
        } else {
            false
        }
    }
}

struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Whether another heap of this kind may be made now.
    creation: HeapCreation,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

static POOLS: Mutex<[Pool; 5]> =
    Mutex::new([const { Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) } }; 5]);

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; 5]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit within it; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Out of memory pauses growth of that kind and admits
/// one retry at a time ([`HeapCreation`]).
///
/// Upload memory's heaps ([`gated`]) are made by one thread at a time, and
/// ahead where the kind is past three quarters taken with no spare
/// (`crate::ahead`, [`upload_heap_ahead`]): a take short of room while
/// another thread makes one waits for it to be installed and looks again,
/// and makes one itself only if there is still no room (or the wait ran
/// out). The maker's ticket is let go once its heap is installed, or on
/// any return without one. Two takes of another kind short of room at once
/// can make a heap each; one that empties goes by the rule for empty heaps,
/// as any other.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    size_heaps(device);
    let separate = kind == Kind::CardTiles && small_heaps() && r3_tiles();
    let size = new_heap_size(kind, len);
    let size = if separate { size.min(8 << 20).max(len) } else { size };
    let size = if (kind == Kind::Card || separate) && small_heaps() && crate::cardmem::session_guard() {
        allocation_size(kind, len, size)
    } else {
        size
    };
    take_sized(device, kind, len, size, if separate { len } else { 0 })
}

// The 8 GiB profile used to pin two 32 MiB card heaps for ~10 MiB
// of live buffers. Size growth in 6 MiB steps instead, and give 4 MiB
// sparse geometry chunks 1:1 4 MiB heaps (`CardTiles`) so freeing one
// district chunk never strands a 4 MiB empty half in an 8 MiB heap.
fn allocation_size(kind: Kind, len: u64, limit: u64) -> u64 {
    const UNIT: u64 = 6 << 20;
    let wanted = match kind {
        Kind::Card => len.next_multiple_of(UNIT),
        Kind::CardTiles => (4 << 20).max(len),
        _ => limit,
    };
    wanted.min(limit).max(len)
}

fn r3_tiles() -> bool {
    static R3: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if crate::host::host_if_initialized().is_none() { return false; }
    *R3.get_or_init(|| {
        let on = crate::cardmem::guard_switch("CLANCY_R3_TILES");
        tracing::info!(on, "R3 sparse buffer heaps by chunk size with elevated residency");
        on
    })
}

fn take_sized(device: &ID3D12Device, kind: Kind, len: u64, size: u64, tile_class: u64) -> Option<(ID3D12Heap, usize, u64)> {
    debug_assert!(size >= len);
    let gated = gated(kind);
    // This thread's turn to make one, once it has it (`crate::ahead`).
    let mut turn: Option<Option<crate::ahead::Ticket>> = None;
    let attempt = loop {
        {
            let mut pools = pools();
            let pool = &mut pools[kind as usize];
            if let Some(piece) = cut(pool, len, tile_class) {
                let ahead = gated && wants_ahead(pool);
                drop(pools);
                if ahead {
                    crate::ahead::ask(upload_heap_ahead);
                }
                return Some(piece);
            }
            if !gated || turn.is_some() {
                break pool.creation.begin(Instant::now)?;
            }
        }
        match crate::ahead::turn(UPLOAD_GATE) {
            crate::ahead::Turn::Make(ticket) => turn = Some(ticket),
            crate::ahead::Turn::Again => {}
        }
    };
    let heap = make_heap(device, kind, attempt, size)?;
    if gated {
        crate::ahead::made(crate::ahead::What::Heap, false);
    }
    let mut free = BTreeMap::new();
    if size > len {
        free.insert(len, size - len);
    }
    let made = Heap { heap: heap.clone(), size, free, tile_class, free_bytes: size - len, quiet_sweeps: 0, ahead: false };
    let number = install(kind, made, attempt);
    drop(turn);
    Some((heap, number, 0))
}

/// The name of upload memory's heaps at `crate::ahead`'s gate.
const UPLOAD_GATE: &str = "heaps of upload memory";

/// Whether heaps of `kind` are made by one thread at a time and ahead
/// (`crate::ahead`, `CLANCY_UPLOAD_AHEAD`): upload memory's.
fn gated(kind: Kind) -> bool {
    kind == Kind::Upload && crate::ahead::on()
}

/// A piece of `len` bytes cut from the fullest heap of `pool` that has a
/// free piece that long, first fit within it; `None` where none has.
fn cut(pool: &mut Pool, len: u64, tile_class: u64) -> Option<(ID3D12Heap, usize, u64)> {
    // First exact fit wins, as before. Never search the free ranges
    // of a heap which cannot beat a candidate already found.
    let mut best = None;
    let mut least = u64::MAX;
    for (i, slot) in pool.heaps.iter().enumerate() {
        let Some(h) = slot.as_ref() else { continue };
        if h.free_bytes >= least || h.free_bytes < len || (tile_class != h.tile_class && !h.empty()) {
            continue;
        }
        if let Some((&at, &n)) = h.free.iter().find(|&(_, &n)| n >= len) {
            least = h.free_bytes;
            best = Some((i, at, n));
            if least == len { break; }
        }
    }
    let (i, at, n) = best?;
    let h = pool.heaps[i].as_mut()?;
    h.tile_class = tile_class;
    h.free.remove(&at);
    if n > len {
        h.free.insert(at + len, n - len);
    }
    h.free_bytes -= len;
    h.quiet_sweeps = 0;
    if std::mem::take(&mut h.ahead) {
        crate::ahead::spent(h.size);
    }
    Some((h.heap.clone(), i, at))
}

/// When a heap made ahead went with no piece taken from it (ms of
/// `crate::host::now_ms`; 0: never): the low-RAM mode's sweep lets a quiet
/// spare go ([`let_go_quiet_spares`]), and one made again at once would
/// only go again.
static AHEAD_UNUSED_GONE: AtomicU64 = AtomicU64::new(0);
/// How long after that none is made ahead.
const AHEAD_REST_MS: u64 = 60_000;

/// Whether `pool` wants a heap made ahead (`crate::ahead`): past three
/// quarters of its heaps' bytes taken, none of them empty (the spare), the
/// reserve's bound and the PC's memory allow one, and none made ahead went
/// unused within [`AHEAD_REST_MS`].
fn wants_ahead(pool: &Pool) -> bool {
    let gone = AHEAD_UNUSED_GONE.load(Ordering::Relaxed);
    if gone != 0 && crate::host::now_ms() < gone + AHEAD_REST_MS {
        return false;
    }
    let (all, free, spare) = pool
        .heaps
        .iter()
        .flatten()
        .fold((0, 0, false), |(all, free, spare), h| (all + h.size, free + h.free_bytes, spare || h.empty()));
    crate::ahead::may_make(crate::ahead::past(all - free, all), spare, new_heap_size(Kind::Upload, 0))
}

// GPU-resident sparse geometry and acceleration data are not staging.
fn buffer_priority(kind: Kind, protect_tiles: bool) -> crate::residency::Priority {
    use crate::residency::Priority;
    match kind {
        Kind::Card => Priority::Critical,
        Kind::CardTiles if protect_tiles => Priority::Elevated,
        _ => Priority::Low,
    }
}

/// A heap of `kind` of `size` bytes made on the host, for creation attempt
/// `attempt`, with no lock held: counted, named, its residency set. `None`
/// where the host made none (said, and the kind's creation paused or
/// stopped, [`HeapCreation`]).
fn make_heap(device: &ID3D12Device, kind: Kind, attempt: u64, size: u64) -> Option<ID3D12Heap> {
    // (Also a retry after out of memory's rest: none on a removed device.)
    if crate::host::lost() {
        return None;
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card | Kind::CardTiles => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        // (Before the pools' lock: it may end the run.)
        if let Err(e) = &made
            && crate::host::creation_lost(e, "a heap of placed buffers' creation")
        {
            return None;
        }
        let error = made.err().map(|err| err.code());
        let notice = pools()[kind as usize].creation.failed(attempt, error, Instant::now);
        match notice {
            Some(CreationNotice::OutOfMemory) => tracing::warn!(
                kind = kind as usize,
                cooldown = ?HEAP_RETRY_DELAY,
                "out of memory making a heap for placed buffers: heaps of this kind paused, buffers committed meanwhile"
            ),
            Some(CreationNotice::Refused) => tracing::warn!(
                kind = kind as usize,
                ?error,
                "no heap for placed buffers: buffers of this kind are committed from now on"
            ),
            None => (),
        }
        return None;
    };
    crate::made::at("heap of placed buffers", size);
    crate::hostmem::heap_of_pieces(kind.place(), size);
    crate::residency::set_heap(
        device,
        &heap,
        buffer_priority(kind, kind == Kind::CardTiles && r3_tiles()),
    );
    crate::host::name(&heap, || "a heap of placed buffers".into());
    Some(heap)
}

/// Installs `made`, a heap of `kind` made for attempt `attempt`, in its pool
/// under the lock, in the first free number: the number.
fn install(kind: Kind, made: Heap, attempt: u64) -> usize {
    let mut pools = pools();
    let pool = &mut pools[kind as usize];
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    let recovered = pool.creation.succeeded(attempt);
    drop(pools);
    if recovered {
        tracing::info!(kind = kind as usize, "heaps for placed buffers made again");
    }
    number
}

/// The job of `crate::ahead`'s thread for upload memory's heaps: where the
/// kind still wants one ([`wants_ahead`]) and no other thread makes one, a
/// heap made and installed empty, the kind's spare. The takes short of room
/// meanwhile wait for it ([`take`]); the first piece cut from it takes it
/// out of the reserve ([`cut`]).
fn upload_heap_ahead() {
    let Some(host) = crate::host::host() else { return };
    let Some(ticket) = crate::ahead::try_ticket(UPLOAD_GATE) else { return };
    let attempt = {
        let mut pools = pools();
        let pool = &mut pools[Kind::Upload as usize];
        if !wants_ahead(pool) {
            return;
        }
        let Some(attempt) = pool.creation.begin(Instant::now) else { return };
        attempt
    };
    let size = new_heap_size(Kind::Upload, 0);
    let Some(heap) = make_heap(&host.device, Kind::Upload, attempt, size) else { return };
    crate::ahead::held(size);
    crate::ahead::made(crate::ahead::What::Heap, true);
    let made = Heap { heap, size, free: BTreeMap::from([(0, size)]), tile_class: 0, free_bytes: size, quiet_sweeps: 0, ahead: true };
    install(Kind::Upload, made, attempt);
    drop(ticket);
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// Whether an empty heap of `kind` should be released immediately in `put_back`:
/// - Card kinds (`Card`, `CardTiles`) and `ReadBack`/`Shared`: whenever any other empty heap exists.
/// - `Upload` while `CLANCY_UPLOAD_AHEAD` is on and Windows commit is not tight: ignore the single
///   background-prepared `ahead` spare so `put_back` and `upload_heap_ahead` do not ping-pong
///   +/-32 MiB heaps every few seconds (still releases immediately if another non-ahead empty heap
///   or >= 2 other empty heaps exist).
fn release_empty_in_put_back(
    kind: Kind,
    other_empty_total: usize,
    other_empty_non_ahead: usize,
    commit_tight: bool,
    ahead_on: bool,
) -> bool {
    if kind == Kind::Upload && ahead_on && !commit_tight {
        other_empty_non_ahead >= 2 || other_empty_total >= 3
    } else {
        other_empty_total > 0
    }
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back").
fn put_back(kind: usize, heap: usize, mut at: u64, mut len: u64) {
    let released = {
        let mut pools = pools();
        let pool = &mut pools[kind];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.free_bytes += len;
        if let Some((&before, &n)) = h.free.range(..at).next_back()
            && before + n == at
        {
            h.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = h.free.get(&(at + len)) {
            h.free.remove(&(at + len));
            len += n;
        }
        h.free.insert(at, len);
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) {
            let (other_empty_total, other_empty_non_ahead) = pool
                .heaps
                .iter()
                .enumerate()
                .filter_map(|(i, slot)| (i != heap).then_some(slot.as_ref()).flatten())
                .filter(|h| h.empty())
                .fold((0usize, 0usize), |(tot, non_ahead), h| {
                    (tot + 1, non_ahead + usize::from(!h.ahead))
                });
            let should_release = Kind::from_index(kind).map_or(other_empty_total > 0, |k| {
                release_empty_in_put_back(
                    k,
                    other_empty_total,
                    other_empty_non_ahead,
                    crate::lowram::commit_tight(),
                    crate::ahead::on(),
                )
            });
            if should_release { pool.heaps[heap].take() } else { None }
        } else {
            None
        }
    };
    release(kind, released);
}

/// A heap taken off its pool, released (outside the pools' lock): counted,
/// and its memory the host's again.
fn release(kind: usize, released: Option<Heap>) {
    if let Some(h) = released {
        let place = if kind == Kind::Card as usize || kind == Kind::CardTiles as usize {
            crate::hostmem::Place::Card
        } else {
            crate::hostmem::Place::Pc
        };
        crate::hostmem::heap_of_pieces_gone(place, h.size);
        if h.ahead {
            crate::ahead::spent(h.size);
            AHEAD_UNUSED_GONE.store(crate::host::now_ms().max(1), Ordering::Relaxed);
        }
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

/// The sweeps in a row (one a second) a card heap must be found empty before
/// [`let_go_quiet_spares`] may let it go: buffers made and dropped every frame
/// keep taking pieces of it and set the count back.
const QUIET_SWEEPS: u8 = 5;

/// The quiet sweeps after which a spare of a kind `on_card` may go, with
/// [`small_heaps`] `small` and the card's use past its budget (`over`): one
/// for a card heap with both, [`QUIET_SWEEPS`] otherwise.
fn sweeps_to_go(on_card: bool, small: bool, over: bool) -> u8 {
    if on_card && small && over { 1 } else { QUIET_SWEEPS }
}

/// Quiet sweeps (seconds) before an empty PC-memory spare heap is released:
/// aggressive (`QUIET_SWEEPS` = 5 s) only when Windows commit headroom or physical
/// RAM is actually tight; otherwise keep `Upload` warm for 120 s when upload-ahead
/// is active and `ReadBack`/`Shared` for 90 s to avoid 64 MiB heap churn and
/// demand-zero page-fault bursts.
const PC_QUIET_SWEEPS: u8 = 90;
const PC_UPLOAD_AHEAD_QUIET_SWEEPS: u8 = 120;

fn pc_sweeps_to_go(kind: Kind, tight: bool, ahead_on: bool) -> u8 {
    if tight {
        QUIET_SWEEPS
    } else if kind == Kind::Upload && ahead_on {
        PC_UPLOAD_AHEAD_QUIET_SWEEPS
    } else {
        PC_QUIET_SWEEPS
    }
}

/// A heap's count of quiet sweeps after one more sweep that found it `empty`
/// or not.
fn after_sweep(count: u8, empty: bool) -> u8 {
    if empty { count.saturating_add(1) } else { 0 }
}

/// Whether [`let_go_quiet_spares`] runs; CLANCY_SPARE_TRIM=0 keeps the spares.
fn quiet_spares_go() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("CLANCY_SPARE_TRIM").is_ok_and(|v| v.trim() == "0"))
}

/// From the host's sweep, once a second: each card heap's quiet count moves on,
/// and while the card's memory in use is at the layer's target or past it, one
/// card heap of each card kind found empty for [`QUIET_SWEEPS`] sweeps is let
/// go (the spare kept for the next buffers, see "Heaps go back": on a small
/// card it is memory the textures want). The count and the choice are made
/// under the pools' lock, so an allocation racing it either takes a piece
/// first (and the count is 0) or finds the heap gone and makes another.
///
/// With the low-RAM mode on (`crate::lowram`) the kinds in the PC's memory
/// (upload, read-back, shared) are swept too, and their quiet spare goes
/// whatever the card's use: what it holds is committed memory of the PC's,
/// up to a heap of each kind. Off, they are not swept, as before.
/// Advances one heap's quiet count and returns whether it should be released in this sweep.
fn quiet_sweep_step(
    sweeps: &mut u8,
    empty: bool,
    needed: u8,
    goes: bool,
    picked: bool,
    release_all: bool,
) -> bool {
    *sweeps = after_sweep(*sweeps, empty);
    goes && *sweeps >= needed && (release_all || !picked)
}

pub(crate) fn let_go_quiet_spares() {
    if !quiet_spares_go() {
        return;
    }
    let figures = crate::cardmem::figures();
    let tight = figures.is_some_and(|f| f.used >= f.target());
    let over = figures.is_some_and(|f| f.budget != 0 && f.used > f.budget);
    let small = small_heaps();
    let low_ram = crate::lowram::on();
    let pc_tight = crate::lowram::commit_tight() || crate::lowram::physical_tight();
    let ahead_on = crate::ahead::on();
    for kind in [Kind::Card, Kind::CardTiles, Kind::Upload, Kind::ReadBack, Kind::Shared] {
        let Some(goes) = spare_may_go(kind, tight, low_ram) else { continue };
        let on_card = kind.place() == crate::hostmem::Place::Card;
        let release_all = on_card && tight;
        let needed = if on_card {
            sweeps_to_go(true, small, over)
        } else {
            pc_sweeps_to_go(kind, pc_tight, ahead_on)
        };
        let kind = kind as usize;
        let gone: Vec<Heap> = {
            let mut pools = pools();
            let mut picked = false;
            let mut taken = Vec::new();
            for slot in &mut pools[kind].heaps {
                let take = if let Some(h) = slot {
                    let empty = h.empty();
                    quiet_sweep_step(&mut h.quiet_sweeps, empty, needed, goes, picked, release_all)
                } else {
                    false
                };
                if take && let Some(h) = slot.take() {
                    picked = true;
                    taken.push(h);
                }
            }
            taken
        };
        for h in gone {
            let n = QUIET_SPARES_GONE.fetch_add(1, Ordering::Relaxed) + 1;
            if on_card {
                tracing::debug!(kind, gone = n, "placed buffers: a quiet spare card heap let go (CLANCY_SPARE_TRIM)");
            } else {
                tracing::debug!(
                    kind,
                    gone = n,
                    "placed buffers: a quiet spare heap in the PC's memory let go (CLANCY_SPARE_TRIM, CLANCY_LOW_RAM)"
                );
            }
            release(kind, Some(h));
        }
    }
}

/// Lets go at once of every card heap with nothing placed in it, whatever its
/// quiet count (`crate::cardmem::trim_spill`: the card's use stood past the
/// system's budget). Returns how many went. The next buffers make a heap
/// again.
pub(crate) fn let_go_empty_card_spares() -> usize {
    let mut gone = 0;
    for kind in [Kind::Card as usize, Kind::CardTiles as usize] {
        let taken: Vec<Heap> = {
            let mut pools = pools();
            pools[kind].heaps.iter_mut().filter(|h| h.as_ref().is_some_and(Heap::empty)).filter_map(Option::take).collect()
        };
        for h in taken {
            gone += 1;
            release(kind, Some(h));
        }
    }
    gone
}

/// Whether the quiet spare of `kind` may go at a sweep: a card kind's while
/// the card's use is at the layer's target or past it (`card_tight`); a
/// kind's in the PC's memory with the low-RAM mode on, whatever the card's
/// use. `None`: the kind is not swept (its quiet count stays as it is).
fn spare_may_go(kind: Kind, card_tight: bool, low_ram: bool) -> Option<bool> {
    match kind {
        Kind::Card | Kind::CardTiles => Some(card_tight),
        Kind::Upload | Kind::ReadBack | Kind::Shared => low_ram.then_some(true),
    }
}

/// Heaps [`let_go_quiet_spares`] let go (the card's, and with the low-RAM
/// mode those in the PC's memory).
static QUIET_SPARES_GONE: AtomicU64 = AtomicU64::new(0);

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST || crate::host::lost() {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        // On a removed device the caller's committed one is not made
        // either (`crate::host::lost`), #1035.
        if let Err(e) = &placed
            && crate::host::creation_lost(e, "a placed buffer's creation")
        {
            return None;
        }
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind as usize, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// For the metrics: heaps held and their free bytes, of the card's two kinds
/// ([`Kind::Card`], [`Kind::CardTiles`]), in that order.
pub(crate) fn card_kinds() -> [(u64, u64); 2] {
    let pools = pools();
    [Kind::Card, Kind::CardTiles].map(|k| {
        let heaps = pools[k as usize].heaps.iter().flatten();
        heaps.fold((0, 0), |(n, free), h| (n + 1, free + h.free_bytes))
    })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod size_tests {
    use super::{HEAP_DEFAULT, Kind, MOST, SMALL_CARD_HEAP, SMALL_PC_HEAP, heap_size_for, pc_heap_size, sized_for};

    #[test]
    fn small_cards_get_smaller_buffer_heaps_that_still_hold_the_largest_buffer() {
        assert_eq!(heap_size_for(6 << 30, None), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(8 << 30, None), SMALL_CARD_HEAP);
        assert_eq!(heap_size_for(12 << 30, None), HEAP_DEFAULT);
        assert_eq!(heap_size_for(0, None), HEAP_DEFAULT);
        assert_eq!(heap_size_for(8 << 30, Some(256)), 256 << 20);
        assert_eq!(heap_size_for(16 << 30, Some(33)), HEAP_DEFAULT);
    }

    #[test]
    fn small_heaps_shrink_only_the_card_kinds() {
        let all = [Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared, Kind::CardTiles];
        // Off (or not a small card): every kind as before.
        for kind in all {
            for size in [SMALL_CARD_HEAP, HEAP_DEFAULT] {
                assert_eq!(sized_for(kind, size, false), size);
            }
        }
        assert_eq!(sized_for(Kind::Card, SMALL_CARD_HEAP, true), 32 << 20);
        assert_eq!(sized_for(Kind::CardTiles, SMALL_CARD_HEAP, true), 8 << 20);
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(sized_for(kind, SMALL_CARD_HEAP, true), SMALL_CARD_HEAP);
        }
        // Never larger than the heaps' size asked for (`CLANCY_HEAP_MB=32`).
        assert_eq!(sized_for(Kind::Card, 32 << 20, true), 32 << 20);
        assert_eq!(sized_for(Kind::CardTiles, 32 << 20, true), 8 << 20);
        // Still the largest piece a buffer is cut from.
        assert!(sized_for(Kind::Card, SMALL_CARD_HEAP, true) >= MOST);
    }

    #[test]
    fn pc_heaps_shrink_only_under_low_ram_and_session_guard() {
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(pc_heap_size(kind, SMALL_CARD_HEAP, true, true), SMALL_PC_HEAP);
            assert_eq!(pc_heap_size(kind, 16 << 20, true, true), 16 << 20);
            assert_eq!(pc_heap_size(kind, SMALL_CARD_HEAP, false, true), SMALL_CARD_HEAP);
            assert_eq!(pc_heap_size(kind, SMALL_CARD_HEAP, true, false), SMALL_CARD_HEAP);
        }
        assert_eq!(pc_heap_size(Kind::Card, SMALL_CARD_HEAP, true, true), SMALL_CARD_HEAP);
        assert_eq!(pc_heap_size(Kind::CardTiles, 8 << 20, true, true), 8 << 20);
    }
}

#[cfg(test)]
mod spare_tests {
    use super::{
        Kind, PC_QUIET_SWEEPS, PC_UPLOAD_AHEAD_QUIET_SWEEPS, QUIET_SWEEPS, after_sweep, pc_sweeps_to_go,
        quiet_sweep_step, spare_may_go, sweeps_to_go,
    };

    #[test]
    fn with_small_heaps_a_card_spare_goes_after_one_sweep_past_the_budget() {
        assert_eq!(sweeps_to_go(true, true, true), 1);
        // At the target but within the budget, without the switch, or in the PC's memory: as before.
        assert_eq!(sweeps_to_go(true, true, false), QUIET_SWEEPS);
        assert_eq!(sweeps_to_go(true, false, true), QUIET_SWEEPS);
        assert_eq!(sweeps_to_go(false, true, true), QUIET_SWEEPS);
        assert_eq!(after_sweep(0, true), 1);
    }

    #[test]
    fn a_heap_counts_quiet_only_while_it_stays_empty() {
        let mut n = 0;
        for _ in 0..QUIET_SWEEPS - 1 {
            n = after_sweep(n, true);
        }
        assert!(n < QUIET_SWEEPS);
        assert_eq!(after_sweep(n, true), QUIET_SWEEPS);
        assert_eq!(after_sweep(n, false), 0);
        assert_eq!(after_sweep(u8::MAX, true), u8::MAX);
    }

    #[test]
    fn without_the_low_ram_mode_only_the_card_kinds_are_swept_as_before() {
        for card_tight in [false, true] {
            assert_eq!(spare_may_go(Kind::Card, card_tight, false), Some(card_tight));
            assert_eq!(spare_may_go(Kind::CardTiles, card_tight, false), Some(card_tight));
            for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
                assert_eq!(spare_may_go(kind, card_tight, false), None);
            }
        }
    }

    #[test]
    fn with_the_low_ram_mode_the_pc_kinds_spares_go_whatever_the_card() {
        for card_tight in [false, true] {
            for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
                assert_eq!(spare_may_go(kind, card_tight, true), Some(true));
            }
            // The card kinds still wait for the card's use.
            assert_eq!(spare_may_go(Kind::Card, card_tight, true), Some(card_tight));
            assert_eq!(spare_may_go(Kind::CardTiles, card_tight, true), Some(card_tight));
        }
    }

    #[test]
    fn tight_card_sweep_takes_all_qualifying_quiet_empty_heaps() {
        let mut counts = [0u8, 0u8, 0u8];
        let mut picked = false;
        let mut released_all = Vec::new();
        for c in &mut counts {
            if quiet_sweep_step(c, true, 1, true, picked, true) {
                picked = true;
                released_all.push(true);
            }
        }
        assert_eq!(released_all.len(), 3);

        // Non-card / non-tight still takes at most one per sweep.
        let mut pc_counts = [4u8, 4u8, 4u8];
        let mut picked_one = false;
        let mut released_one = 0;
        for c in &mut pc_counts {
            if quiet_sweep_step(c, true, 5, true, picked_one, false) {
                picked_one = true;
                released_one += 1;
            }
        }
        assert_eq!(released_one, 1);
    }

    #[test]
    fn pc_spare_sweep_stays_warm_unless_commit_is_tight() {
        assert_eq!(pc_sweeps_to_go(Kind::Upload, false, true), PC_UPLOAD_AHEAD_QUIET_SWEEPS);
        assert_eq!(pc_sweeps_to_go(Kind::Upload, false, false), PC_QUIET_SWEEPS);
        assert_eq!(pc_sweeps_to_go(Kind::ReadBack, false, true), PC_QUIET_SWEEPS);
        assert_eq!(pc_sweeps_to_go(Kind::Shared, false, true), PC_QUIET_SWEEPS);
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(pc_sweeps_to_go(kind, true, true), QUIET_SWEEPS);
            assert_eq!(pc_sweeps_to_go(kind, true, false), QUIET_SWEEPS);
        }
    }

    #[test]
    fn release_empty_in_put_back_skips_upload_ahead_spare() {
        use super::release_empty_in_put_back;
        // Upload with upload-ahead active and healthy commit keeps up to 2 warm empty heaps.
        assert!(!release_empty_in_put_back(Kind::Upload, 1, 0, false, true));
        assert!(!release_empty_in_put_back(Kind::Upload, 1, 1, false, true));
        assert!(!release_empty_in_put_back(Kind::Upload, 2, 0, false, true));
        assert!(!release_empty_in_put_back(Kind::Upload, 2, 1, false, true));
        // Two other non-ahead empty heaps or >= 3 total empty heaps still releases immediately.
        assert!(release_empty_in_put_back(Kind::Upload, 2, 2, false, true));
        assert!(release_empty_in_put_back(Kind::Upload, 3, 0, false, true));
        // Commit tight or upload-ahead off releases immediately.
        assert!(release_empty_in_put_back(Kind::Upload, 1, 0, true, true));
        assert!(release_empty_in_put_back(Kind::Upload, 1, 0, false, false));
        // Card and non-Upload PC kinds release whenever any other empty heap exists.
        for kind in [Kind::Card, Kind::CardTiles, Kind::ReadBack, Kind::Shared] {
            assert!(!release_empty_in_put_back(kind, 0, 0, false, true));
            assert!(release_empty_in_put_back(kind, 1, 0, false, true));
        }
    }
}

#[cfg(test)]
mod creation_tests {
    use super::*;

    const OOM: Option<HRESULT> = Some(HRESULT(crate::object::E_OUTOFMEMORY));

    fn unexpected_clock() -> Instant {
        panic!("this creation state should not need the clock");
    }

    #[test]
    fn out_of_memory_allows_one_retry_per_cooldown_until_recovered() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(creation.begin(unexpected_clock), Some(attempt));
        assert_eq!(
            creation.failed(attempt, OOM, || start),
            Some(CreationNotice::OutOfMemory)
        );

        let due = start + HEAP_RETRY_DELAY;
        assert_eq!(creation.begin(|| due - Duration::from_millis(1)), None);
        let retry = creation.begin(|| due).unwrap();
        assert_eq!(creation.begin(unexpected_clock), None);

        let failed_at = due + HEAP_RETRY_DELAY;
        assert_eq!(creation.failed(retry, OOM, || failed_at), None);
        let next_due = failed_at + HEAP_RETRY_DELAY;
        assert_eq!(creation.begin(|| next_due - Duration::from_millis(1)), None);
        let retry = creation.begin(|| next_due).unwrap();
        assert_eq!(creation.begin(unexpected_clock), None);
        assert!(creation.succeeded(retry));

        let successful = creation.begin(unexpected_clock).unwrap();
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(successful, attempt);
        assert!(!creation.succeeded(successful));
        assert_eq!(
            creation.failed(attempt, OOM, || next_due),
            Some(CreationNotice::OutOfMemory)
        );
    }

    #[test]
    fn outstanding_creations_cannot_change_a_newer_retry_epoch() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        let attempt = creation.begin(unexpected_clock).unwrap();
        let early_oom = creation.begin(unexpected_clock).unwrap();
        let early_ok = creation.begin(unexpected_clock).unwrap();
        let late_ok = creation.begin(unexpected_clock).unwrap();
        let late_oom = creation.begin(unexpected_clock).unwrap();
        let after_recovery_oom = creation.begin(unexpected_clock).unwrap();
        assert_eq!(
            creation.failed(attempt, OOM, || start),
            Some(CreationNotice::OutOfMemory)
        );
        assert_eq!(creation.failed(early_oom, OOM, unexpected_clock), None);
        assert!(!creation.succeeded(early_ok));

        let retry = creation.begin(|| start + HEAP_RETRY_DELAY).unwrap();
        assert!(!creation.succeeded(late_ok));
        assert_eq!(creation.failed(late_oom, OOM, unexpected_clock), None);
        assert_eq!(creation.begin(unexpected_clock), None);
        assert!(creation.succeeded(retry));
        assert_eq!(creation.failed(after_recovery_oom, OOM, unexpected_clock), None);
        assert_eq!(creation.begin(unexpected_clock), Some(retry));
    }

}

#[cfg(test)]
#[test]
fn tile_priority_keeps_targets_first_and_staging_last() {
    use crate::residency::Priority;
    assert_eq!(buffer_priority(Kind::CardTiles, true), Priority::Elevated);
    assert_eq!(buffer_priority(Kind::CardTiles, false), Priority::Low);
    assert_eq!(buffer_priority(Kind::Card, true), Priority::Critical);
    for k in [Kind::Upload, Kind::Shared, Kind::ReadBack] {
        assert_eq!(buffer_priority(k, true), Priority::Low);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires D3D12, use an isolated test process"]
fn r3_sparse_heaps_trace() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: default hardware adapter. The trace allocates heaps but
    // submits no rendering work and never maps title resources.
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
    let device = device.unwrap();
    let mut reference = None;
    let kind = Kind::CardTiles;
    for (mib, split) in [(16, false), (8, false), (16, true), (8, true)] {
        let mut occupied = std::collections::BTreeSet::<(usize, u64)>::new();
        let mut slots = vec![None; 512];
        let mut seed = 6410_u32;
        let mut total = 0u64;
        let mut peak = 0u64;
        let mut samples = 0;
        let mut trace = Vec::new();
        for i in 0..10000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let index = if i < 512 { i } else { (seed >> 23) as usize };
            if let Some((id, at, n)) = slots[index].take() {
                for t in at/STEP..(at+n)/STEP { assert!(occupied.remove(&(id,t))); }
                put_back(kind as usize, id, at, n);
            }
            let len = match (seed >> 10) & 31 { 0..=2 => 4<<20, 3..=6 => 1<<20, _ => STEP };
            let (_, id, at) = take_sized(&device, kind, len, mib << 20, if split { len } else { 0 }).unwrap();
            assert!(at.is_multiple_of(STEP) && at + len <= mib << 20);
            for t in at/STEP..(at+len)/STEP { assert!(occupied.insert((id,t))); }
            slots[index] = Some((id,at,len));
            if i >= 511 && (i + 1) % 32 == 0 {
                let (heaps, unused) = card_kinds()[1];
                let bytes = heaps * (mib << 20);
                assert_eq!(bytes - unused, occupied.len() as u64 * STEP);
                trace.push(bytes-unused);
                total += bytes;
                peak = peak.max(bytes);
                samples += 1;
            }
        }
        for (id,at,n) in slots.into_iter().flatten() { put_back(kind as usize, id, at, n); }
        let_go_empty_card_spares();
        assert_eq!(card_kinds()[1], (0,0));
        println!("R3 tiles={mib} MiB separate={split} samples={samples} mean_KiB={} peak_KiB={}",total/samples/1024,peak/1024);
        if let Some(prev) = &reference { assert_eq!(&trace,prev); } else { reference = Some(trace); }
    }
}

#[test]
fn r4_card_growth_obeys_limit_and_alignment() {
    for len in (STEP..=MOST).step_by(STEP as usize) {
        for (kind, limit) in [(Kind::Card, 32 << 20), (Kind::CardTiles, 8 << 20)] {
            let n = allocation_size(kind, len, limit.max(len));
            assert!(len <= n && n <= limit.max(len) && n.is_multiple_of(STEP));
            if kind == Kind::Card { assert!(n - len < 6 << 20); }
        }
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(allocation_size(kind, len, 64 << 20), 64 << 20);
        }
    }
    assert_eq!(allocation_size(Kind::CardTiles, 4 << 20, 8 << 20), 4 << 20);
    assert_eq!(allocation_size(Kind::CardTiles, 1 << 20, 8 << 20), 4 << 20);
    assert_eq!(allocation_size(Kind::CardTiles, 64 << 10, 8 << 20), 4 << 20);
}

#[test]
#[ignore = "requires D3D12, use an isolated test process"]
fn r4_card_lifetime_trace() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: only heaps on a test-owned device, no command queues.
    unsafe {
        if std::env::var_os("CLANCY_TEST_WARP").is_some() {
            use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1,IDXGIFactory4,IDXGIAdapter};
            let warp = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter::<IDXGIAdapter>().unwrap();
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            println!("buffer placement on WARP");
        } else {
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        }
    }
    let device = device.unwrap();
    for kind in [Kind::Card, Kind::CardTiles] {
        let tiles = kind == Kind::CardTiles;
        let mut previous = None;
        for adaptive in [false, true] {
            let mut occupied = std::collections::BTreeSet::<(usize, u64)>::new();
            let mut slots = vec![None; if tiles {512} else {64}];
            let mut trace = Vec::new();
            let mut seed = 6410_u32;
            let (mut total, mut peak, mut samples) = (0, 0, 0);
            let releases = COUNT[3].load(Ordering::Relaxed);
            for i in 0..10000 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let index = if i < slots.len() { i } else { (seed >> 23) as usize % slots.len() };
                if let Some((id,at,n)) = slots[index].take() {
                    for t in at/STEP..(at+n)/STEP { assert!(occupied.remove(&(id,t))); }
                    put_back(kind as usize,id,at,n);
                }
                let len = if tiles {
                    match (seed >> 10) & 31 { 0..=2 => 4<<20, 3..=6 => 1<<20, _ => STEP }
                } else {
                    // Small persistent buffers mixed with bursts over 4 MiB.
                    match (seed >> 9) & 255 {
                        0 => 93*STEP, 1..=5 => 16*STEP, 6..=48 => 4*STEP, _ => STEP
                    }
                };
                let cap = if tiles {8<<20} else {32<<20};
                let size = if adaptive { allocation_size(kind,len,cap) } else { cap };
                let (_, id, at) = take_sized(&device, kind, len, size, if tiles {len} else {0}).unwrap();
                let actual = pools()[kind as usize].heaps[id].as_ref().unwrap().size;
                assert!(at.is_multiple_of(STEP) && at+len <= actual);
                for t in at/STEP..(at+len)/STEP { assert!(occupied.insert((id,t))); }
                slots[index] = Some((id,at,len));
                if i >= 511 && (i+1)%32==0 {
                    let (bytes, unused) = pools()[kind as usize].heaps.iter().flatten()
                        .fold((0,0), |(a,b),h| (a+h.size,b+h.free_bytes));
                    assert_eq!(bytes-unused, occupied.len() as u64 * STEP);
                    trace.push(bytes-unused);
                    total += bytes;
                    peak = peak.max(bytes);
                    samples += 1;
                }
            }
            for (id,at,n) in slots.into_iter().flatten() { put_back(kind as usize,id,at,n); }
            let_go_empty_card_spares();
            assert_eq!(card_kinds(), [(0,0);2]);
            println!("tiles={tiles} r4={adaptive} samples={samples} mean_KiB={} peak_KiB={} created={}",
                     total/samples/1024,peak/1024,COUNT[3].load(Ordering::Relaxed)-releases);
            if let Some((ref prev,old)) = previous {
                assert_eq!(&trace,prev);
                assert!(total <= old);
            } else { previous = Some((trace,total)); }
        }
    }
}
