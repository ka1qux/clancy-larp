//! The small host copies of `crate::shadow` packed into heaps they share.
//!
//! A copy of memory the GPU owns and a buffer object's copy (`Shadow`'s
//! `owned_copy` and `uploaded_copy`) are buffers of their bytes on 64 KiB,
//! most of them 64 KiB. Made committed, each takes an allocation of its own
//! on an AMD card of at least [`SLAB`] bytes: a Radeon Memory Visualizer
//! trace of a 6-minute drive (RX 6600 XT, 8 GB, driver 26.11.2) had 5,770
//! such copies alive in 256 KiB allocations each, 1.4 GB of the card's
//! memory for 361 MB of copies. Their pool counts them at 64 KiB
//! (`crate::hostmem`), so the rest was memory nothing named.
//!
//! Here a copy of up to [`MOST`] bytes is placed in a heap of [`SLAB`]
//! bytes of the card's memory, buffers only, from the heap's first byte up:
//! four copies of 64 KiB to a heap. A place is used once. The heap is new
//! and made zeroed, so a copy placed in it is zeroed as a committed one is,
//! with no clear. A heap a copy no longer fits into is let go here; each
//! copy placed in it holds it (private data), so it goes with the last of
//! them, and the pool counts it whole until then.
//!
//! Copies come and go by the thousand a minute, and a heap stays as long as
//! any of its copies: replaying the trace's copies, heaps of 256 KiB held
//! 421 MB at its end, of 1 MiB 530, of 16 MiB 1,264 (1,488 committed).
//!
//! Packing saves memory and nothing else, so it is for a card short of it
//! (`crate::cardmem::pack_copies`); elsewhere every copy is made committed
//! as before. A copy that cannot be placed is made committed too.
//!
//! Lock order: [`FILLING`] is taken with no lock of `crate::shadow`'s held,
//! and under it only the host device is called, to make a heap.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{ID3D12Heap, ID3D12Resource};

use crate::hostmem::Pool;

/// A heap's bytes: what an AMD driver gives a committed buffer of 64 KiB.
pub(crate) const SLAB: u64 = 256 << 10;
/// The largest copy packed. One of a whole heap's bytes saves nothing.
pub(crate) const MOST: u64 = SLAB - STEP;
/// The step a buffer is placed on in a heap
/// (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where the next copy goes in the heap being filled.
#[derive(Debug, Default)]
struct Cutter {
    used: u64,
}

impl Cutter {
    /// The offset of a copy of `size` bytes in the heap, from where the
    /// last copy ended; `None` where it does not fit (a new heap is due).
    fn cut(&mut self, size: u64) -> Option<u64> {
        // Bounded before rounding: a size near `u64::MAX` would overflow.
        if size > MOST {
            return None;
        }
        let size = size.max(1).next_multiple_of(STEP);
        let at = self.used;
        if at + size > SLAB {
            return None;
        }
        self.used = at + size;
        Some(at)
    }
}

/// Whether a copy of `size` bytes is one to pack. `MOST` is on a step, so a
/// size up to it stays up to it once rounded; nothing is rounded here, so a
/// size near `u64::MAX` cannot overflow.
fn packed(size: u64) -> bool {
    size <= MOST
}
const _: () = assert!(MOST.is_multiple_of(STEP));

/// The heap being filled.
struct Filling {
    heap: ID3D12Heap,
    cutter: Cutter,
}

static FILLING: Mutex<Option<Filling>> = Mutex::new(None);

/// The heap being filled of card memory the CPU maps ([`mapped_buffer`]).
static FILLING_MAPPED: Mutex<Option<Filling>> = Mutex::new(None);

/// Copies placed in heaps here, heaps made, and copies made committed for a
/// place refused.
static PLACED: AtomicU64 = AtomicU64::new(0);
static HEAPS: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// A place for a copy of `size` bytes: a heap and the offset in it. A new
/// heap where the one being filled has no room.
fn place(size: u64) -> Option<(ID3D12Heap, u64)> {
    place_in(&FILLING, size, || {
        let heap = crate::host::host()?.buffer_heap(Pool::Copies, SLAB)?;
        crate::host::name(&heap, || "small host copies, a heap of them".to_owned());
        said_first_heap();
        Some(heap)
    })
}

