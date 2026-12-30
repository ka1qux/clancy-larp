//! The colour of a presented frame without the title's interface, for frame
//! generation's UI exclusion (DLSS-G's `DLSSG.HUDLess`, FSR's
//! `without_interface`): where the engine draws its interface into the texture
//! it presents by one triangle of the interface composite, the texture as it
//! is before that draw is copied into one of our textures in front of it,
//! and the present after the list's submission takes the copy.
//!
//! [`before_draw`] is called from `recorder` before a draw into a single
//! colour target with no depth, while frame generation is on ([`wanted`]):
//! if the target is one the title presents ([`SHOWN`]) and the draw is the
//! title's interface composite ([`INTERFACE_COMPOSITE`]; one triangle, one
//! instance), the target is copied. [`presented`] is called from
//! `screen_generated` at the present of a texture, and returns the copy.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

/// The interface composite's shader hashes (blake3's first 8 bytes as u64,
/// matching the pack's). One is the vertex or mesh program, the other the
/// pixel program.
const INTERFACE_COMPOSITE: [u64; 2] = [0x0602_c238_4acb_b3b2, 0xa78d_088f_a55a_a495];

/// Whether draws are looked at for the colour without the interface:
/// frame generation is on, and `CLANCY_FG_HUDLESS` is not off.
pub(super) fn wanted() -> bool {
    static OFF: AtomicBool = AtomicBool::new(false);
    static CHECKED: AtomicBool = AtomicBool::new(false);
    if !CHECKED.load(Relaxed) {
        let off = std::env::var("CLANCY_FG_HUDLESS")
            .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"));
        OFF.store(off, Relaxed);
        CHECKED.store(true, Relaxed);
        if off {
            tracing::info!("hudless: CLANCY_FG_HUDLESS=0, interface capture off");
        }
    }
    !OFF.load(Relaxed) && super::generate::to_a_frame() > 0
}

/// The host textures of the last presents (their addresses).
static SHOWN: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static SHOWN_NEXT: AtomicU32 = AtomicU32::new(0);

struct Copied {
    target: usize,
    texture: ID3D12Resource,
}

/// Copies recorded in lists, waiting to be taken at present.
static PENDING: Mutex<Vec<Copied>> = Mutex::new(Vec::new());

struct HudlessTextures {
    size: [u32; 2],
    format: DXGI_FORMAT,
    ring: [ID3D12Resource; 4],
}

static TEXTURES: Mutex<Option<HudlessTextures>> = Mutex::new(None);
static NEXT_SLOT: AtomicU32 = AtomicU32::new(0);

static COPIES: AtomicU64 = AtomicU64::new(0);
static TAGGED: AtomicU64 = AtomicU64::new(0);
static MISSING: AtomicU64 = AtomicU64::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Before a draw into `target` alone (no depth), with frame generation on:
/// if `target` is a texture the title presents and the draw is the interface
/// composite, the target is copied into a texture of ours, recorded into
/// `list` in front of the draw. `hashes`: [compute, vertex, pixel].
///
/// # Safety
/// `list` is open; `target` is live and in a render-target layout within it.
pub(super) unsafe fn before_draw(
    list: &ID3D12GraphicsCommandList7,
    target: &ID3D12Resource,
    hashes: [Option<u64>; 3],
    is_triangle: bool,
) {
    let addr = target.as_raw() as usize;
    if addr == 0 || !SHOWN.iter().any(|s| s.load(Relaxed) == addr) {
        return;
    }
    let [_compute, vertex, pixel] = hashes;
    let both = [vertex, pixel];
    let composite = is_triangle
        && INTERFACE_COMPOSITE
            .iter()
            .all(|want| both.iter().any(|have| have.as_ref() == Some(want)));
    if !composite {
        static SEEN: Mutex<Vec<[Option<u64>; 2]>> = Mutex::new(Vec::new());
        let key = [vertex, pixel];
        let mut seen = lock(&SEEN);
        if !seen.contains(&key) && seen.len() < 24 {
            seen.push(key);
            tracing::info!(
                ?vertex, ?pixel, is_triangle,
                "hudless: pipeline draws into a presented texture \
                 (the interface composite does; another drawn here before it \
                 would be in the colour without the interface)"
            );
        }
        return;
    }
    let Some(copy_to) = hudless_texture(target) else { return };
    // Transition target to copy source, copy, transition back.
    // SAFETY: an open list; the target is in RENDER_TARGET layout after the
    // tracker's barriers, and the copy destination is in COMMON.
    unsafe {
        let before = [
            barrier(target, D3D12_BARRIER_SYNC_RENDER_TARGET, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_RENDER_TARGET, D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_LAYOUT_RENDER_TARGET, D3D12_BARRIER_LAYOUT_COPY_SOURCE),
            barrier(&copy_to, D3D12_BARRIER_SYNC_NONE, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_NO_ACCESS, D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST),
        ];
        let group = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: before.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: before.as_ptr() },
        };
        list.Barrier(&[group]);
        list.CopyResource(&copy_to, target);
        let after = [
            barrier(target, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_RENDER_TARGET, D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_RENDER_TARGET, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_RENDER_TARGET),
            barrier(&copy_to, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_NONE, D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_NO_ACCESS, D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_BARRIER_LAYOUT_COMMON),
        ];
        let group = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: after.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: after.as_ptr() },
        };
        list.Barrier(&[group]);
    }
    let mut pending = lock(&PENDING);
    pending.retain(|c| c.target != addr);
    pending.push(Copied { target: addr, texture: copy_to });
    COPIES.fetch_add(1, Relaxed);
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Relaxed) {
        let desc = unsafe { target.GetDesc() };
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            format = desc.Format.0,
            "frame generation: the colour without the interface is copied \
             in front of the title's interface composite (first time)"
        );
    }
}

