//! The water's surface in DLSS Ray Reconstruction's guides
//! (`CLANCY_DLSS_RR_WATER`, on). The title draws water after its G-buffer,
//! so the guides of a pixel of water hold the ground below it, or nothing,
//! and Ray Reconstruction leaves the noise of its reflections.
//!
//! The title's water ray prepass reads the water's surface (normals packed
//! as the G-buffer's, roughness in alpha) and its depth. Right after that
//! dispatch, in the same list, a pass of ours copies both into two textures
//! of ours ([`keep`]): later in the frame the title's memory may hold another
//! texture. The unpack pass (`super::unpack_frame`) then puts the water's
//! surface in the guides where it is in front of what the G-buffer holds.
//!
//! - Each copy takes a turn, written in the two bits of alpha above the
//!   roughness. An upscaling takes the newest turn once ([`take`]), and the
//!   unpack pass leaves water of any other: lists that run in another order
//!   than they were recorded, or a frame with no water, show no water, never
//!   old water.
//! - Only the size of the view Ray Reconstruction last had is kept, and none
//!   of a frame where two views of that size have water.
//! - Not from a list of a compute queue: the guides are read on the graphics
//!   queue.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{
    ACCESS_COMMON, ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS, FIRST_SUBRESOURCE, LAYOUT_COMMON,
    LAYOUT_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS, SYNC_ALL, SYNC_COMPUTE_SHADING, tex_barrier,
};
use crate::host::HostList;
use crate::resource::HostTexture;

/// Our copy of the surface: the normal in rgb, the turn and the roughness
/// in alpha.
pub(crate) const SURFACE: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;
/// Our copy of the depth.
pub(crate) const DEPTH: DXGI_FORMAT = DXGI_FORMAT_R32_FLOAT;
/// Turns the unpack pass tells apart: the two bits of alpha above the six of
/// the roughness.
pub(crate) const TURNS: u32 = 4;
/// Frames after Ray Reconstruction's last view in which water of its size is
/// still kept.
const FRESH_FRAMES: u64 = 2;

/// The title's water ray prepass, without and with screen-space hits.
const PREPASS: [&str; 2] = ["049459e0c78e0d50", "11276d0c8bbe180a"];
/// Its table's entries (root parameter 1, dwords) of the surface and the depth.
pub(crate) const SURFACE_ENTRY: u64 = 72;
pub(crate) const DEPTH_ENTRY: u64 = 24;

/// Whether a stage of this hash is the water ray prepass.
pub(crate) fn is_prepass(hash: &str) -> bool {
    PREPASS.contains(&hash)
}

/// `CLANCY_DLSS_RR_WATER`: on unless an off word.
fn switched_on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether the guides are to have the water: Ray Reconstruction is on and
/// `CLANCY_DLSS_RR_WATER` is not off.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::dlssd::active()
        && *ON.get_or_init(|| {
            let on = switched_on(std::env::var("CLANCY_DLSS_RR_WATER").ok().as_deref());
            tracing::info!(on, "Ray Reconstruction: the water's surface in the guides (CLANCY_DLSS_RR_WATER)");
            on
        })
}

/// The water ray prepass was seen in a title list of a compute queue the
/// host runs on its compute queue: said once, and that view's water stays
/// out of the guides.
pub(crate) fn on_compute_list() {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!(
            "Ray Reconstruction: the water ray prepass runs in a list of the compute queue; its water stays out of \
             the guides (said once)"
        );
    }
}

/// Whether a shader view's description (`crate::descriptor::View::Shader`)
/// names a 2D texture's first level and first plane.
pub(crate) fn first_plane_2d(words: &[u32; 10]) -> bool {
    words[1] == D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32 && words[4] == 0 && words[6] == 0
}

/// The view the last upscaling was for, and which copy left it water.
/// Frames are those of [`crate::queue::presented`], plus one.
#[derive(Debug)]
struct Turns {
    view: Option<([u32; 2], u64)>,
    turn: u32,
    /// The turn and the frame of the water left for the next upscaling.
    left: Option<(u32, u64)>,
    /// A frame in which a second copy came before the first was taken.
    twice: Option<u64>,
}

