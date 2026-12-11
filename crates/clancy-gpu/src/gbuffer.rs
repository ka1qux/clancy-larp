//! GTA VI G-buffer MRT discovery and one-shot GPU readback dumper
//! (`CLANCY_GBUFFER_DUMP`).
//!
//! When `CLANCY_GBUFFER_DUMP` is unset (the default), [`enabled`] is a single
//! `OnceLock` load with zero locks and zero allocations.
//!
//! When enabled (`CLANCY_GBUFFER_DUMP=1` or `CLANCY_GBUFFER_DUMP=<folder>`):
//! 1. [`note_targets`] (called from `crate::draw` on `OMSetRenderTargets`)
//!    records every multi-render-target pass (`targets.len() >= 2`) bound in
//!    the current frame: RTV/DSV title pointers, DXGI formats, dimensions, and
//!    bind counts.
//! 2. [`on_upscale_dispatch`] (called from `crate::dlss::dispatch` right
//!    before NGX evaluation) waits until the world is live
//!    (`dispatch >= 120` and a render-resolution MRT pass with at least 3 RTVs
//!    was seen in the frame), logs every distinct render-resolution MRT pass,
//!    and performs a **one-shot** GPU copy of the primary G-buffer MRT pass
//!    (all RTVs, DSV depth plane, optional stencil plane) plus the upscaler's
//!    `color`, `depth`, and `vectors` into D3D12 readback buffers.
//! 3. Once the command list's GPU execution finishes, a background worker writes
//!    raw `.bin` files and `manifest.json` (format, dimensions, row pitch,
//!    pointer aliases) into the dump folder for offline channel inspection.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::resource::HostTexture;

/// Minimum upscale dispatches before triggering the one-shot G-buffer dump
/// (skips boot/menu frames so the 3D world G-buffer is active).
pub(crate) const MIN_DISPATCHES: u64 = 120;

/// Minimum colour render targets required for a pass to qualify as the primary
/// deferred G-buffer pass.
pub(crate) const MIN_GBUFFER_RTVS: usize = 3;

/// Upper bound on distinct MRT passes retained per frame to bound memory even
/// under unusual command-list patterns.
const MAX_PASSES_PER_FRAME: usize = 128;

/// Resolved output directory if `CLANCY_GBUFFER_DUMP` is enabled, else `None`.
fn dump_dir() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let val = std::env::var("CLANCY_GBUFFER_DUMP").ok();
        let capture = std::env::var("CLANCY_CAPTURE").ok();
        let dir = parse_dump_env(val.as_deref(), capture.as_deref());
        if let Some(ref path) = dir {
            tracing::info!(
                path = %path.display(),
                min_dispatches = MIN_DISPATCHES,
                min_rtvs = MIN_GBUFFER_RTVS,
                "gbuffer: CLANCY_GBUFFER_DUMP enabled (one-shot MRT discovery & readback)"
            );
        }
        dir
    })
    .as_ref()
}

/// Parses `CLANCY_GBUFFER_DUMP` (with optional `CLANCY_CAPTURE` fallback when
/// set to a truthy boolean flag like `"1"` or `"true"`).
fn parse_dump_env(val: Option<&str>, capture_dir: Option<&str>) -> Option<PathBuf> {
    let raw = val?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.eq_ignore_ascii_case("0")
        || raw.eq_ignore_ascii_case("off")
        || raw.eq_ignore_ascii_case("false")
        || raw.eq_ignore_ascii_case("no")
    {
        return None;
    }
    if raw == "1"
        || raw.eq_ignore_ascii_case("on")
        || raw.eq_ignore_ascii_case("true")
        || raw.eq_ignore_ascii_case("yes")
    {
        if let Some(cap) = capture_dir.map(str::trim).filter(|s| !s.is_empty()) {
            return Some(PathBuf::from(cap).join("gbuffer"));
        }
        return Some(PathBuf::from("gbuffer-dump"));
    }
    Some(PathBuf::from(raw))
}

/// Whether G-buffer MRT discovery and one-shot dumping is active.
///
/// Fast path when `CLANCY_GBUFFER_DUMP` is unset: a single `OnceLock` check
/// with zero locks and zero allocations.
#[inline]
pub(crate) fn enabled() -> bool {
    dump_dir().is_some()
}

/// Metadata captured for a bound render target or depth-stencil texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TargetInfo {
    pub(crate) title_ptr: usize,
    pub(crate) format: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) mip_levels: u16,
    pub(crate) array_size: u16,
    pub(crate) sample_count: u32,
}

/// A distinct multi-render-target binding (`rtvs.len() >= 2`) seen in a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MrtPass {
    pub(crate) rtvs: Vec<TargetInfo>,
    pub(crate) depth: Option<TargetInfo>,
    pub(crate) bind_count: u32,
    pub(crate) first_seen: u32,
}

impl MrtPass {
    fn matches_ptrs(&self, targets: &[usize], depth: usize) -> bool {
        let depth_matches = self.depth.as_ref().map_or(0, |d| d.title_ptr) == depth;
        depth_matches
            && self.rtvs.len() == targets.len()
            && self.rtvs.iter().zip(targets).all(|(t, &p)| t.title_ptr == p)
    }

    /// True when every RTV in this pass is single-sampled and matches `render`.
    pub(crate) fn matches_render(&self, render: [u32; 2]) -> bool {
        !self.rtvs.is_empty()
            && self
                .rtvs
                .iter()
                .all(|t| t.width == render[0] && t.height == render[1] && t.sample_count <= 1)
    }
}