/// A place for a copy of `size` bytes in the heap `filling` is filling, or
/// in a new one from `new_heap` where it has no room.
fn place_in(
    filling: &Mutex<Option<Filling>>,
    size: u64,
    new_heap: impl FnOnce() -> Option<ID3D12Heap>,
) -> Option<(ID3D12Heap, u64)> {
    let mut filling = filling.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = filling.as_mut()
        && let Some(offset) = f.cutter.cut(size)
    {
        return Some((f.heap.clone(), offset));
    }
    let heap = new_heap()?;
    let mut cutter = Cutter::default();
    let offset = cutter.cut(size)?;
    *filling = Some(Filling { heap: heap.clone(), cutter });
    Some((heap, offset))
}

/// The first heap of copies made: said once.
fn said_first_heap() {
    if HEAPS.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            slab = SLAB,
            most = MOST,
            "host copies: copies of up to {} KiB packed into heaps of {} KiB of the card's memory they share \
             (every AMD card, any card with a budget under 10 GB, or CLANCY_PACK_COPIES=1)",
            MOST >> 10,
            SLAB >> 10
        );
    }
}

/// [`buffer`] in heaps of card memory the CPU maps (`D3D12_HEAP_TYPE_GPU_UPLOAD`,
/// `crate::host::Host::mapped_buffer_heap`), for the copies the CPU writes
/// there (`crate::shadow`, `CLANCY_BUFOBJ_MAPPED`): packed whatever
/// [`crate::cardmem::pack_copies`] says, since a committed one takes
/// [`SLAB`] bytes of an AMD card's memory for 64 KiB. `None` where it is
/// not packed or no such heap could be made: the caller makes it
/// committed.
pub(crate) fn mapped_buffer(
    size: u64,
    make: impl FnOnce(&ID3D12Heap, u64) -> Option<ID3D12Resource>,
) -> Option<ID3D12Resource> {
    if !packed(size) {
        return None;
    }
    let placed = place_in(&FILLING_MAPPED, size, || {
        let heap = crate::host::host()?.mapped_buffer_heap(Pool::Copies, SLAB)?;
        crate::host::name(&heap, || "small host copies the CPU writes, a heap of them in card memory it maps".to_owned());
        Some(heap)
    })
    .and_then(|(heap, offset)| make(&heap, offset).filter(|buffer| hold(buffer, &heap)));
    match placed {
        Some(_) => PLACED.fetch_add(1, Relaxed),
        None => REFUSED.fetch_add(1, Relaxed),
    };
    placed
}

/// The buffer of a copy of `size` bytes, placed by `make` in a heap shared
/// with other copies at the offset given, where copies are packed
/// (`crate::cardmem::pack_copies`) and it is small enough. `None` where it
/// is not packed: the caller makes it committed.
pub(crate) fn buffer(size: u64, make: impl FnOnce(&ID3D12Heap, u64) -> Option<ID3D12Resource>) -> Option<ID3D12Resource> {
    if !packed(size) || !crate::cardmem::pack_copies() {
        return None;
    }
    let placed = place(size).and_then(|(heap, offset)| make(&heap, offset).filter(|buffer| hold(buffer, &heap)));
    match placed {
        Some(_) => PLACED.fetch_add(1, Relaxed),
        None => REFUSED.fetch_add(1, Relaxed),
    };
    placed
}

/// Copies placed, heaps made and places refused, since the start (for the
/// copies' lines).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn counts() -> [u64; 3] {
    [PLACED.load(Relaxed), HEAPS.load(Relaxed), REFUSED.load(Relaxed)]
}