fn barrier(
    texture: &ID3D12Resource,
    sync_before: D3D12_BARRIER_SYNC,
    sync_after: D3D12_BARRIER_SYNC,
    access_before: D3D12_BARRIER_ACCESS,
    access_after: D3D12_BARRIER_ACCESS,
    layout_before: D3D12_BARRIER_LAYOUT,
    layout_after: D3D12_BARRIER_LAYOUT,
) -> D3D12_TEXTURE_BARRIER {
    D3D12_TEXTURE_BARRIER {
        SyncBefore: sync_before,
        SyncAfter: sync_after,
        AccessBefore: access_before,
        AccessAfter: access_after,
        LayoutBefore: layout_before,
        LayoutAfter: layout_after,
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE {
            IndexOrFirstMipLevel: 0xffff_ffff,
            NumMipLevels: 0,
            FirstArraySlice: 0,
            NumArraySlices: 0,
            FirstPlane: 0,
            NumPlanes: 0,
        },
        Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
    }
}

/// One of four textures the colour without the interface is copied to, made
/// like `target`; `None` if `target` is no plain 2D texture, or all four
/// are in use.
fn hudless_texture(target: &ID3D12Resource) -> Option<ID3D12Resource> {
    let desc = unsafe { target.GetDesc() };
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1;
    if !plain {
        return None;
    }
    let size = [desc.Width as u32, desc.Height];
    let format = desc.Format;
    let mut slot = lock(&TEXTURES);
    if slot.as_ref().is_none_or(|t| t.size != size || t.format != format) {
        let new_desc = super::generate::plain(size, format, D3D12_RESOURCE_FLAG_NONE);
        let mut device: Option<ID3D12Device> = None;
        unsafe { target.GetDevice(&mut device) }.ok()?;
        let device = device?;
        let ring: Vec<_> = (0..4)
            .map(|_| super::generate::texture(&device, &new_desc))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let ring: [ID3D12Resource; 4] = ring.try_into().ok()?;
        *slot = Some(HudlessTextures { size, format, ring });
    }
    let textures = &slot.as_ref()?.ring;
    let pending = lock(&PENDING);
    let next = NEXT_SLOT.fetch_add(1, Relaxed) as usize;
    for i in 0..4 {
        let pick = (next + i) % 4;
        let addr = textures[pick].as_raw() as usize;
        if !pending.iter().any(|c| c.texture.as_raw() as usize == addr) {
            return Some(textures[pick].clone());
        }
    }
    None
}

/// At a present of `texture`: mark it as one the title presents, and return
/// the copy of it without the interface, if one was captured.
pub(super) fn presented(texture: &ID3D12Resource) -> Option<ID3D12Resource> {
    let addr = texture.as_raw() as usize;
    if addr == 0 {
        return None;
    }
    if !SHOWN.iter().any(|s| s.load(Relaxed) == addr) {
        SHOWN[SHOWN_NEXT.fetch_add(1, Relaxed) as usize % SHOWN.len()].store(addr, Relaxed);
    }
    let mut pending = lock(&PENDING);
    let first = pending.iter().position(|c| c.target == addr).map(|i| pending.remove(i));
    pending.retain(|c| c.target != addr);
    if first.is_some() {
        TAGGED.fetch_add(1, Relaxed);
    } else if wanted() {
        MISSING.fetch_add(1, Relaxed);
    }
    static REPORT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let mut report = lock(&REPORT);
    if report.is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(10)) {
        *report = Some(now);
        drop(report);
        let copies = COPIES.swap(0, Relaxed);
        let tagged = TAGGED.swap(0, Relaxed);
        let missing = MISSING.swap(0, Relaxed);
        if copies > 0 || tagged > 0 || missing > 0 {
            tracing::debug!(copies, tagged, missing, "hudless copies, last ten seconds");
        }
    }
    first.map(|c| c.texture)
}