#[derive(Default)]
struct FrameState {
    passes: Vec<MrtPass>,
    next_order: u32,
}

static FRAME: Mutex<FrameState> = Mutex::new(FrameState {
    passes: Vec::new(),
    next_order: 0,
});
static DISPATCH_COUNT: AtomicU64 = AtomicU64::new(0);
static DUMPED: AtomicBool = AtomicBool::new(false);

fn describe_title_target(ptr: usize) -> TargetInfo {
    if let Some(tex) = crate::resource::host_resource(ptr as This) {
        // SAFETY: live host resource owned by the title resource table.
        let desc = unsafe { tex.GetDesc() };
        TargetInfo {
            title_ptr: ptr,
            format: desc.Format.0 as u32,
            width: desc.Width as u32,
            height: desc.Height,
            mip_levels: desc.MipLevels,
            array_size: desc.DepthOrArraySize,
            sample_count: desc.SampleDesc.Count,
        }
    } else {
        TargetInfo {
            title_ptr: ptr,
            format: 0,
            width: 0,
            height: 0,
            mip_levels: 0,
            array_size: 0,
            sample_count: 0,
        }
    }
}

/// Records an `OMSetRenderTargets` binding from `crate::draw::targets_viewed`.
///
/// Must only be called when [`enabled`] is true. Ignores single-target passes
/// (`targets.len() < 2`) and becomes a relaxed atomic no-op once the one-shot
/// dump has been triggered.
pub(crate) fn note_targets(targets: &[usize], depth: usize) {
    if targets.len() < 2 || DUMPED.load(Ordering::Relaxed) {
        return;
    }
    // Fast path: if this exact (targets, depth) set was already recorded in
    // this frame, just bump its bind count without calling `GetDesc()`.
    {
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = frame.passes.iter_mut().find(|p| p.matches_ptrs(targets, depth)) {
            existing.bind_count = existing.bind_count.saturating_add(1);
            return;
        }
        if frame.passes.len() >= MAX_PASSES_PER_FRAME {
            return;
        }
    }

    // First time seeing this MRT pass in this frame: query descriptors outside
    // the frame mutex.
    let rtvs: Vec<TargetInfo> = targets.iter().copied().map(describe_title_target).collect();
    let depth_info = (depth != 0).then(|| describe_title_target(depth));

    let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = frame.passes.iter_mut().find(|p| p.matches_ptrs(targets, depth)) {
        existing.bind_count = existing.bind_count.saturating_add(1);
        return;
    }
    if frame.passes.len() >= MAX_PASSES_PER_FRAME {
        return;
    }
    let first_seen = frame.next_order;
    frame.next_order = frame.next_order.saturating_add(1);
    frame.passes.push(MrtPass {
        rtvs,
        depth: depth_info,
        bind_count: 1,
        first_seen,
    });
}

/// Selects the primary G-buffer MRT pass from `passes` matching `render`
/// resolution.
///
/// Qualification:
/// - `rtvs.len() >= MIN_GBUFFER_RTVS` (at least 3 colour targets)
/// - Every RTV matches `render[0] x render[1]` and is single-sampled
///
/// Ranking (highest wins):
/// 1. Largest RTV count
/// 2. Has a bound depth buffer (`depth.is_some()`)
/// 3. Highest `bind_count` (main geometry pass binds many draws)
/// 4. Earliest `first_seen` order (deterministic tie-break)
pub(crate) fn select_primary_pass(passes: &[MrtPass], render: [u32; 2]) -> Option<usize> {
    if render[0] == 0 || render[1] == 0 {
        return None;
    }
    passes
        .iter()
        .enumerate()
        .filter(|(_, p)| p.rtvs.len() >= MIN_GBUFFER_RTVS && p.matches_render(render))
        .max_by(|(_, a), (_, b)| {
            a.rtvs
                .len()
                .cmp(&b.rtvs.len())
                .then_with(|| a.depth.is_some().cmp(&b.depth.is_some()))
                .then_with(|| a.bind_count.cmp(&b.bind_count))
                .then_with(|| b.first_seen.cmp(&a.first_seen))
        })
        .map(|(idx, _)| idx)
}

/// Returns whether a dump should fire for `(dispatch_count, passes, render)`.
fn should_trigger_dump(dispatch_count: u64, passes: &[MrtPass], render: [u32; 2]) -> Option<usize> {
    if dispatch_count < MIN_DISPATCHES {
        return None;
    }
    select_primary_pass(passes, render)
}