/// `buffer`, placed in `heap`, holds it until the host destroys it.
/// `false` where it cannot be made to (said once): the caller lets the
/// buffer go and makes the copy committed.
fn hold(buffer: &ID3D12Resource, heap: &ID3D12Heap) -> bool {
    // {3C7B1E52-9A40-4F0D-8B6E-2D5A91C0F7A3}
    const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x3c7b1e52_9a40_4f0d_8b6e_2d5a91c0f7a3);
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the buffer.
    match unsafe { buffer.SetPrivateDataInterface(&KEY, heap) } {
        Ok(()) => true,
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = %e, "host copies: a copy placed in a shared heap could not be made to hold it: made committed (said once)")
            });
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cutter, MOST, SLAB, packed};

    const K64: u64 = 64 << 10;

    #[test]
    fn four_copies_of_64_kib_fill_a_heap_and_a_fifth_needs_another() {
        let mut c = Cutter::default();
        assert_eq!(c.cut(K64), Some(0));
        assert_eq!(c.cut(K64), Some(K64));
        assert_eq!(c.cut(K64), Some(2 * K64));
        assert_eq!(c.cut(K64), Some(3 * K64));
        assert_eq!(c.cut(K64), None);
    }

    #[test]
    fn copies_are_placed_on_64_kib_and_never_past_the_heap() {
        let mut c = Cutter::default();
        // A copy's size is on 64 KiB; anything less takes a whole step.
        assert_eq!(c.cut(1), Some(0));
        assert_eq!(c.cut(K64 + 1), Some(K64));
        assert_eq!(c.cut(K64), Some(3 * K64));
        assert_eq!(c.cut(1), None);

        let mut c = Cutter::default();
        assert_eq!(c.cut(3 * K64), Some(0));
        assert_eq!(c.cut(2 * K64), None, "no room left: a new heap");
        assert_eq!(c.cut(K64), Some(3 * K64), "what fits still goes in");
        assert_eq!(c.cut(K64), None);
    }

    #[test]
    fn only_copies_smaller_than_a_heap_are_packed() {
        assert!(packed(0));
        assert!(packed(K64));
        assert!(packed(MOST));
        assert!(!packed(MOST + 1));
        assert!(!packed(SLAB));
        assert!(!packed(16 << 20));
        assert_eq!(Cutter::default().cut(SLAB), None);
    }

    #[test]
    fn sizes_near_the_largest_u64_are_refused_without_overflow() {
        // Rounding these up to 64 KiB would overflow (the second is the
        // first that does; the third is the last step below it).
        for size in [u64::MAX, u64::MAX - K64 + 2, u64::MAX - K64 + 1] {
            assert!(!packed(size), "{size:#x}");
            assert_eq!(Cutter::default().cut(size), None, "{size:#x}");
            let mut c = Cutter::default();
            assert_eq!(c.cut(K64), Some(0));
            assert_eq!(c.cut(size), None, "{size:#x}");
            assert_eq!(c.cut(K64), Some(K64), "a refused size leaves the heap as it was");
        }
    }
}


// R3: use Direct3D 12 tight placement only for CPU-written buffer copies,
// never for textures, tiled memory, readback or alias-pool placements.
// The vendored windows bindings predate Agility 1.618. Feature 54 takes a
// single 32-bit tier, and the resource flag is 0x400 (DirectX-Specs,
// D3D12TightPlacedResourceAlignment). Unsupported devices keep the old path.
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const GRID: u64 = 4096;
const _: () = assert!(GRID.is_multiple_of(256) && STEP.is_multiple_of(GRID));
static TIGHT_SMALL: Mutex<Option<Filling>> = Mutex::new(None);
static TIGHT_MEDIUM: Mutex<Option<Filling>> = Mutex::new(None);
static TIGHT_FAILED: AtomicU64 = AtomicU64::new(0);

fn candidate(len: u64) -> Option<u64> {
    // Larger copies are rare and pin most of a slab if they outlive
    // their neighbours. Never shrink a resource below its logical size.
    if len == 0 || len > 2 * STEP { return None; }
    let width = len.next_multiple_of(GRID);
    (width < len.next_multiple_of(STEP)).then_some(width)
}