impl Turns {
    const fn new() -> Turns {
        Turns { view: None, turn: 0, left: None, twice: None }
    }

    /// Whether water of `size` in frame `now` is for a view Ray
    /// Reconstruction has.
    fn wanted(&self, size: [u32; 2], now: u64) -> bool {
        self.view.is_some_and(|(view, frame)| view == size && now.saturating_sub(frame) <= FRESH_FRAMES)
    }

    /// The turn a copy in frame `now` writes; `None` when another copy of
    /// this frame is waiting already (which of the two is the view's is not
    /// known, so neither is shown).
    fn next(&mut self, now: u64) -> Option<u32> {
        if self.left.is_some_and(|(_, frame)| frame == now) {
            self.left = None;
            self.twice = Some(now);
        }
        (self.twice != Some(now)).then(|| {
            self.turn = (self.turn + 1) % TURNS;
            self.turn
        })
    }

    /// An upscaling of a view of `size` in frame `now`: the turn it is to
    /// show and its frame. Shown or not, no later upscaling shows it.
    fn take(&mut self, size: [u32; 2], now: u64) -> Option<(u32, u64)> {
        let same = self.view.replace((size, now)).is_some_and(|(view, _)| view == size);
        self.left.take().filter(|_| same)
    }
}

/// Our two textures, of the view's size, at rest in the common layout.
struct Kept {
    size: [u32; 2],
    surface: ID3D12Resource,
    depth: ID3D12Resource,
}

/// The copy pass: its pipeline and a ring of view slots.
struct KeepPass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
}

// SAFETY: D3D12 device-owned objects are free-threaded.
unsafe impl Send for KeepPass {}
// SAFETY: as above.
unsafe impl Sync for KeepPass {}

struct Water {
    turns: Turns,
    kept: Option<Kept>,
}

// SAFETY: D3D12 resources are free-threaded; reached under `WATER`'s lock.
unsafe impl Send for Water {}

static WATER: Mutex<Water> = Mutex::new(Water { turns: Turns::new(), kept: None });

fn water() -> std::sync::MutexGuard<'static, Water> {
    WATER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Slots of the copy pass' ring: two shader views and two unordered ones
/// each. The ring turns once in this many copies, one a frame at most.
const KEEP_SLOTS: u32 = 16;
const KEEP_VIEWS: u32 = 4;
const KEEP_CONSTANTS: u32 = 4;

const KEEP_HLSL: &str = r#"
cbuffer KeepConfig : register(b0)
{
    uint Width;
    uint Height;
    uint Turn;
    uint _Pad;
};

Texture2D<float4> tSurface : register(t0);
Texture2D<float> tDepth : register(t1);
RWTexture2D<unorm float4> uSurface : register(u0);
RWTexture2D<float> uDepth : register(u1);

[numthreads(8, 8, 1)]
void main(uint3 dtid : SV_DispatchThreadID)
{
    if (dtid.x >= Width || dtid.y >= Height)
    {
        return;
    }
    int3 coord = int3(dtid.xy, 0);
    float4 texel = tSurface.Load(coord);
    uint rough = (uint)round(saturate(texel.a) * 255.0) & 63u;
    uSurface[dtid.xy] = float4(texel.rgb, (float)(((Turn & 3u) << 6) | rough) / 255.0);
    uDepth[dtid.xy] = tDepth.Load(coord);
}
"#;

static KEEP_FAILED: AtomicBool = AtomicBool::new(false);

fn keep_pass(device: &ID3D12Device) -> Result<&'static KeepPass, String> {
    static PASS: OnceLock<Result<KeepPass, String>> = OnceLock::new();
    PASS.get_or_init(|| KeepPass::new(device).map_err(|e| format!("the copy pass could not be made: {e}")))
        .as_ref()
        .map_err(String::clone)
}