/// Called from `crate::dlss::dispatch` right before NGX evaluate when
/// [`enabled`] is true.
pub(crate) fn on_upscale_dispatch(
    list: &HostList,
    render: [u32; 2],
    color: This,
    depth: This,
    vectors: This,
) {
    let Some(out_dir) = dump_dir() else { return };
    if DUMPED.load(Ordering::Relaxed) {
        return;
    }
    let dispatch = DISPATCH_COUNT.fetch_add(1, Ordering::Relaxed).wrapping_add(1);

    let passes = {
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        frame.next_order = 0;
        std::mem::take(&mut frame.passes)
    };

    let Some(primary_idx) = should_trigger_dump(dispatch, &passes, render) else {
        return;
    };

    // One-shot atomic claim so only a single dispatch dumps per session.
    if DUMPED.swap(true, Ordering::AcqRel) {
        return;
    }

    let render_passes: Vec<(usize, &MrtPass)> = passes
        .iter()
        .enumerate()
        .filter(|(_, p)| p.matches_render(render))
        .collect();

    log_render_mrt_summary(dispatch, render, &passes, &render_passes, primary_idx, out_dir);

    let Some(host) = crate::host::host() else {
        tracing::warn!("gbuffer: host device unavailable; skipping readback dump");
        return;
    };

    let primary = &passes[primary_idx];
    let mut entries: Vec<ReadbackEntry> = Vec::new();

    // 1. Copy all RTVs of the primary render-resolution MRT pass.
    for (i, rtv) in primary.rtvs.iter().enumerate() {
        let name = format!("gbuffer_rtv{i}");
        if let Some(copy) = crate::resource::host_copy(rtv.title_ptr as This) {
            if let Some(entry) = copy_host_texture(
                &host.device,
                list,
                &copy,
                0,
                name,
                "gbuffer_rtv",
                rtv.title_ptr,
            ) {
                entries.push(entry);
            }
        } else {
            tracing::warn!(
                name,
                title_ptr = format_args!("{:#x}", rtv.title_ptr),
                "gbuffer: primary MRT RTV has no host copy; skipped"
            );
        }
    }

    // 2. Copy the primary MRT pass's DSV (depth plane, plus stencil plane if 2-plane).
    if let Some(dsv) = &primary.depth {
        if let Some(copy) = crate::resource::host_copy(dsv.title_ptr as This) {
            if let Some(entry) = copy_host_texture(
                &host.device,
                list,
                &copy,
                0,
                "gbuffer_dsv".to_owned(),
                "gbuffer_dsv",
                dsv.title_ptr,
            ) {
                entries.push(entry);
            }
            // If this is a 2-plane depth-stencil texture (mip=1, array=1),
            // also capture plane 1 (stencil / material classification bits).
            if copy.shape() == [1, 1, 2]
                && let Some(entry) = copy_host_texture(
                    &host.device,
                    list,
                    &copy,
                    1,
                    "gbuffer_dsv_stencil".to_owned(),
                    "gbuffer_dsv_stencil",
                    dsv.title_ptr,
                )
            {
                entries.push(entry);
            }
        } else {
            tracing::warn!(
                title_ptr = format_args!("{:#x}", dsv.title_ptr),
                "gbuffer: primary MRT DSV has no host copy; skipped"
            );
        }
    }

    // 3. Copy upscaler inputs (color, depth, motion vectors) through the same
    //    `host_copy` -> `layout_of_now` -> `barriers::around` path so textures
    //    in `LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE` (or any non-copy-source
    //    layout) are bracketed symmetrically.
    for (name, role, title_ptr) in [
        ("upscale_color", "upscale_color", color),
        ("upscale_depth", "upscale_depth", depth),
        ("upscale_vectors", "upscale_vectors", vectors),
    ] {
        if let Some(copy) = crate::resource::host_copy(title_ptr) {
            if let Some(entry) = copy_host_texture(
                &host.device,
                list,
                &copy,
                0,
                name.to_owned(),
                role,
                title_ptr as usize,
            ) {
                entries.push(entry);
            }
        } else {
            tracing::warn!(
                name,
                title_ptr = format_args!("{:#x}", title_ptr as usize),
                "gbuffer: upscaler input has no host copy; skipped"
            );
        }
    }

    if entries.is_empty() {
        tracing::warn!("gbuffer: no textures could be copied for readback; nothing scheduled");
        return;
    }

    let manifest_passes: Vec<ManifestPass> = render_passes
        .iter()
        .map(|&(idx, p)| ManifestPass {
            index: idx,
            is_primary: idx == primary_idx,
            bind_count: p.bind_count,
            rtvs: p.rtvs.clone(),
            depth: p.depth.clone(),
        })
        .collect();

    let meta = DumpMeta {
        dispatch,
        render,
        primary_pass_index: primary_idx,
        total_mrt_passes_in_frame: passes.len(),
        render_passes: manifest_passes,
    };

    // `defer_host` fires at command-list submission time; `hold` drops only
    // after the GPU fence completes and the host list is retired (`clear`).
    // Pairing the two guarantees we never map readback memory before the GPU
    // finishes `CopyTextureRegion`, and lets us retry if the list is reset
    // without ever being submitted.
    let submitted = Arc::new(AtomicBool::new(false));
    {
        let submitted = Arc::clone(&submitted);
        list.defer_host(move || {
            submitted.store(true, Ordering::Release);
        });
    }
    let count = entries.len();
    list.hold(Box::new(PendingDump {
        submitted,
        out_dir: out_dir.clone(),
        meta,
        entries,
    }));
    tracing::info!(
        dispatch,
        textures = count,
        dir = %out_dir.display(),
        "gbuffer: scheduled one-shot readback of primary MRT pass + upscaler inputs"
    );
}

