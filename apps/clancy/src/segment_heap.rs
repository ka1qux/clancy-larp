//! A segment heap of the layer's own (Windows 10 2004 and later), for what goes through Rust's
//! global allocator.
//!
//! The process's default heap keeps its free blocks over 16 KB in one list, walked under the
//! heap's one lock: with the 15,000 or so blocks of every size that minutes of play leave, a
//! 40 KB block took 6 ms (median, 111 ms at worst) while ten threads streamed at the title's
//! own rate, and every other thread that asked for memory meanwhile waited behind it. The same
//! run on a segment heap: 0.7 us (0.4 ms at worst), with no more memory committed at its end.
//!
//! `RtlCreateHeap` makes one of either kind and says nothing where it does not know the flag
//! (Wine, an older Windows), so the heap it gives is looked at: not a segment heap, it is let
//! go and the process's own serves as before. The title's blocks that the layer takes from
//! Rust's allocator (`XMemAllocDefault`, the audio heap) come from here too; its own `malloc`
//! and `XMemVirtualAlloc` do not.

use std::alloc::Layout;
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlCreateHeap(flags: u32, base: *mut c_void, reserve: usize, commit: usize, lock: *mut c_void, parameters: *mut c_void) -> *mut c_void;
    fn RtlDestroyHeap(heap: *mut c_void) -> *mut c_void;
    fn RtlAllocateHeap(heap: *mut c_void, flags: u32, size: usize) -> *mut c_void;
    fn RtlReAllocateHeap(heap: *mut c_void, flags: u32, at: *mut c_void, size: usize) -> *mut c_void;
    fn RtlFreeHeap(heap: *mut c_void, flags: u32, at: *mut c_void) -> u8;
}

const GROWABLE: u32 = 0x2;
const ZERO: u32 = 0x8;
const SEGMENT: u32 = 0x100;
/// Every heap's signature is at this offset; a segment heap's is this one.
const SIGNATURE_AT: usize = 16;
const SEGMENT_SIGNATURE: u32 = 0xddee_ddee;
/// What a block of either heap is aligned to on 64-bit Windows.
const ALIGNED: usize = 16;

static HEAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Makes the heap; whether there is one. Allocates nothing of ours: it runs inside the
/// allocator, at the process's first allocation. Two threads there at once keep one heap, and
/// the one that got none uses the other's.
pub(crate) fn begin() -> bool {
    if !HEAP.load(Ordering::Acquire).is_null() {
        return true;
    }
    // SAFETY: a growable heap with the system's own reserve, lock and parameters; the signature
    // is within the header of the heap just made.
    unsafe {
        let heap = RtlCreateHeap(GROWABLE | SEGMENT, std::ptr::null_mut(), 0, 0, std::ptr::null_mut(), std::ptr::null_mut());
        if heap.is_null() {
            return !HEAP.load(Ordering::Acquire).is_null();
        }
        if heap.byte_add(SIGNATURE_AT).cast::<u32>().read() != SEGMENT_SIGNATURE {
            RtlDestroyHeap(heap);
            return false;
        }
        if HEAP.compare_exchange(std::ptr::null_mut(), heap, Ordering::AcqRel, Ordering::Acquire).is_err() {
            RtlDestroyHeap(heap);
        }
    }
    true
}

/// # Safety
/// `GlobalAlloc::alloc`'s, after [`begin`] said yes.
#[inline]
pub(crate) unsafe fn alloc(layout: Layout, zeroed: bool) -> *mut u8 {
    let flags = if zeroed { ZERO } else { 0 };
    let heap = HEAP.load(Ordering::Relaxed);
    if layout.align() <= ALIGNED {
        // SAFETY: the heap lives as long as the process.
        return unsafe { RtlAllocateHeap(heap, flags, layout.size()) }.cast();
    }
    let Some(size) = layout.size().checked_add(layout.align()) else { return std::ptr::null_mut() };
    // SAFETY: as above; the block has `align` bytes more than asked, so an aligned address at
    // least 16 past its start has `size` bytes, and the 8 before it hold where the block starts.
    unsafe {
        let block = RtlAllocateHeap(heap, flags, size).cast::<u8>();
        if block.is_null() {
            return block;
        }
        let at = block.add(layout.align() - (block as usize & (layout.align() - 1)));
        at.cast::<*mut u8>().sub(1).write(block);
        at
    }
}

/// # Safety
/// `GlobalAlloc::dealloc`'s, for a block of [`alloc`] or [`realloc`].
#[inline]
pub(crate) unsafe fn dealloc(at: *mut u8, layout: Layout) {
    // SAFETY: a block over-aligned has its start written before it by `alloc`.
    unsafe {
        let block = if layout.align() <= ALIGNED { at } else { at.cast::<*mut u8>().sub(1).read() };
        RtlFreeHeap(HEAP.load(Ordering::Relaxed), 0, block.cast());
    }
}

/// # Safety
/// `GlobalAlloc::realloc`'s, for a block of [`alloc`] or [`realloc`].
#[inline]
pub(crate) unsafe fn realloc(at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    if layout.align() <= ALIGNED {
        // SAFETY: a block of this heap, not over-aligned.
        return unsafe { RtlReAllocateHeap(HEAP.load(Ordering::Relaxed), 0, at.cast(), size) }.cast();
    }
    // SAFETY: the caller's size with this alignment is a layout; the bytes copied are in both.
    unsafe {
        let new = alloc(Layout::from_size_align_unchecked(size, layout.align()), false);
        if !new.is_null() {
            std::ptr::copy_nonoverlapping(at, new, layout.size().min(size));
            dealloc(at, layout);
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_of_every_alignment_keep_their_bytes() {
        if !begin() {
            // An older Windows: the process's heap serves.
            return;
        }
        assert!(begin(), "asked again");
        for align in [1usize, 8, 16, 32, 64, 4096, 65536] {
            for size in [1usize, 15, 200, 4096, 40_000, 600_000, 3 << 20] {
                let layout = Layout::from_size_align(size, align).unwrap();
                // SAFETY: each block is used within its size and freed once.
                unsafe {
                    let zeros = alloc(layout, true);
                    assert_eq!(zeros as usize % align, 0, "{size} {align}");
                    assert!(std::slice::from_raw_parts(zeros, size).iter().all(|&b| b == 0));
                    zeros.write_bytes(0xa5, size);
                    let larger = realloc(zeros, layout, size * 2);
                    assert_eq!(larger as usize % align, 0, "{size} {align}");
                    assert!(std::slice::from_raw_parts(larger, size).iter().all(|&b| b == 0xa5));
                    let twice = Layout::from_size_align(size * 2, align).unwrap();
                    let smaller = realloc(larger, twice, 1);
                    assert_eq!(smaller.read(), 0xa5);
                    dealloc(smaller, Layout::from_size_align(1, align).unwrap());
                }
            }
        }
    }

    #[test]
    fn a_size_there_is_no_memory_for_is_null() {
        if begin() {
            for align in [8, 4096] {
                let layout = Layout::from_size_align(isize::MAX as usize - align, align).unwrap();
                // SAFETY: nothing is given.
                assert!(unsafe { alloc(layout, false) }.is_null());
            }
        }
    }
}