impl KeepPass {
    fn new(device: &ID3D12Device) -> windows::core::Result<KeepPass> {
        use windows::core::s;
        let range = |kind, base| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: base,
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 2)];
        let params = [
            crate::host::root_param_constants(0, KEEP_CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 0,
            pStaticSamplers: std::ptr::null(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let code = crate::host::compile(KEEP_HLSL, s!("main"), s!("cs_5_1"))?;
        // SAFETY: descriptions point to live stack slices; the serialized
        // blob's bytes are read before it drops; the root signature lives in
        // `Self`.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?;
            let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: KEEP_SLOTS * KEEP_VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(KeepPass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                pipeline,
            })
        }
    }
}

/// The title's textures, as its prepass binds them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bound {
    pub(crate) surface: usize,
    pub(crate) depth: usize,
}

/// Whether `desc` is one a pass of ours reads by pixel.
fn plain(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && !desc.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
}

/// The format to read a depth texture's depth with.
pub(crate) fn depth_view(desc: &D3D12_RESOURCE_DESC) -> Option<DXGI_FORMAT> {
    let view = match desc.Format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_UNORM,
        _ => return None,
    };
    plain(desc).then_some(view)
}

/// The size of the prepass' surface and depth, and the formats to read them
/// with.
fn readable(surface: &D3D12_RESOURCE_DESC, depth: &D3D12_RESOURCE_DESC) -> Option<([u32; 2], [DXGI_FORMAT; 2])> {
    let known = plain(surface) && matches!(surface.Format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM);
    let same = (surface.Width, surface.Height) == (depth.Width, depth.Height);
    let size = [u32::try_from(surface.Width).ok()?, surface.Height];
    (known && same).then_some((size, [SURFACE, depth_view(depth)?]))
}

/// Says once why a view's water is left out.
fn left_out(why: &str) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!("Ray Reconstruction: a view's water is left out of the guides: {why} (said once)");
    }
}

/// Right after the title's water ray prepass was recorded into `list` with
/// `bound`: records the copy of what it read. Whether it did, and so left
/// the list's root signature, pipeline and heaps its own.
pub(crate) fn keep(list: &HostList, bound: Bound) -> bool {
    record(list, bound).unwrap_or_else(|why| {
        left_out(&why);
        false
    })
}

/// A title texture's host texture, its host copy, and the barriers that make
/// it readable for a compute pass and give it back after, when its layout on
/// `list` is not readable.
fn title_input(list: &HostList, title: usize, name: &str) -> Result<(ID3D12Resource, Arc<HostTexture>), String> {
    let held = crate::resource::held_texture(title).ok_or_else(|| format!("its {name} is released"))?;
    if crate::resource::alias_of(held.get()).is_some() {
        return Err(format!("its {name} is another texture's memory"));
    }
    let copy = crate::resource::host_copy_made(held.get()).ok_or_else(|| format!("its {name} has no host copy"))?;
    let texture = crate::dlss::input_resource(list, held.get()).ok_or_else(|| format!("its {name} has no host texture"))?;
    Ok((texture.clone(), copy))
}

/// The barriers around a read of `copy` on `list` when its layout there is
/// known and not readable by shaders.
fn bracket(list: &HostList, copy: &Arc<HostTexture>) -> Option<[crate::barriers::Texture; 2]> {
    let layout = list.layout_of_now(copy, 0)?;
    (copy.rest().is_none()
        && layout != crate::barriers::LAYOUT_UNDEFINED
        && !crate::barriers::holds(layout, ACCESS_SHADER_RESOURCE))
    .then(|| crate::barriers::around(&copy.texture, FIRST_SUBRESOURCE, layout, ACCESS_SHADER_RESOURCE))
}