fn log_render_mrt_summary(
    dispatch: u64,
    render: [u32; 2],
    all_passes: &[MrtPass],
    render_passes: &[(usize, &MrtPass)],
    primary_idx: usize,
    out_dir: &Path,
) {
    tracing::info!(
        dispatch,
        render = format_args!("{}x{}", render[0], render[1]),
        matching_mrt_passes = render_passes.len(),
        total_mrt_passes = all_passes.len(),
        primary_pass = primary_idx,
        dump_dir = %out_dir.display(),
        "gbuffer: discovered render-resolution MRT passes"
    );
    for &(idx, pass) in render_passes {
        let mut rtv_summary = String::new();
        for (slot, rtv) in pass.rtvs.iter().enumerate() {
            if slot > 0 {
                rtv_summary.push_str(", ");
            }
            let _ = write!(
                rtv_summary,
                "rtv{slot}={:#x}:{}({}) {}x{}",
                rtv.title_ptr,
                rtv.format,
                dxgi_format_name(rtv.format),
                rtv.width,
                rtv.height,
            );
        }
        let dsv_summary = match &pass.depth {
            Some(d) => format!(
                "{:#x}:{}({}) {}x{}",
                d.title_ptr,
                d.format,
                dxgi_format_name(d.format),
                d.width,
                d.height,
            ),
            None => "none".to_owned(),
        };
        tracing::info!(
            pass = idx,
            primary = idx == primary_idx,
            rtv_count = pass.rtvs.len(),
            binds = pass.bind_count,
            rtvs = %rtv_summary,
            dsv = %dsv_summary,
            "gbuffer: MRT pass"
        );
    }
}

/// Copies subresource `subresource` of a title-managed `HostTexture` into a
/// fresh D3D12 readback buffer, bracketing with symmetric enhanced barriers.
fn copy_host_texture(
    device: &ID3D12Device,
    list: &HostList,
    copy: &Arc<HostTexture>,
    subresource: u32,
    name: String,
    role: &'static str,
    title_ptr: usize,
) -> Option<ReadbackEntry> {
    if copy.rest().is_some() {
        tracing::warn!(
            name,
            "gbuffer: skipping layer-owned legacy-state texture"
        );
        return None;
    }
    let texture = &copy.texture;
    // SAFETY: live host resource.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count != 1 {
        tracing::warn!(
            name,
            dim = desc.Dimension.0,
            samples = desc.SampleDesc.Count,
            "gbuffer: skipping non-2D or multisampled texture"
        );
        return None;
    }
    let Some(layout) = list.layout_of_now(copy, subresource) else {
        tracing::warn!(name, subresource, "gbuffer: could not resolve current layout; skipped");
        return None;
    };
    if layout == crate::barriers::LAYOUT_UNDEFINED {
        tracing::warn!(name, subresource, "gbuffer: texture is in UNDEFINED layout; skipped");
        return None;
    }

    let bracket = (!crate::barriers::holds(layout, crate::barriers::ACCESS_COPY_SOURCE)).then(|| {
        crate::barriers::around(
            texture,
            [subresource, 0, 0, 0, 0, 0],
            layout,
            crate::barriers::ACCESS_COPY_SOURCE,
        )
    });

    if let Some([to, _]) = bracket {
        crate::barriers::record_textures(&list.list, std::slice::from_ref(&to));
    } else {
        crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
    }

    let copied = record_readback_copy(device, &list.list, texture, subresource);

    if let Some([_, back]) = bracket {
        crate::barriers::record_textures(&list.list, std::slice::from_ref(&back));
    } else {
        crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
    }

    let (buffer, footprint, num_rows, row_size_bytes, total_bytes) = copied?;
    // Keep both the source HostTexture and readback buffer alive across GPU
    // execution.
    list.hold(Box::new(Arc::clone(copy)));
    list.keep(&buffer);

    Some(ReadbackEntry {
        name,
        role,
        title_ptr,
        host_ptr: texture.as_raw() as usize,
        subresource,
        resource_format: desc.Format.0 as u32,
        footprint_format: footprint.Footprint.Format.0 as u32,
        width: footprint.Footprint.Width,
        height: footprint.Footprint.Height,
        row_pitch: footprint.Footprint.RowPitch,
        num_rows,
        row_size_bytes,
        total_bytes,
        buffer,
    })
}

/// Allocates a D3D12 `READBACK` buffer for `subresource` of `texture` and
/// records `CopyTextureRegion` on `cmd`.
fn record_readback_copy(
    device: &ID3D12Device,
    cmd: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    subresource: u32,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64, u64)> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut num_rows = 0u32;
    let mut row_size_bytes = 0u64;
    let mut total_bytes = 0u64;
    // SAFETY: live device and texture; single-subresource footprint query.
    unsafe {
        let desc = texture.GetDesc();
        device.GetCopyableFootprints(
            &desc,
            subresource,
            1,
            0,
            Some(&mut footprint),
            Some(&mut num_rows),
            Some(&mut row_size_bytes),
            Some(&mut total_bytes),
        );
    }
    if total_bytes == 0 || num_rows == 0 {
        return None;
    }

    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let buf_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total_bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: valid readback buffer creation and copy on an open command list.
    unsafe {
        if let Err(e) = device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &buf_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut buffer,
        ) {
            tracing::warn!(error = %e, total_bytes, "gbuffer: failed to create readback buffer");
            return None;
        }
        let buffer = buffer?;
        crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, &buffer);

        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: subresource,
            },
        };
        cmd.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint, num_rows, row_size_bytes, total_bytes))
    }
}

struct ReadbackEntry {
    name: String,
    role: &'static str,
    title_ptr: usize,
    host_ptr: usize,
    subresource: u32,
    resource_format: u32,
    footprint_format: u32,
    width: u32,
    height: u32,
    row_pitch: u32,
    num_rows: u32,
    row_size_bytes: u64,
    total_bytes: u64,
    buffer: ID3D12Resource,
}