fn supported(device: &ID3D12Device) -> bool {
    let mut tier = 0_u32;
    // SAFETY: D3D12_FEATURE_DATA_TIGHT_ALIGNMENT is one 32-bit enum.
    let result = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE(54), (&raw mut tier).cast(), size_of_val(&tier) as u32)
    };
    result.is_ok() && tier >= 1
}

pub(crate) fn compact_width(device: &ID3D12Device, len: u64) -> Option<u64> {
    let width = candidate(len)?;
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| {
        let on = crate::cardmem::guard_switch("CLANCY_TIGHT_COPIES") && supported(device);
        tracing::info!(on, "R3 tight placement for small mapped buffers");
        on
    });
    (enabled && TIGHT_FAILED.load(Relaxed) < 8).then_some(width)
}

fn compact_desc(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: width,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAGS(0x400),
        ..Default::default()
    }
}

fn fits(width: u64, requested: u64, alignment: u64) -> bool {
    width > 0 && width.is_multiple_of(GRID) && width <= 2 * STEP
        && requested == width && alignment.is_power_of_two() && GRID.is_multiple_of(alignment)
}

impl Cutter {
    fn compact(&mut self, width: u64) -> Option<u64> {
        if width == 0 || !width.is_multiple_of(GRID) || width > 2 * STEP { return None; }
        let offset = self.used;
        let end = offset.checked_add(width)?;
        if end > SLAB || !offset.is_multiple_of(GRID) { return None; }
        self.used = end;
        Some(offset)
    }
}

fn reserve_compact(
    slot: &Mutex<Option<Filling>>,
    width: u64,
    new_heap: impl FnOnce() -> Option<ID3D12Heap>,
) -> Option<(ID3D12Heap, u64)> {
    let mut filling = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = filling.as_mut()
        && let Some(offset) = f.cutter.compact(width)
    {
        return Some((f.heap.clone(), offset));
    }
    let mut cutter = Cutter::default();
    let offset = cutter.compact(width)?;
    let heap = new_heap()?;
    *filling = Some(Filling { heap: heap.clone(), cutter });
    Some((heap, offset))
}

fn place_compact(
    device: &ID3D12Device,
    width: u64,
    slot: &Mutex<Option<Filling>>,
    new_heap: impl FnOnce() -> Option<ID3D12Heap>,
) -> Option<ID3D12Resource> {
    let desc = compact_desc(width);
    // SAFETY: one initialized descriptor on the same device as the heap.
    let info = unsafe { device.GetResourceAllocationInfo(0, &[desc]) };
    if !fits(width, info.SizeInBytes, info.Alignment) { return None; }
    // Each range is reserved once, even if creation fails. Resources
    // never alias and retain the heap until the driver releases them.
    let (heap, offset) = reserve_compact(slot, width, new_heap)?;
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: the full allocation fits, is aligned and uniquely owned.
    unsafe {
        device.CreatePlacedResource(&heap, offset, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut resource)
    }.ok()?;
    let resource = resource?;
    if !hold(&resource, &heap) { return None; }
    Some(resource)
}

// Under pressure the existing path can refuse GPU_UPLOAD. The default
// heap still supports compact placement, with the original staged upload.
// Keep its ranges independent of both GPU_UPLOAD heaps.
pub(crate) fn compact_staged(len: u64) -> Option<(ID3D12Resource, u64)> {
    static SMALL: Mutex<Option<Filling>> = Mutex::new(None);
    static MEDIUM: Mutex<Option<Filling>> = Mutex::new(None);
    let host = crate::host::host()?;
    let width = compact_width(&host.device, len)?;
    let slot = if width <= 16 * 1024 { &SMALL } else { &MEDIUM };
    let result = place_compact(&host.device, width, slot, || host.buffer_heap(Pool::Copies, SLAB));
    if let Some(resource) = result {
        PLACED.fetch_add(1, Relaxed);
        Some((resource, width))
    } else {
        TIGHT_FAILED.fetch_add(1, Relaxed);
        REFUSED.fetch_add(1, Relaxed);
        None
    }
}