fn record(list: &HostList, bound: Bound) -> Result<bool, String> {
    let Some(host) = crate::host::host() else {
        return Err("host device unavailable".to_owned());
    };
    let (surface, surface_copy) = title_input(list, bound.surface, "surface")?;
    let (depth, depth_copy) = title_input(list, bound.depth, "depth")?;
    // SAFETY: live D3D12 resources, both.
    let (surface_desc, depth_desc) = unsafe { (surface.GetDesc(), depth.GetDesc()) };
    let (size, views) = readable(&surface_desc, &depth_desc).ok_or_else(|| {
        format!(
            "its surface is {}x{} format {}, its depth {}x{} format {}",
            surface_desc.Width,
            surface_desc.Height,
            surface_desc.Format.0,
            depth_desc.Width,
            depth_desc.Height,
            depth_desc.Format.0
        )
    })?;
    let now = crate::queue::presented() + 1;
    // Held to the end: a turn is recorded whole before the next.
    let mut water = water();
    if !water.turns.wanted(size, now) {
        return Ok(false);
    }
    if KEEP_FAILED.load(Relaxed) {
        return Ok(false);
    }
    let pass = keep_pass(&host.device).inspect_err(|_| KEEP_FAILED.store(true, Relaxed))?;
    let Some(turn) = water.turns.next(now) else {
        return Err("two views of its size have water in one frame".to_owned());
    };
    if water.kept.as_ref().is_none_or(|kept| kept.size != size) {
        water.kept = None;
        let make = |format| super::guide_texture(&host.device, size, format).ok_or("no texture to keep it in");
        water.kept = Some(Kept { size, surface: make(SURFACE)?, depth: make(DEPTH)? });
        tracing::info!(
            size = format_args!("{}x{}", size[0], size[1]),
            "Ray Reconstruction: the water's surface joins the guides"
        );
    }
    let Some(kept) = &water.kept else {
        return Err("no texture to keep it in".to_owned());
    };

    let slot = pass.next.fetch_add(1, Relaxed) % KEEP_SLOTS;
    let base = slot * KEEP_VIEWS;
    let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((base + i) * pass.step) as usize };
    let srv = |format| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
    };
    let uav = |format| D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
    };
    let (inputs_to, inputs_back): (Vec<_>, Vec<_>) =
        [&surface_copy, &depth_copy].into_iter().filter_map(|copy| bracket(list, copy)).map(|[to, back]| (to, back)).unzip();
    let ours = [&kept.surface, &kept.depth];
    let to_uav = ours.map(|t| {
        tex_barrier(t, [SYNC_ALL, SYNC_COMPUTE_SHADING], [ACCESS_COMMON, ACCESS_UNORDERED_ACCESS], [LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS])
    });
    let to_common = ours.map(|t| {
        tex_barrier(t, [SYNC_COMPUTE_SHADING, SYNC_ALL], [ACCESS_UNORDERED_ACCESS, ACCESS_COMMON], [LAYOUT_UNORDERED_ACCESS, LAYOUT_COMMON])
    });
    let constants = [size[0], size[1], turn, 0];

    crate::cardzones::own(list, "layer: water for DLSS-RR");
    let cmd = &list.list;
    // SAFETY: an open host list; views of live resources into a slot of our
    // ring that no list on the card names any more (one copy a frame at
    // most); the textures are kept alive by `list`; the barriers match the
    // layouts before and after the dispatch.
    unsafe {
        host.device.CreateShaderResourceView(&surface, Some(&srv(views[0])), cpu(0));
        host.device.CreateShaderResourceView(&depth, Some(&srv(views[1])), cpu(1));
        host.device.CreateUnorderedAccessView(&kept.surface, None::<&ID3D12Resource>, Some(&uav(SURFACE)), cpu(2));
        host.device.CreateUnorderedAccessView(&kept.depth, None::<&ID3D12Resource>, Some(&uav(DEPTH)), cpu(3));
        if !inputs_to.is_empty() {
            crate::barriers::record_textures(cmd, &inputs_to);
        }
        crate::barriers::record_textures(cmd, &to_uav);
        cmd.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        cmd.SetComputeRootSignature(&pass.root);
        cmd.SetPipelineState(&pass.pipeline);
        cmd.SetComputeRoot32BitConstants(0, KEEP_CONSTANTS, constants.as_ptr().cast(), 0);
        cmd.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(base * pass.step) });
        cmd.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        crate::barriers::record_textures(cmd, &to_common);
        if !inputs_back.is_empty() {
            crate::barriers::record_textures(cmd, &inputs_back);
        }
    }
    list.hold(Box::new((surface_copy, depth_copy)));
    list.keep(&surface);
    list.keep(&depth);
    list.keep(&kept.surface);
    list.keep(&kept.depth);
    list.keep(&pass.views);
    water.turns.left = Some((turn, now));
    Ok(true)
}