#[derive(Clone, Debug)]
struct ManifestPass {
    index: usize,
    is_primary: bool,
    bind_count: u32,
    rtvs: Vec<TargetInfo>,
    depth: Option<TargetInfo>,
}

#[derive(Clone, Debug)]
struct DumpMeta {
    dispatch: u64,
    render: [u32; 2],
    primary_pass_index: usize,
    total_mrt_passes_in_frame: usize,
    render_passes: Vec<ManifestPass>,
}

#[derive(Clone, Debug)]
struct ManifestFile {
    name: String,
    file: String,
    role: &'static str,
    title_ptr: usize,
    host_ptr: usize,
    subresource: u32,
    resource_format: u32,
    footprint_format: u32,
    width: u32,
    height: u32,
    row_pitch: u32,
    num_rows: u32,
    row_size_bytes: u64,
    total_bytes: u64,
    written: bool,
}

/// Held on `HostList` until after GPU completion (`HostList::clear`).
struct PendingDump {
    submitted: Arc<AtomicBool>,
    out_dir: PathBuf,
    meta: DumpMeta,
    entries: Vec<ReadbackEntry>,
}

impl Drop for PendingDump {
    fn drop(&mut self) {
        if !self.submitted.load(Ordering::Acquire) {
            tracing::warn!(
                "gbuffer: command list holding readbacks was reset without submission; re-arming one-shot dump"
            );
            DUMPED.store(false, Ordering::Release);
            return;
        }
        let entries = std::mem::take(&mut self.entries);
        let out_dir = self.out_dir.clone();
        let meta = self.meta.clone();
        let write = move || flush_dump_to_disk(&out_dir, &meta, entries);
        if let Err(e) = std::thread::Builder::new()
            .name("gbuffer-dump".into())
            .spawn(write)
        {
            tracing::warn!(error = %e, "gbuffer: failed to spawn dump writer thread");
        }
    }
}

fn flush_dump_to_disk(out_dir: &Path, meta: &DumpMeta, entries: Vec<ReadbackEntry>) {
    if let Err(e) = std::fs::create_dir_all(out_dir) {
        tracing::warn!(error = %e, dir = %out_dir.display(), "gbuffer: could not create dump directory");
        return;
    }

    let mut manifest_files = Vec::with_capacity(entries.len());
    let mut written_count = 0usize;

    for entry in entries {
        let filename = format!("{}.bin", entry.name);
        let path = out_dir.join(&filename);
        let padded_len = (entry.row_pitch as usize).saturating_mul(entry.num_rows as usize);
        let mapped_len = padded_len.min(entry.total_bytes as usize);

        let mut written = false;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: the command list that recorded `CopyTextureRegion` into
        // `entry.buffer` has completed on the GPU before `PendingDump::drop`.
        unsafe {
            match entry.buffer.Map(0, None, Some(&mut ptr)) {
                Ok(()) if !ptr.is_null() => {
                    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), mapped_len);
                    match write_padded_readback(&path, bytes, padded_len) {
                        Ok(()) => {
                            written = true;
                            written_count += 1;
                        }
                        Err(e) => {
                            tracing::warn!(
                                error = %e,
                                path = %path.display(),
                                "gbuffer: failed to write raw dump file"
                            );
                        }
                    }
                    entry.buffer.Unmap(0, None);
                }
                Ok(()) => {
                    tracing::warn!(name = %entry.name, "gbuffer: readback Map returned null");
                }
                Err(e) => {
                    tracing::warn!(error = %e, name = %entry.name, "gbuffer: readback Map failed");
                }
            }
        }

        manifest_files.push(ManifestFile {
            name: entry.name,
            file: filename,
            role: entry.role,
            title_ptr: entry.title_ptr,
            host_ptr: entry.host_ptr,
            subresource: entry.subresource,
            resource_format: entry.resource_format,
            footprint_format: entry.footprint_format,
            width: entry.width,
            height: entry.height,
            row_pitch: entry.row_pitch,
            num_rows: entry.num_rows,
            row_size_bytes: entry.row_size_bytes,
            total_bytes: entry.total_bytes,
            written,
        });
    }

    let manifest_json = format_manifest_json(meta, &manifest_files);
    let manifest_path = out_dir.join("manifest.json");
    match std::fs::write(&manifest_path, manifest_json) {
        Ok(()) => tracing::info!(
            dir = %out_dir.display(),
            manifest = %manifest_path.display(),
            files_written = written_count,
            files_total = manifest_files.len(),
            "gbuffer: one-shot dump written"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            manifest = %manifest_path.display(),
            "gbuffer: failed to write manifest.json"
        ),
    }
}

/// Writes `bytes` to `path` and zero-pads the final row tail up to
/// `padded_len` (`row_pitch * num_rows`) so offline readers can reshape
/// directly as `(num_rows, row_pitch)` even when D3D12's `total_bytes` omits
/// padding after the last row.
fn write_padded_readback(path: &Path, bytes: &[u8], padded_len: usize) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    let mut rem = padded_len.saturating_sub(bytes.len());
    if rem > 0 {
        const ZEROS: [u8; 4096] = [0; 4096];
        while rem > 0 {
            let chunk = rem.min(ZEROS.len());
            file.write_all(&ZEROS[..chunk])?;
            rem -= chunk;
        }
    }
    Ok(())
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_target_json(out: &mut String, t: &TargetInfo) {
    let _ = write!(
        out,
        "{{\"title_ptr\":\"{:#x}\",\"dxgi_format\":{},\"dxgi_format_name\":{},\"width\":{},\"height\":{},\"mip_levels\":{},\"array_size\":{},\"sample_count\":{}}}",
        t.title_ptr,
        t.format,
        json_escape(dxgi_format_name(t.format)),
        t.width,
        t.height,
        t.mip_levels,
        t.array_size,
        t.sample_count,
    );
}