pub(crate) fn compact_mapped(width: u64) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let slot = if width <= 16 * 1024 { &TIGHT_SMALL } else { &TIGHT_MEDIUM };
    let resource = place_compact(&host.device, width, slot, || host.mapped_buffer_heap(Pool::Copies, SLAB));
    if resource.is_some() {
        PLACED.fetch_add(1, Relaxed);
    } else {
        if TIGHT_FAILED.fetch_add(1, Relaxed) == 0 {
            tracing::warn!("R3 compact allocation unavailable, using standard placement");
        }
        REFUSED.fetch_add(1, Relaxed);
    }
    resource
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    #[test]
    fn size_never_exceeds_original_and_preserves_all_view_bytes() {
        for n in 1..=2 * STEP {
            let old = n.next_multiple_of(STEP);
            if let Some(width) = candidate(n) {
                assert!(width < old && width >= n.next_multiple_of(256));
                assert!(width.is_multiple_of(GRID));
                for alignment in [8, 256, GRID] {
                    assert!(fits(width, width, alignment));
                }
                assert!(!fits(width, width, STEP));
                assert!(!fits(width, u64::MAX, 8));
                assert!(!fits(width, width, 0));
            } else {
                assert_eq!(n.next_multiple_of(GRID), old);
            }
        }
        for n in [0, 2 * STEP + 1, u64::MAX] { assert_eq!(candidate(n), None); }
    }

    #[test]
    fn mixed_sizes_never_alias_or_overrun_a_slab() {
        let mut c = Cutter::default();
        let mut last = 0;
        for i in 0..50000u64 {
            let width = GRID * (1 + (17 * i + i / 7) % 31);
            if last + width > SLAB {
                assert!(c.compact(width).is_none());
                assert_eq!(c.used, last);
                c = Cutter::default();
                last = 0;
            }
            assert_eq!(c.compact(width), Some(last));
            last += width;
            assert!(last <= SLAB);
        }
        for n in [1, 0, SLAB, u64::MAX] { assert_eq!(c.compact(n), None); }
    }
}