/// The water an upscaling takes for the unpack pass, with the scene depth it
/// stands in.
pub(crate) struct Guide {
    pub(crate) surface: ID3D12Resource,
    pub(crate) depth: ID3D12Resource,
    pub(crate) turn: u32,
    pub(crate) scene_depth: ID3D12Resource,
    pub(crate) scene_view: DXGI_FORMAT,
    /// The scene depth's host copy, for its layout on the list.
    pub(crate) scene_copy: Arc<HostTexture>,
}

/// The newest water of a view of `render`, for the upscaling that asks.
/// Asked by every upscaling Ray Reconstruction is wanted for, before it can
/// fail: water one leaves is not the next one's. `None` leaves the guides
/// as the G-buffer has them: no water this frame, a depth that is not
/// inverted (the pass takes the larger depth for the nearer) or not
/// readable.
pub(crate) fn take(
    render: [u32; 2],
    depth_inverted: bool,
    title_depth: crate::object::This,
    scene_depth: &ID3D12Resource,
) -> Option<Guide> {
    let now = crate::queue::presented() + 1;
    let (turn, frame, surface, depth) = {
        let mut water = water();
        let (turn, frame) = water.turns.take(render, now)?;
        let kept = water.kept.as_ref().filter(|kept| kept.size == render)?;
        (turn, frame, kept.surface.clone(), kept.depth.clone())
    };
    // The title may have presented once between the prepass and the
    // upscaling it is for.
    if !wanted() || !depth_inverted || frame + 1 < now {
        return None;
    }
    let scene_copy = crate::resource::host_copy_made(title_depth)?;
    // SAFETY: a live D3D12 resource.
    let desc = unsafe { scene_depth.GetDesc() };
    let scene_view = depth_view(&desc).filter(|_| desc.Width >= u64::from(render[0]) && desc.Height >= render[1])?;
    Some(Guide { surface, depth, turn, scene_depth: scene_depth.clone(), scene_view, scene_copy })
}