fn format_manifest_json(meta: &DumpMeta, files: &[ManifestFile]) -> String {
    let mut out = String::with_capacity(2048);
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"dispatch\": {},", meta.dispatch);
    let _ = writeln!(
        out,
        "  \"render\": [{}, {}],",
        meta.render[0], meta.render[1]
    );
    let _ = writeln!(out, "  \"primary_pass_index\": {},", meta.primary_pass_index);
    let _ = writeln!(
        out,
        "  \"total_mrt_passes_in_frame\": {},",
        meta.total_mrt_passes_in_frame
    );
    let _ = writeln!(out, "  \"render_passes\": [");
    for (pi, pass) in meta.render_passes.iter().enumerate() {
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"index\": {},", pass.index);
        let _ = writeln!(out, "      \"is_primary\": {},", pass.is_primary);
        let _ = writeln!(out, "      \"bind_count\": {},", pass.bind_count);
        let _ = writeln!(out, "      \"rtv_count\": {},", pass.rtvs.len());
        let _ = write!(out, "      \"rtvs\": [");
        for (ri, rtv) in pass.rtvs.iter().enumerate() {
            if ri > 0 {
                out.push_str(", ");
            }
            format_target_json(&mut out, rtv);
        }
        let _ = writeln!(out, "],");
        let _ = write!(out, "      \"depth\": ");
        match &pass.depth {
            Some(d) => format_target_json(&mut out, d),
            None => out.push_str("null"),
        }
        out.push('\n');
        let comma = if pi + 1 < meta.render_passes.len() { "," } else { "" };
        let _ = writeln!(out, "    }}{comma}");
    }
    let _ = writeln!(out, "  ],");
    let _ = writeln!(out, "  \"files\": [");
    for (fi, f) in files.iter().enumerate() {
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"name\": {},", json_escape(&f.name));
        let _ = writeln!(out, "      \"file\": {},", json_escape(&f.file));
        let _ = writeln!(out, "      \"role\": {},", json_escape(f.role));
        let _ = writeln!(out, "      \"title_ptr\": \"{:#x}\",", f.title_ptr);
        let _ = writeln!(out, "      \"host_ptr\": \"{:#x}\",", f.host_ptr);
        let _ = writeln!(out, "      \"subresource\": {},", f.subresource);
        let _ = writeln!(out, "      \"dxgi_format\": {},", f.footprint_format);
        let _ = writeln!(
            out,
            "      \"dxgi_format_name\": {},",
            json_escape(dxgi_format_name(f.footprint_format))
        );
        let _ = writeln!(out, "      \"resource_format\": {},", f.resource_format);
        let _ = writeln!(
            out,
            "      \"resource_format_name\": {},",
            json_escape(dxgi_format_name(f.resource_format))
        );
        let _ = writeln!(out, "      \"width\": {},", f.width);
        let _ = writeln!(out, "      \"height\": {},", f.height);
        let _ = writeln!(out, "      \"row_pitch\": {},", f.row_pitch);
        let _ = writeln!(out, "      \"num_rows\": {},", f.num_rows);
        let _ = writeln!(out, "      \"row_size_bytes\": {},", f.row_size_bytes);
        let _ = writeln!(out, "      \"total_bytes\": {},", f.total_bytes);
        let _ = writeln!(out, "      \"written\": {}", f.written);
        let comma = if fi + 1 < files.len() { "," } else { "" };
        let _ = writeln!(out, "    }}{comma}");
    }
    let _ = writeln!(out, "  ]");
    let _ = writeln!(out, "}}");
    out
}