#[cfg(test)]
#[test]
#[ignore = "Run alone with Agility 620 next to the test executable and a GPU upload capable adapter"]
fn r3_mapped_copies_roundtrip() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::Interface;
    use std::cell::Cell;
    // SAFETY: isolated test with its own device. All mappings are bounded
    // by the matching descriptor. Resources, command list, allocator and
    // target stay alive until the GPU signals its fence.
    unsafe {
        let mut dev: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut dev).unwrap();
        let dev = dev.unwrap();
        assert!(supported(&dev));
        let q: ID3D12CommandQueue = dev.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default()
        }).unwrap();
        let mut results = Vec::new();
        let sizes: [u64; 16] = [128, 528, 2048, 4095, 4096, 4097, 6008, 8192, 12287,
                                16384, 16648, 23552, 32768, 48520, 65537, 78848];
        let sizes: Vec<_> = sizes.into_iter().cycle().take(2048).collect();
        let read_size = sizes.iter().map(|&x| candidate(x).unwrap()).sum::<u64>();
        for (tight, staged) in [(false, false), (true, false), (true, true)] {
            let mut d = compact_desc(read_size);
            d.Flags = D3D12_RESOURCE_FLAG_NONE;
            let mut target: Option<ID3D12Resource> = None;
            dev.CreateCommittedResource(&D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_READBACK, ..Default::default()
                }, D3D12_HEAP_FLAG_NONE, &d, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut target).unwrap();
            let target = target.unwrap();
            let mut upload: Option<ID3D12Resource> = None;
            if staged {
                dev.CreateCommittedResource(&D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default()
                }, D3D12_HEAP_FLAG_NONE, &d, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut upload).unwrap();
            }
            let alloc: ID3D12CommandAllocator = dev.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = dev.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            let count = Cell::new(0u64);
            let make = || {
                let hd = D3D12_HEAP_DESC {
                    SizeInBytes: SLAB,
                    Properties: D3D12_HEAP_PROPERTIES { Type: if staged { D3D12_HEAP_TYPE_DEFAULT } else { D3D12_HEAP_TYPE_GPU_UPLOAD }, ..Default::default() },
                    Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, ..Default::default()
                };
                let mut heap = None;
                dev.CreateHeap(&hd, &mut heap).unwrap();
                count.set(count.get() + 1);
                heap
            };
            let mut live = Vec::new();
            let small = Mutex::new(None);
            let medium = Mutex::new(None);
            let mut off = 0;
            let mut expected = vec![0u8; read_size as usize];
            for (i, &len) in sizes.iter().enumerate() {
                let width = candidate(len).unwrap();
                let r = if tight {
                    let filling = if width <= 16384 { &small } else { &medium };
                    place_compact(&dev, width, filling, make).expect("compact allocation")
                } else {
                    let rounded = len.next_multiple_of(STEP);
                    let (heap, at) = place_in(&medium, rounded, make).unwrap();
                    let mut d = compact_desc(rounded);
                    d.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
                    let mut res = None;
                    dev.CreatePlacedResource(&heap, at, &d, D3D12_RESOURCE_STATE_COMMON, None, &mut res).unwrap();
                    let res = res.unwrap();
                    assert!(hold(&res, &heap));
                    res
                };
                assert_eq!(r.GetGPUVirtualAddress() % 256, 0);
                let pattern = (i % 251 + 1) as u8;
                let mut p = std::ptr::null_mut();
                let source = upload.as_ref().unwrap_or(&r);
                source.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut p)).unwrap();
                let dst = if staged { off as usize } else { 0 };
                std::ptr::write_bytes(p.cast::<u8>().add(dst), pattern, len as usize);
                source.Unmap(0, None);
                if staged {
                    list.CopyBufferRegion(&r, 0, source, off, len);
                    list.ResourceBarrier(&[crate::host::transition(&r, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                }
                expected[off as usize..(off + len) as usize].fill(pattern);
                list.CopyBufferRegion(&target, off, &r, 0, width);
                off += width;
                live.push(r);
            }
            drop(small);
            drop(medium);
            list.Close().unwrap();
            q.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = dev.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            q.Signal(&fence, 1).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 30000), WAIT_OBJECT_0);
            CloseHandle(event).unwrap();
            let mut p = std::ptr::null_mut();
            target.Map(0, None, Some(&mut p)).unwrap();
            let actual = std::slice::from_raw_parts(p.cast::<u8>(), expected.len());
            assert_eq!(actual.iter().zip(&expected).position(|(a,b)| a != b), None);
            target.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            println!("R3 tight={tight} staged={staged} copies={} verified_bytes={} heaps={} heap_KiB={}",
                     sizes.len(), expected.len(), count.get(), count.get()*SLAB/1024);
            results.push(count.get());
        }
        assert!(results[1] < results[0]);
        assert_eq!(results[1],results[2]);
    }
}

// Only exported from the standalone hardware test when the linker is
// explicitly given /EXPORT. The game exports its own values in agility.rs.
#[cfg(test)]
#[unsafe(no_mangle)]
#[used]
pub static D3D12SDKVersion: u32 = 620;

#[cfg(test)]
#[repr(transparent)]
pub struct SdkDir(*const u8);
#[cfg(test)]
// SAFETY: immutable pointer to a static, zero-terminated path.
unsafe impl Sync for SdkDir {}

#[cfg(test)]
#[unsafe(no_mangle)]
#[used]
pub static D3D12SDKPath: SdkDir = SdkDir(c".\\D3D12\\".as_ptr().cast());