/// The barriers around the unpack pass' read of `guide`: ours from the
/// common layout and back, the scene depth's when its layout on `list` is
/// not readable.
pub(crate) fn read_barriers(list: &HostList, guide: &Guide) -> (Vec<crate::barriers::Texture>, Vec<crate::barriers::Texture>) {
    let mut to = Vec::with_capacity(3);
    let mut back = Vec::with_capacity(3);
    for t in [&guide.surface, &guide.depth] {
        to.push(tex_barrier(
            t,
            [SYNC_ALL, SYNC_COMPUTE_SHADING],
            [ACCESS_COMMON, ACCESS_SHADER_RESOURCE],
            [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE],
        ));
        back.push(tex_barrier(
            t,
            [SYNC_COMPUTE_SHADING, SYNC_ALL],
            [ACCESS_SHADER_RESOURCE, ACCESS_COMMON],
            [LAYOUT_SHADER_RESOURCE, LAYOUT_COMMON],
        ));
    }
    if let Some([t, b]) = bracket(list, &guide.scene_copy) {
        to.push(t);
        back.push(b);
    }
    (to, back)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(format: i32, size: [u32; 2]) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        }
    }

    const VIEW: [u32; 2] = [1712, 960];

    /// A copy in frame `now` that is recorded.
    fn copy(turns: &mut Turns, now: u64) -> Option<u32> {
        let turn = turns.wanted(VIEW, now).then(|| turns.next(now)).flatten()?;
        turns.left = Some((turn, now));
        Some(turn)
    }

    #[test]
    fn each_upscaling_takes_the_water_of_its_own_frame_once() {
        let mut turns = Turns::new();
        // Nothing is kept before Ray Reconstruction had a view, nor of another size.
        assert_eq!(copy(&mut turns, 1), None);
        assert_eq!(turns.take(VIEW, 1), None);
        assert!(turns.wanted(VIEW, 2) && !turns.wanted([856, 480], 2) && !turns.wanted(VIEW, 60));
        let mut last = 0;
        for now in 2..12 {
            let turn = copy(&mut turns, now).unwrap();
            assert_ne!(turn, last);
            assert!(turn < TURNS);
            last = turn;
            assert_eq!(turns.take(VIEW, now + now % 2), Some((turn, now)));
            assert_eq!(turns.take(VIEW, now + 1), None, "taken once, and none of a frame without water");
        }
    }

    #[test]
    fn water_of_a_skipped_frame_or_of_two_views_is_dropped() {
        let mut turns = Turns::new();
        turns.take(VIEW, 1);
        copy(&mut turns, 2).unwrap();
        assert!(turns.take(VIEW, 2).is_some());
        assert_eq!(turns.take(VIEW, 3), None);
        // A newer one replaces it.
        copy(&mut turns, 4).unwrap();
        let newer = copy(&mut turns, 5).unwrap();
        assert_eq!(turns.take(VIEW, 5), Some((newer, 5)));
        // Two in one frame: neither is shown, nor a third.
        copy(&mut turns, 6).unwrap();
        assert_eq!((copy(&mut turns, 6), copy(&mut turns, 6)), (None, None));
        assert_eq!(turns.take(VIEW, 6), None);
        // Another size of view takes none of this one's.
        copy(&mut turns, 7).unwrap();
        assert_eq!(turns.take([856, 480], 7), None);
        assert_eq!(copy(&mut turns, 8), None);
        turns.take(VIEW, 8);
        assert!(copy(&mut turns, 9).is_some());
    }

    #[test]
    fn water_is_read_only_in_shapes_the_pass_knows() {
        let size = [1712, 960];
        assert_eq!(readable(&desc(28, size), &desc(39, size)), Some((size, [SURFACE, DXGI_FORMAT_R32_FLOAT])));
        assert_eq!(readable(&desc(27, size), &desc(19, size)), Some((size, [SURFACE, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS])));
        assert_eq!(readable(&desc(28, size), &desc(39, [856, 480])), None);
        assert_eq!(readable(&desc(10, size), &desc(39, size)), None);
        for bad in [
            D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..desc(39, size) },
            D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..desc(39, size) },
            D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, ..desc(39, size) },
        ] {
            assert_eq!(readable(&desc(28, size), &bad), None);
        }
    }

    #[test]
    fn only_depth_formats_a_shader_reads_by_their_depth_are_taken() {
        // D32, D16 and D32S8 themselves (no shader view of them), R16_FLOAT, whose bits are no
        // R16_UNORM, and a colour.
        for format in [40, 55, 20, 54, 28] {
            assert_eq!(depth_view(&desc(format, [64, 64])), None, "format {format}");
        }
        assert_eq!(depth_view(&desc(53, [64, 64])), Some(DXGI_FORMAT_R16_UNORM));
        assert_eq!(depth_view(&desc(39, [64, 64])), Some(DXGI_FORMAT_R32_FLOAT));
        assert_eq!(depth_view(&desc(19, [64, 64])), Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS));
    }

    #[test]
    fn the_switch_is_on_unless_an_off_word() {
        for on in [None, Some(""), Some("1"), Some("on")] {
            assert!(switched_on(on), "{on:?}");
        }
        for off in ["0", " off ", "FALSE", "no"] {
            assert!(!switched_on(Some(off)), "{off:?}");
        }
    }

    #[test]
    fn the_prepass_is_known_by_its_two_programs_and_a_view_by_its_first_plane() {
        assert!(is_prepass("049459e0c78e0d50") && is_prepass("11276d0c8bbe180a") && !is_prepass("63381c3250b287fa"));
        let mut words = [0u32; 10];
        words[1] = D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32;
        assert!(first_plane_2d(&words));
        for at in [4, 6] {
            let mut other = words;
            other[at] = 1;
            assert!(!first_plane_2d(&other), "{at}");
        }
        words[1] = D3D12_SRV_DIMENSION_TEXTURE2DARRAY.0 as u32;
        assert!(!first_plane_2d(&words));
    }

    #[test]
    fn the_copy_pass_compiles() {
        let code = crate::host::compile(KEEP_HLSL, windows::core::s!("main"), windows::core::s!("cs_5_1"))
            .expect("the water copy pass must compile under FXC cs_5_1");
        assert!(!code.is_empty());
    }
}