/// Human-readable DXGI format name for common G-buffer, depth, motion vector,
/// and colour formats.
pub(crate) fn dxgi_format_name(fmt: u32) -> &'static str {
    match fmt {
        0 => "UNKNOWN",
        1 => "R32G32B32A32_TYPELESS",
        2 => "R32G32B32A32_FLOAT",
        3 => "R32G32B32A32_UINT",
        4 => "R32G32B32A32_SINT",
        9 => "R16G16B16A16_TYPELESS",
        10 => "R16G16B16A16_FLOAT",
        11 => "R16G16B16A16_UNORM",
        12 => "R16G16B16A16_UINT",
        13 => "R16G16B16A16_SNORM",
        14 => "R16G16B16A16_SINT",
        15 => "R32G32_TYPELESS",
        16 => "R32G32_FLOAT",
        19 => "R32G8X24_TYPELESS",
        20 => "D32_FLOAT_S8X24_UINT",
        21 => "R32_FLOAT_X8X24_TYPELESS",
        22 => "X32_TYPELESS_G8X24_UINT",
        23 => "R10G10B10A2_TYPELESS",
        24 => "R10G10B10A2_UNORM",
        25 => "R10G10B10A2_UINT",
        26 => "R11G11B10_FLOAT",
        27 => "R8G8B8A8_TYPELESS",
        28 => "R8G8B8A8_UNORM",
        29 => "R8G8B8A8_UNORM_SRGB",
        30 => "R8G8B8A8_UINT",
        31 => "R8G8B8A8_SNORM",
        32 => "R8G8B8A8_SINT",
        33 => "R16G16_TYPELESS",
        34 => "R16G16_FLOAT",
        35 => "R16G16_UNORM",
        36 => "R16G16_UINT",
        37 => "R16G16_SNORM",
        38 => "R16G16_SINT",
        39 => "R32_TYPELESS",
        40 => "D32_FLOAT",
        41 => "R32_FLOAT",
        42 => "R32_UINT",
        43 => "R32_SINT",
        44 => "R24G8_TYPELESS",
        45 => "D24_UNORM_S8_UINT",
        46 => "R24_UNORM_X8_TYPELESS",
        47 => "X24_TYPELESS_G8_UINT",
        48 => "R8G8_TYPELESS",
        49 => "R8G8_UNORM",
        50 => "R8G8_UINT",
        51 => "R8G8_SNORM",
        52 => "R8G8_SINT",
        53 => "R16_TYPELESS",
        54 => "R16_FLOAT",
        55 => "D16_UNORM",
        56 => "R16_UNORM",
        57 => "R16_UINT",
        58 => "R16_SNORM",
        59 => "R16_SINT",
        60 => "R8_TYPELESS",
        61 => "R8_UNORM",
        62 => "R8_UINT",
        63 => "R8_SNORM",
        64 => "R8_SINT",
        87 => "B8G8R8A8_UNORM",
        90 => "B8G8R8A8_TYPELESS",
        91 => "B8G8R8A8_UNORM_SRGB",
        _ => "OTHER",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(ptr: usize, format: u32, width: u32, height: u32) -> TargetInfo {
        TargetInfo {
            title_ptr: ptr,
            format,
            width,
            height,
            mip_levels: 1,
            array_size: 1,
            sample_count: 1,
        }
    }

    #[test]
    fn disabled_fast_path_when_env_unset() {
        // Default test environment has CLANCY_GBUFFER_DUMP unset.
        if std::env::var_os("CLANCY_GBUFFER_DUMP").is_none() {
            assert!(!enabled());
            assert!(dump_dir().is_none());
        }
        assert_eq!(parse_dump_env(None, None), None);
        assert_eq!(parse_dump_env(Some(""), None), None);
        assert_eq!(parse_dump_env(Some("0"), None), None);
        assert_eq!(parse_dump_env(Some("false"), Some("C:\\cap")), None);
        assert_eq!(parse_dump_env(Some("OFF"), None), None);
    }

    #[test]
    fn parse_dump_env_supports_flag_and_explicit_folder() {
        assert_eq!(
            parse_dump_env(Some("1"), None),
            Some(PathBuf::from("gbuffer-dump"))
        );
        assert_eq!(
            parse_dump_env(Some("true"), Some("D:\\captures")),
            Some(PathBuf::from("D:\\captures").join("gbuffer"))
        );
        assert_eq!(
            parse_dump_env(Some("D:\\tmp\\my_gbuf"), Some("D:\\captures")),
            Some(PathBuf::from("D:\\tmp\\my_gbuf"))
        );
    }

    #[test]
    fn select_primary_ignores_smaller_shadow_half_res_and_few_rtv_passes() {
        let render = [1920, 1080];
        let passes = vec![
            // Half-res 4-RTV pass (should be ignored)
            MrtPass {
                rtvs: vec![
                    target(0x100, 28, 960, 540),
                    target(0x101, 24, 960, 540),
                    target(0x102, 28, 960, 540),
                    target(0x103, 10, 960, 540),
                ],
                depth: Some(target(0x1ff, 44, 960, 540)),
                bind_count: 200,
                first_seen: 0,
            },
            // Shadow atlas 4-RTV pass (should be ignored)
            MrtPass {
                rtvs: vec![
                    target(0x200, 28, 1024, 1024),
                    target(0x201, 28, 1024, 1024),
                    target(0x202, 28, 1024, 1024),
                    target(0x203, 28, 1024, 1024),
                ],
                depth: Some(target(0x2ff, 40, 1024, 1024)),
                bind_count: 500,
                first_seen: 1,
            },
            // Full-res 2-RTV pass (< MIN_GBUFFER_RTVS, should be ignored)
            MrtPass {
                rtvs: vec![
                    target(0x300, 10, 1920, 1080),
                    target(0x301, 34, 1920, 1080),
                ],
                depth: Some(target(0x3ff, 19, 1920, 1080)),
                bind_count: 900,
                first_seen: 2,
            },
            // Full-res 3-RTV decal pass
            MrtPass {
                rtvs: vec![
                    target(0x400, 28, 1920, 1080),
                    target(0x401, 24, 1920, 1080),
                    target(0x402, 28, 1920, 1080),
                ],
                depth: Some(target(0x4ff, 19, 1920, 1080)),
                bind_count: 40,
                first_seen: 3,
            },
            // Full-res 4-RTV main G-buffer pass (must win!)
            MrtPass {
                rtvs: vec![
                    target(0x500, 28, 1920, 1080),
                    target(0x501, 24, 1920, 1080),
                    target(0x502, 28, 1920, 1080),
                    target(0x503, 10, 1920, 1080),
                ],
                depth: Some(target(0x5ff, 19, 1920, 1080)),
                bind_count: 350,
                first_seen: 4,
            },
        ];

        assert_eq!(select_primary_pass(&passes, render), Some(4));
        // Below MIN_DISPATCHES, dump must not trigger.
        assert_eq!(should_trigger_dump(MIN_DISPATCHES - 1, &passes, render), None);
        // At MIN_DISPATCHES, dump triggers on pass 4.
        assert_eq!(should_trigger_dump(MIN_DISPATCHES, &passes, render), Some(4));
    }

    #[test]
    fn select_primary_tiebreaks_on_depth_then_bind_count_and_ignores_msaa() {
        let render = [1280, 720];
        let mut msaa_target = target(0x600, 28, 1280, 720);
        msaa_target.sample_count = 4;

        let passes = vec![
            // MSAA 5-RTV pass: must be ignored
            MrtPass {
                rtvs: vec![
                    msaa_target.clone(),
                    msaa_target.clone(),
                    msaa_target.clone(),
                    msaa_target.clone(),
                    msaa_target,
                ],
                depth: Some(target(0x6ff, 19, 1280, 720)),
                bind_count: 999,
                first_seen: 0,
            },
            // 4-RTV without depth, high bind count
            MrtPass {
                rtvs: vec![
                    target(0x700, 28, 1280, 720),
                    target(0x701, 24, 1280, 720),
                    target(0x702, 28, 1280, 720),
                    target(0x703, 10, 1280, 720),
                ],
                depth: None,
                bind_count: 800,
                first_seen: 1,
            },
            // 4-RTV with depth, lower bind count
            MrtPass {
                rtvs: vec![
                    target(0x800, 28, 1280, 720),
                    target(0x801, 24, 1280, 720),
                    target(0x802, 28, 1280, 720),
                    target(0x803, 10, 1280, 720),
                ],
                depth: Some(target(0x8ff, 19, 1280, 720)),
                bind_count: 15,
                first_seen: 2,
            },
            // 4-RTV with depth, higher bind count (must win!)
            MrtPass {
                rtvs: vec![
                    target(0x900, 28, 1280, 720),
                    target(0x901, 24, 1280, 720),
                    target(0x902, 28, 1280, 720),
                    target(0x903, 10, 1280, 720),
                ],
                depth: Some(target(0x9ff, 19, 1280, 720)),
                bind_count: 420,
                first_seen: 3,
            },
        ];

        assert_eq!(select_primary_pass(&passes, render), Some(3));
    }

    #[test]
    fn format_manifest_json_contains_exact_metadata() {
        let meta = DumpMeta {
            dispatch: 120,
            render: [1920, 1080],
            primary_pass_index: 0,
            total_mrt_passes_in_frame: 3,
            render_passes: vec![ManifestPass {
                index: 0,
                is_primary: true,
                bind_count: 256,
                rtvs: vec![
                    target(0x1000, 28, 1920, 1080),
                    target(0x2000, 24, 1920, 1080),
                    target(0x3000, 10, 1920, 1080),
                ],
                depth: Some(target(0x4000, 19, 1920, 1080)),
            }],
        };
        let files = vec![
            ManifestFile {
                name: "gbuffer_rtv0".to_owned(),
                file: "gbuffer_rtv0.bin".to_owned(),
                role: "gbuffer_rtv",
                title_ptr: 0x1000,
                host_ptr: 0xdeadbeef,
                subresource: 0,
                resource_format: 28,
                footprint_format: 28,
                width: 1920,
                height: 1080,
                row_pitch: 7680,
                num_rows: 1080,
                row_size_bytes: 7680,
                total_bytes: 7680 * 1080,
                written: true,
            },
            ManifestFile {
                name: "upscale_vectors".to_owned(),
                file: "upscale_vectors.bin".to_owned(),
                role: "upscale_vectors",
                title_ptr: 0,
                host_ptr: 0xcafebabe,
                subresource: 0,
                resource_format: 34,
                footprint_format: 34,
                width: 1920,
                height: 1080,
                row_pitch: 7680,
                num_rows: 1080,
                row_size_bytes: 7680,
                total_bytes: 7680 * 1080,
                written: true,
            },
        ];

        let json = format_manifest_json(&meta, &files);
        assert!(json.starts_with("{\n"));
        assert!(json.trim_end().ends_with('}'));
        assert!(json.contains("\"dispatch\": 120"));
        assert!(json.contains("\"render\": [1920, 1080]"));
        assert!(json.contains("\"dxgi_format_name\": \"R8G8B8A8_UNORM\""));
        assert!(json.contains("\"dxgi_format_name\": \"R16G16_FLOAT\""));
        assert!(json.contains("\"row_pitch\": 7680"));
        assert!(json.contains("\"file\": \"gbuffer_rtv0.bin\""));
        assert!(json.contains("\"file\": \"upscale_vectors.bin\""));
        assert!(json.contains("\"written\": true"));
    }

    #[test]
    fn write_padded_readback_zero_pads_final_row_to_full_pitch() {
        let dir = std::env::temp_dir().join(format!(
            "clancy_gbuffer_pad_test_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("padded.bin");
        // Simulate 2 rows with row_pitch=256, row_size_bytes=12 -> total_bytes=268.
        let mut src = vec![0xABu8; 268];
        src[256..268].fill(0xCD);
        write_padded_readback(&path, &src, 512).unwrap();
        let out = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);

        assert_eq!(out.len(), 512);
        assert_eq!(&out[..268], &src[..]);
        assert!(out[268..].iter().all(|&b| b == 0));
    }
}
