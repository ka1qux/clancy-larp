//! AMD FSR Ray Regeneration on the picture FSR upscales, before it does
//! (`CLANCY_FSR_RAY_REGEN=1`, or the `F10` row `fsr_ray_regen`; off by default, experimental).
//!
//! Ray Regeneration is AMD's machine-learning denoiser for ray-traced light
//! (`ffx_denoiser.h` of the FidelityFX SDK 2.4.0, version 1.2.1), in
//! `amd_fidelityfx_denoiser_dx12.dll` beside FSR's loader, which loads it as
//! it loads the upscaler ([`crate::ffx`]). AMD's library runs it on RX 9000
//! cards (RDNA 4) only: on another card its context is refused, and the row
//! is dimmed with that reason on AMD cards and left out on the others.
//!
//! It denoises signals before they are lit together, each with its own
//! description (diffuse, specular, ...). The title lights its picture
//! itself, so the layer gives it the one picture it has, the colour the
//! title hands its upscaler, as a direct diffuse signal, with the guides the
//! Ray Reconstruction path takes from the title too ([`crate::gbuffer`]): the
//! G-buffer's albedo (diffuse and specular albedo together: the picture is
//! lit by both), its normals and roughness, the depth as view distance, the
//! motion vectors with the change of that distance, and the camera. The
//! picture it gives back goes to FSR in place of the title's colour; the
//! title's own texture is not written. Wherever an input is missing in a
//! frame (no G-buffer pass, no camera), FSR gets the title's colour as it
//! would without this.
//!
//! A prepass of the layer's own ([`Prep`]) puts the inputs into the forms
//! the library asks for: signed linear depth, motion in UV with the depth
//! change, octahedral normals with roughness, linear albedo.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::barriers::{
    ACCESS_COMMON, ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS, LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS, SYNC_ALL,
};
use crate::ffx::{self, Header};
use crate::host::HostList;

/// AMD's library, beside FSR's loader.
pub const LIBRARY: &str = "amd_fidelityfx_denoiser_dx12.dll";

/// `FFX_DENOISER_VERSION` of the header the descriptions below follow (1.2.1).
const VERSION: u32 = (1 << 22) | (2 << 12) | 1;
/// `FFX_DENOISER_SIGNAL_DIRECT_DIFFUSE`.
const SIGNAL_DIRECT_DIFFUSE: u32 = 1 << 1;
/// `FFX_DENOISER_DISPATCH_RESET`, `FFX_DENOISER_DISPATCH_NON_ENCODED_ALBEDO`.
const DISPATCH_RESET: u32 = 1 << 0;
const DISPATCH_NON_ENCODED_ALBEDO: u32 = 1 << 1;
/// `FFX_API_RESOURCE_STATE_COMMON`: every texture of the layer's is handed
/// to the library in the common layout, and left in it.
const STATE_COMMON: u32 = 1 << 0;

/// `ffxCreateContextDescDenoiser`.
#[repr(C)]
struct CreateDenoiser {
    header: Header,
    version: u32,
    max_render: [u32; 2],
    signal_flags: u32,
    checkerboard_flags: u32,
    flags: u32,
}

/// `ffxDispatchDescDenoiser`. Matrices row-major with row vectors (`v' = vM`).
#[repr(C)]
struct DispatchDenoiser {
    header: Header,
    command_list: *mut c_void,
    linear_depth: ffx::Resource,
    motion_vectors: ffx::Resource,
    normals: ffx::Resource,
    specular_albedo: ffx::Resource,
    diffuse_albedo: ffx::Resource,
    motion_vector_scale: [f32; 3],
    jitter: [f32; 2],
    camera_delta: [f32; 3],
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    depth_bounds: [f32; 2],
    render: [u32; 2],
    frame_index: u32,
    flags: u32,
}

/// `FfxApiDenoiserSignal`.
#[repr(C)]
struct Signal {
    input: ffx::Resource,
    output: ffx::Resource,
    checkerboard_origin: u32,
}

/// `ffxDispatchDescDenoiserDirectDiffuse`.
#[repr(C)]
struct DispatchSignal {
    header: Header,
    signal: Signal,
}

const _: () = {
    assert!(std::mem::size_of::<CreateDenoiser>() == 40);
    assert!(std::mem::offset_of!(DispatchDenoiser, command_list) == 16);
    assert!(std::mem::offset_of!(DispatchDenoiser, linear_depth) == 24);
    assert!(std::mem::offset_of!(DispatchDenoiser, diffuse_albedo) == 216);
    assert!(std::mem::offset_of!(DispatchDenoiser, motion_vector_scale) == 264);
    assert!(std::mem::offset_of!(DispatchDenoiser, jitter) == 276);
    assert!(std::mem::offset_of!(DispatchDenoiser, camera_delta) == 284);
    assert!(std::mem::offset_of!(DispatchDenoiser, view) == 296);
    assert!(std::mem::offset_of!(DispatchDenoiser, projection) == 360);
    assert!(std::mem::offset_of!(DispatchDenoiser, depth_bounds) == 424);
    assert!(std::mem::offset_of!(DispatchDenoiser, render) == 432);
    assert!(std::mem::offset_of!(DispatchDenoiser, frame_index) == 440);
    assert!(std::mem::size_of::<DispatchDenoiser>() == 448);
    assert!(std::mem::offset_of!(Signal, checkerboard_origin) == 96);
    assert!(std::mem::size_of::<DispatchSignal>() == 120);
};

// --- Asked for, and why it does nothing -------------------------------------

const WANT_UNSET: u8 = 0;
const WANT_OFF: u8 = 1;
const WANT_ON: u8 = 2;

/// The settings' row (`WANT_UNSET`: `CLANCY_FSR_RAY_REGEN` decides).
static WANTED: AtomicU8 = AtomicU8::new(WANT_UNSET);

fn env_requested() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let on = clancy_core::switch::on("CLANCY_FSR_RAY_REGEN");
        if on {
            tracing::info!("CLANCY_FSR_RAY_REGEN=1: AMD FSR Ray Regeneration asked for (experimental; RX 9000 under FSR)");
        }
        on
    })
}

/// Whether the player asked for it (the row, else the variable).
pub fn requested() -> bool {
    match WANTED.load(Relaxed) {
        WANT_ON => true,
        WANT_OFF => false,
        _ => env_requested(),
    }
}

/// The settings' row, live: off drops the context once the lists that use it are done.
pub fn set(on: bool) {
    WANTED.store(if on { WANT_ON } else { WANT_OFF }, Relaxed);
    if !on {
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        session.denoiser = None;
        session.textures = None;
        session.history = false;
        session.camera = None;
    }
}

/// Whether the host card is AMD's, by its own vendor id (`None` before the device is made).
fn amd_host() -> Option<bool> {
    static AMD: OnceLock<bool> = OnceLock::new();
    if let Some(&amd) = AMD.get() {
        return Some(amd);
    }
    let host = crate::host::host_if_initialized()?;
    Some(*AMD.get_or_init(|| host.is_amd()))
}

/// Whether the row is shown at all: on an AMD card only (never on NVIDIA's or Intel's, nor
/// before the device is made).
pub fn offered() -> bool {
    amd_host() == Some(true)
}

/// Whether the G-buffer's passes are followed for it this run: asked for, on an RX 9000 card.
pub(crate) fn tracking() -> bool {
    requested() && crate::amdgen::host() == Some(crate::amdgen::AmdGen::Rdna4) && offered()
}

/// Why it does nothing as things stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unused {
    /// Not an RX 9000 card (RDNA 4): AMD's library refuses the others.
    Card,
    /// FSR does not upscale (the title's own, or DittoSR).
    Upscaler,
    /// AMD's library is not beside FSR's loader.
    Library,
    /// AMD's library refused its context on this card.
    Refused,
}

impl Unused {
    /// The message key the menu says it with.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Unused::Card => "status.fsr_ray_regen_card",
            Unused::Upscaler => "status.fsr_ray_regen_upscaler",
            Unused::Library => "status.fsr_ray_regen_library",
            Unused::Refused => "status.fsr_ray_regen_refused",
        }
    }
}

/// [`unused`] from its parts: an RX 9000 card (`rdna4`), FSR the upscaler (`fsr`), AMD's library
/// beside the loader (`library`), its context refused this run (`refused`). The card goes first:
/// on another card nothing else matters.
pub(crate) fn unused_why(rdna4: bool, fsr: bool, library: bool, refused: bool) -> Option<Unused> {
    if !rdna4 {
        Some(Unused::Card)
    } else if !fsr {
        Some(Unused::Upscaler)
    } else if !library {
        Some(Unused::Library)
    } else if refused {
        Some(Unused::Refused)
    } else {
        None
    }
}

/// Whether AMD's library is beside FSR's loader (looked for once).
fn library_present() -> bool {
    static THERE: OnceLock<bool> = OnceLock::new();
    *THERE.get_or_init(|| ffx::beside_loader(LIBRARY).is_some_and(|p| p.is_file()))
}

/// Why the row does nothing on this PC as things stand, `None` when it does what it says.
pub(crate) fn unused() -> Option<Unused> {
    let rdna4 = crate::amdgen::host() == Some(crate::amdgen::AmdGen::Rdna4);
    let fsr = crate::dlss::upscaler() == crate::dlss::FSR;
    unused_why(rdna4, fsr, rdna4 && library_present(), REFUSED.get().is_some())
}

/// Whether the row is dimmed: it does nothing as things stand.
pub fn dimmed() -> bool {
    unused().is_some()
}

/// For the settings menu: why the row does nothing, or that the picture is left as it was in the
/// last frames for want of an input; empty with nothing to say.
pub fn status() -> String {
    match unused() {
        Some(why) => clancy_core::i18n::text(why.key()).to_owned(),
        None if requested() && SKIPPED_LAST.load(Relaxed) => {
            clancy_core::i18n::text("status.fsr_ray_regen_waiting").to_owned()
        }
        None => String::new(),
    }
}

/// The reason AMD's library gave for refusing the context, kept for the run.
static REFUSED: OnceLock<String> = OnceLock::new();
/// Frames denoised, and frames given to FSR as they were for want of an input.
static DENOISED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
/// Whether the last frame was left as it was.
static SKIPPED_LAST: AtomicBool = AtomicBool::new(false);

/// Frames denoised this run.
pub fn denoised_count() -> u64 {
    DENOISED.load(Relaxed)
}

/// A frame left as it was, for `why` (said once per reason).
fn skip(why: &'static str) {
    SKIPPED.fetch_add(1, Relaxed);
    SKIPPED_LAST.store(true, Relaxed);
    static SAID: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.contains(&why) {
        said.push(why);
        tracing::info!(why, "FSR Ray Regeneration: a frame given to FSR as the title made it (said once per reason)");
    }
}

// --- Pure parts ----------------------------------------------------------------

/// The camera's world position from a world-to-view matrix in row-vector form
/// (`p_view = p_world * V`): the point `c` with `c * R + t = 0`, `R` the rotation rows and `t`
/// the last row, so `c = -t * R^T`.
pub(crate) fn camera_position(view: &[[f32; 4]; 4]) -> [f32; 3] {
    let t = view[3];
    std::array::from_fn(|j| -(t[0] * view[j][0] + t[1] * view[j][1] + t[2] * view[j][2]))
}

/// The four numbers of a view-to-clip matrix (row vectors) that bring a depth buffer's value `d`
/// back to the signed view-space depth `z`: `clip.z = z*P22 + P32`, `clip.w = z*P23 + P33`, so
/// `z = (P32 - d*P33) / (d*P23 - P22)`. As the prepass's `DepthCoef`: `[P32, P33, P23, P22]`.
pub(crate) fn depth_coefficients(projection: &[[f32; 4]; 4]) -> [f32; 4] {
    [projection[3][2], projection[3][3], projection[2][3], projection[2][2]]
}

/// [`depth_coefficients`]' depth for `d` as the prepass works it out (an infinite far plane's
/// value gives the largest depth on the side the view looks to). The prepass's HLSL is the one
/// that runs; this mirrors it for the tests.
#[cfg(test)]
fn linear_depth(coef: [f32; 4], d: f32) -> f32 {
    const FAR: f32 = 3.0e38;
    let den = d * coef[2] - coef[3];
    let z = (coef[0] - d * coef[1]) / den;
    if den.abs() < 1e-20 || !z.is_finite() {
        let mid = (coef[0] - 0.5 * coef[1]) / (0.5 * coef[2] - coef[3]);
        return if mid < 0.0 { -FAR } else { FAR };
    }
    z.clamp(-FAR, FAR)
}

/// The absolute view distances the library denoises within (`linearDepthBounds`): from 0 to just
/// short of the far plane, where the title's camera has one; the sky beyond is passed through.
pub(crate) fn depth_bounds(planes: [f32; 2]) -> [f32; 2] {
    let far = planes[0].abs().max(planes[1].abs());
    if far.is_finite() && far > 0.0 && far < 1.0e7 { [0.0, far * 0.999] } else { [0.0, 1.0e6] }
}

/// What brings a motion vector of the title's (FSR's convention: times `vectors_scale` it is in
/// pixels of the vectors' own size, towards the previous frame) to the library's UV.
pub(crate) fn vectors_to_uv(vectors_scale: [f32; 2], extent: [u32; 2]) -> [f32; 2] {
    std::array::from_fn(|i| {
        let scale = if vectors_scale[i] == 0.0 || !vectors_scale[i].is_finite() { 1.0 } else { vectors_scale[i] };
        scale / extent[i].max(1) as f32
    })
}

/// The view a depth texture of `format` is read through.
pub(crate) fn srv_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_D16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32G32B32A32_TYPELESS => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        f => f,
    }
}

// --- The prepass -----------------------------------------------------------------

const PREP_HLSL: &str = r#"
cbuffer Prep : register(b0)
{
    uint Width;
    uint Height;
    uint MvWidth;
    uint MvHeight;
    float2 MvToUv;
    uint HavePrev;
    uint Pad;
    float4 DepthCoef; // P32, P33, P23, P22 of the view-to-clip matrix (row vectors)
};

Texture2D<float> tDepth : register(t0);
Texture2D<float4> tVectors : register(t1);
Texture2D<float4> tNormals : register(t2);   // world normal, roughness in w
Texture2D<float4> tDiffuse : register(t3);   // linear diffuse albedo
Texture2D<float4> tSpecular : register(t4);  // linear specular albedo
Texture2D<float> tPrevDepth : register(t5);  // the previous frame's linear depth

RWTexture2D<float> uDepth : register(u0);
RWTexture2D<float4> uMotion : register(u1);
RWTexture2D<float4> uNormals : register(u2);
RWTexture2D<float4> uAlbedo : register(u3);

static const float FAR = 3.0e38;
static const float DELTA_MOST = 60000.0;

float linear_depth(float d)
{
    float den = d * DepthCoef.z - DepthCoef.w;
    float z = (DepthCoef.x - d * DepthCoef.y) / den;
    if (abs(den) < 1e-20 || isnan(z) || isinf(z))
    {
        float mid = (DepthCoef.x - 0.5 * DepthCoef.y) / (0.5 * DepthCoef.z - DepthCoef.w);
        return mid < 0.0 ? -FAR : FAR;
    }
    return clamp(z, -FAR, FAR);
}

float2 octahedron(float3 n)
{
    n.xy /= abs(n.x) + abs(n.y) + abs(n.z);
    float2 k = float2(n.x >= 0.0 ? 1.0 : -1.0, n.y >= 0.0 ? 1.0 : -1.0);
    if (n.z < 0.0)
    {
        n.xy = (1.0 - abs(n.yx)) * k;
    }
    return n.xy * 0.5 + 0.5;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= Width || id.y >= Height)
    {
        return;
    }
    int3 c = int3(id.xy, 0);
    float z = linear_depth(tDepth.Load(c));
    uDepth[id.xy] = z;

    uint2 mc = min((id.xy * uint2(MvWidth, MvHeight)) / uint2(Width, Height), uint2(MvWidth - 1, MvHeight - 1));
    float2 mv = tVectors.Load(int3(mc, 0)).xy * MvToUv;
    if (any(isnan(mv)) || any(isinf(mv)))
    {
        mv = float2(0.0, 0.0);
    }
    float delta = 0.0;
    if (HavePrev != 0)
    {
        float2 uv = (float2(id.xy) + 0.5) / float2(Width, Height) + mv;
        if (all(uv >= 0.0) && all(uv < 1.0))
        {
            uint2 pc = min(uint2(uv * float2(Width, Height)), uint2(Width - 1, Height - 1));
            delta = clamp(tPrevDepth.Load(int3(pc, 0)) - z, -DELTA_MOST, DELTA_MOST);
        }
    }
    uMotion[id.xy] = float4(mv, delta, 0.0);

    float4 n = tNormals.Load(c);
    float3 nn = dot(n.xyz, n.xyz) > 1e-8 ? normalize(n.xyz) : float3(0.0, 0.0, 1.0);
    uNormals[id.xy] = float4(octahedron(nn), saturate(n.w), 0.0);

    float3 albedo = saturate(tDiffuse.Load(c).rgb + tSpecular.Load(c).rgb);
    uAlbedo[id.xy] = float4(albedo, 1.0);
}
"#;

/// The prepass's constants (`cbuffer Prep`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PrepConstants {
    pub width: u32,
    pub height: u32,
    pub mv_width: u32,
    pub mv_height: u32,
    pub mv_to_uv: [f32; 2],
    pub have_prev: u32,
    pub pad: u32,
    pub depth_coef: [f32; 4],
}

const PREP_DWORDS: u32 = (std::mem::size_of::<PrepConstants>() / 4) as u32;
const PREP_SRVS: u32 = 6;
const PREP_UAVS: u32 = 4;
const PREP_PER_SLOT: u32 = PREP_SRVS + PREP_UAVS;
/// Ring slots of the prepass's views: more than the frames in flight.
const PREP_SLOTS: u32 = 16;
const PREP_GROUP: u32 = 8;

/// The prepass's root signature, pipeline and its own views.
pub(crate) struct Prep {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}

// SAFETY: D3D12 device objects are free-threaded.
unsafe impl Send for Prep {}
// SAFETY: as above.
unsafe impl Sync for Prep {}

impl Prep {
    pub(crate) fn new(device: &ID3D12Device) -> windows::core::Result<Prep> {
        use windows::core::s;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let ranges = [
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: PREP_SRVS,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            },
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: PREP_UAVS,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: PREP_SRVS,
            },
        ];
        let params = [
            crate::host::root_param_constants(0, PREP_DWORDS),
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
        let code = crate::host::compile(PREP_HLSL, s!("main"), s!("cs_5_1"))?;
        // SAFETY: the descriptions point at live locals; the blob's bytes are read before it is
        // dropped; the root signature lives in `Prep`.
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
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: PREP_SLOTS * PREP_PER_SLOT,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Prep {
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

    /// Records the prepass into `cmd`: `srvs` the depth, the motion vectors, the unpacked
    /// normals, diffuse and specular albedo and the previous linear depth, each readable by
    /// compute; `uavs` the linear depth, motion, normals and albedo it writes, each in a layout
    /// that takes unordered access. No barrier: the caller's.
    pub(crate) fn record(
        &self,
        device: &ID3D12Device,
        cmd: &ID3D12GraphicsCommandList,
        srvs: [&ID3D12Resource; 6],
        uavs: [&ID3D12Resource; 4],
        constants: &PrepConstants,
    ) {
        let slot = self.next.fetch_add(1, Relaxed) % PREP_SLOTS;
        let base = slot * PREP_PER_SLOT;
        let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.cpu + ((base + i) * self.step) as usize };
        // SAFETY: live resources and a heap of ours; each slot is written only when its turn of
        // the ring comes back, by then the list that read it is done (more slots than frames in
        // flight).
        unsafe {
            for (i, texture) in srvs.iter().enumerate() {
                let format = srv_format(texture.GetDesc().Format);
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
                    },
                };
                device.CreateShaderResourceView(*texture, Some(&view), cpu(i as u32));
            }
            for (i, texture) in uavs.iter().enumerate() {
                let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: texture.GetDesc().Format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
                };
                device.CreateUnorderedAccessView(*texture, None::<&ID3D12Resource>, Some(&view), cpu(PREP_SRVS + i as u32));
            }
            cmd.SetDescriptorHeaps(&[Some(self.views.clone())]);
            cmd.SetComputeRootSignature(&self.root);
            cmd.SetPipelineState(&self.pipeline);
            cmd.SetComputeRoot32BitConstants(0, PREP_DWORDS, (constants as *const PrepConstants).cast(), 0);
            cmd.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.gpu + u64::from(base * self.step) });
            cmd.Dispatch(constants.width.div_ceil(PREP_GROUP), constants.height.div_ceil(PREP_GROUP), 1);
        }
    }
}

fn prep(device: &ID3D12Device) -> Option<&'static Prep> {
    static PREP: OnceLock<Option<Prep>> = OnceLock::new();
    PREP.get_or_init(|| match Prep::new(device) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(error = %e, "FSR Ray Regeneration: the prepass could not be made; off for the run");
            None
        }
    })
    .as_ref()
}

// --- The library's context and the textures ----------------------------------------

/// A context of AMD's library; destroyed when the last list that used it is done.
struct Denoiser {
    api: &'static ffx::Api,
    context: Mutex<ffx::Context>,
    max: [u32; 2],
}

// SAFETY: the context is used under its lock only.
unsafe impl Send for Denoiser {}
// SAFETY: as above.
unsafe impl Sync for Denoiser {}

impl Drop for Denoiser {
    fn drop(&mut self) {
        let ctx = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        if !ctx.is_null() {
            // SAFETY: a context the library made; no list that uses it is still running.
            unsafe { (self.api.destroy)(ctx, std::ptr::null()) };
        }
    }
}

impl Denoiser {
    fn make(api: &'static ffx::Api, max: [u32; 2]) -> Result<Denoiser, String> {
        let mut backend = ffx::backend().ok_or("no host device")?;
        let mut desc = CreateDenoiser {
            header: Header::new(ffx::CREATE_DENOISER),
            version: VERSION,
            max_render: max,
            signal_flags: SIGNAL_DIRECT_DIFFUSE,
            checkerboard_flags: 0,
            flags: 0,
        };
        desc.header.next = &mut backend.header;
        let mut context: ffx::Context = std::ptr::null_mut();
        // SAFETY: the library's create with a chain of live descriptions.
        let code = unsafe { (api.create)(&mut context, &mut desc.header, std::ptr::null()) };
        if code != ffx::OK || context.is_null() {
            return Err(format!("AMD's library refused the context (code {code})"));
        }
        Ok(Denoiser { api, context: Mutex::new(context), max })
    }
}

/// The layer's textures at one render size.
#[derive(Clone)]
struct Textures {
    size: [u32; 2],
    /// Linear depth, this frame's and the last one's, in turn.
    depth: [ID3D12Resource; 2],
    motion: ID3D12Resource,
    normals: ID3D12Resource,
    albedo: ID3D12Resource,
    /// The denoised picture FSR upscales.
    output: ID3D12Resource,
}

fn texture(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        Alignment: 0,
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a 2D texture of ours in the common state.
    let result = unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
    };
    match (result, made) {
        (Ok(()), Some(t)) => {
            crate::hostmem::committed(crate::hostmem::Pool::RayTracing, &heap, &t);
            Some(t)
        }
        (e, _) => {
            tracing::warn!(error = ?e, size = format_args!("{}x{}", size[0], size[1]), "FSR Ray Regeneration: a texture could not be made");
            None
        }
    }
}

impl Textures {
    fn make(device: &ID3D12Device, size: [u32; 2]) -> Option<Textures> {
        Some(Textures {
            size,
            depth: [texture(device, size, DXGI_FORMAT_R32_FLOAT)?, texture(device, size, DXGI_FORMAT_R32_FLOAT)?],
            motion: texture(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            normals: texture(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            albedo: texture(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            output: texture(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
        })
    }
}

/// What lasts from frame to frame.
struct Session {
    denoiser: Option<Arc<Denoiser>>,
    textures: Option<Textures>,
    /// Which of the two depth textures this frame writes.
    turn: usize,
    /// Whether the other one holds the last frame's depth.
    history: bool,
    frame_index: u32,
    /// The camera's world position in the last frame denoised.
    camera: Option<[f32; 3]>,
}

static SESSION: Mutex<Session> =
    Mutex::new(Session { denoiser: None, textures: None, turn: 0, history: false, frame_index: 0, camera: None });

/// One upscaler dispatch's inputs, all on its list, readable by compute where they stand.
pub(crate) struct Inputs<'a> {
    pub color: &'a ID3D12Resource,
    /// The state the colour is described in to AMD's library (as FSR's dispatch states it).
    pub color_state: u32,
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    pub targets: Option<crate::gbuffer::FrameTargets>,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    pub vectors_at_output: bool,
    pub jitter: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub depth_inverted: bool,
    pub reset: bool,
}

/// Enhanced barrier on subresource 0 of `texture`.
fn barrier(texture: &ID3D12Resource, sync: [u32; 2], access: [u32; 2], layout: [u32; 2]) -> crate::barriers::Texture {
    let [mut b, _] = crate::barriers::around(texture, [0; 6], layout[0], ACCESS_SHADER_RESOURCE);
    b.sync = sync;
    b.access = access;
    b.layout = layout;
    b
}

/// `D3D12_BARRIER_SYNC_COMPUTE_SHADING`, `D3D12_BARRIER_LAYOUT_SHADER_RESOURCE`.
const SYNC_COMPUTE: u32 = 0x80;
const LAYOUT_SHADER_RESOURCE: u32 = 6;

/// Runs the prepass and AMD's library on `list` where FSR's dispatch stands, with FSR's inputs:
/// the denoised picture, left in the common layout, for FSR to upscale in place of the colour;
/// `None` where it did not run this frame (the colour goes to FSR as it is).
pub(crate) fn run(list: &HostList, state: &mut crate::draw::State, i: &Inputs<'_>) -> Option<ID3D12Resource> {
    if !requested() || unused().is_some() {
        return None;
    }
    let _zone = clancy_tracy::zone!("upscaler: FSR Ray Regeneration");
    let Some(targets) = i.targets else {
        skip("no G-buffer pass of the render size this frame");
        return None;
    };
    let aspect = i.render[0] as f32 / i.render[1].max(1) as f32;
    let Some((view, projection, basis)) = crate::dlssfg::current_camera_for_rr(i.planes, i.fov, i.depth_inverted)
        .or_else(|| crate::gbuffer::fallback_camera_for_rr(i.planes, i.fov, aspect, i.depth_inverted))
    else {
        skip("no camera this frame");
        return None;
    };
    let (Some(api), Some(host)) = (ffx::api(ffx::Library::Amd), crate::host::host()) else {
        skip("AMD's runtime not loaded");
        return None;
    };
    let device = &host.device;
    let prep = prep(device)?;

    let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    // The context: made at the first frame, again for a larger render size.
    let fits = session.denoiser.as_ref().is_some_and(|d| d.max[0] >= i.render[0] && d.max[1] >= i.render[1]);
    if !fits {
        session.denoiser = None;
        match Denoiser::make(api, i.render) {
            Ok(d) => {
                tracing::info!(
                    size = format_args!("{}x{}", i.render[0], i.render[1]),
                    "FSR Ray Regeneration: context made (direct diffuse signal, before FSR upscales)"
                );
                session.denoiser = Some(Arc::new(d));
                session.history = false;
            }
            Err(why) => {
                tracing::warn!(why, "FSR Ray Regeneration: off for the run; the picture goes to FSR as the title made it");
                let _ = REFUSED.set(why);
                return None;
            }
        }
    }
    if session.textures.as_ref().is_none_or(|t| t.size != i.render) {
        session.textures = Textures::make(device, i.render);
        session.history = false;
    }
    let (Some(denoiser), Some(textures)) = (session.denoiser.clone(), session.textures.clone()) else {
        skip("its textures could not be made");
        return None;
    };

    let Some(unpacked) = crate::gbuffer::unpack_frame(list, state, i.render, targets, Some(basis), None, None) else {
        skip("the G-buffer unpack did not run");
        return None;
    };

    let reset = i.reset || !session.history;
    let turn = session.turn;
    let (now_depth, last_depth) = (&textures.depth[turn], &textures.depth[1 - turn]);
    let extent = if i.vectors_at_output { i.upscale } else { i.render };
    // SAFETY: a live resource.
    let mv_desc = unsafe { i.vectors.GetDesc() };
    let constants = PrepConstants {
        width: i.render[0],
        height: i.render[1],
        mv_width: (mv_desc.Width as u32).max(1),
        mv_height: mv_desc.Height.max(1),
        mv_to_uv: vectors_to_uv(i.vectors_scale, extent),
        have_prev: u32::from(!reset),
        pad: 0,
        depth_coef: depth_coefficients(&projection),
    };
    let written = [now_depth, &textures.motion, &textures.normals, &textures.albedo];
    let to_write: Vec<_> = written
        .iter()
        .map(|t| barrier(t, [SYNC_ALL, SYNC_COMPUTE], [ACCESS_COMMON, ACCESS_UNORDERED_ACCESS], [LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS]))
        .chain(std::iter::once(barrier(
            last_depth,
            [SYNC_ALL, SYNC_COMPUTE],
            [ACCESS_COMMON, ACCESS_SHADER_RESOURCE],
            [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE],
        )))
        .collect();
    let to_common: Vec<_> = written
        .iter()
        .map(|t| barrier(t, [SYNC_COMPUTE, SYNC_ALL], [ACCESS_UNORDERED_ACCESS, ACCESS_COMMON], [LAYOUT_UNORDERED_ACCESS, LAYOUT_COMMON]))
        .chain(std::iter::once(barrier(
            last_depth,
            [SYNC_COMPUTE, SYNC_ALL],
            [ACCESS_SHADER_RESOURCE, ACCESS_COMMON],
            [LAYOUT_SHADER_RESOURCE, LAYOUT_COMMON],
        )))
        .collect();
    crate::cardzones::own(list, "layer: FSR Ray Regeneration");
    crate::barriers::record_textures(&list.list, &to_write);
    prep.record(
        device,
        &list.list,
        [i.depth, i.vectors, &unpacked.normals, &unpacked.diffuse_albedo, &unpacked.specular_albedo, last_depth],
        written,
        &constants,
    );
    crate::barriers::record_textures(&list.list, &to_common);
    crate::gbuffer::finish_unpack_barriers(list, &unpacked);

    let position = camera_position(&view);
    let camera_delta = match (session.camera, reset) {
        (Some(last), false) => std::array::from_fn(|k| last[k] - position[k]),
        _ => [0.0; 3],
    };
    let mut signal = DispatchSignal {
        header: Header::new(ffx::DISPATCH_DENOISER_DIRECT_DIFFUSE),
        signal: Signal {
            input: ffx::resource(i.color, i.color_state),
            output: ffx::resource(&textures.output, STATE_COMMON),
            checkerboard_origin: 0,
        },
    };
    let mut desc = DispatchDenoiser {
        header: Header::new(ffx::DISPATCH_DENOISER),
        command_list: list.list.as_raw(),
        linear_depth: ffx::resource(now_depth, STATE_COMMON),
        motion_vectors: ffx::resource(&textures.motion, STATE_COMMON),
        normals: ffx::resource(&textures.normals, STATE_COMMON),
        specular_albedo: ffx::Resource::NONE,
        diffuse_albedo: ffx::resource(&textures.albedo, STATE_COMMON),
        // The prepass writes the motion in UV and the depth's change as it is.
        motion_vector_scale: [1.0, 1.0, 1.0],
        jitter: i.jitter,
        camera_delta,
        view,
        projection,
        depth_bounds: depth_bounds(i.planes),
        render: i.render,
        frame_index: session.frame_index,
        flags: DISPATCH_NON_ENCODED_ALBEDO | if reset { DISPATCH_RESET } else { 0 },
    };
    desc.header.next = &mut signal.header;
    let code = {
        let mut context = denoiser.context.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the library's context, an open host list and live resources; the chain lives
        // through the call.
        unsafe { (api.dispatch)(&mut *context, &desc.header) }
    };
    state.after_foreign(list);
    for t in [&textures.depth[0], &textures.depth[1], &textures.motion, &textures.normals, &textures.albedo, &textures.output] {
        list.keep(t);
    }
    list.hold(Box::new(denoiser));
    if code != ffx::OK {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "FSR Ray Regeneration: AMD's library did not record the frame (said once); FSR gets the title's colour");
        }
        session.history = false;
        SKIPPED.fetch_add(1, Relaxed);
        SKIPPED_LAST.store(true, Relaxed);
        return None;
    }
    session.frame_index = session.frame_index.wrapping_add(1);
    session.turn = 1 - turn;
    session.history = true;
    session.camera = Some(position);
    SKIPPED_LAST.store(false, Relaxed);
    if DENOISED.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            size = format_args!("{}x{}", i.render[0], i.render[1]),
            "FSR Ray Regeneration: first frame denoised before FSR upscales it"
        );
    }
    Some(textures.output.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_goes_first_then_the_upscaler_the_library_and_a_refusal() {
        assert_eq!(unused_why(false, true, true, false), Some(Unused::Card));
        assert_eq!(unused_why(false, false, false, true), Some(Unused::Card));
        assert_eq!(unused_why(true, false, true, false), Some(Unused::Upscaler));
        assert_eq!(unused_why(true, true, false, false), Some(Unused::Library));
        assert_eq!(unused_why(true, true, true, true), Some(Unused::Refused));
        assert_eq!(unused_why(true, true, true, false), None);
        for why in [Unused::Card, Unused::Upscaler, Unused::Library, Unused::Refused] {
            assert!(why.key().starts_with("status.fsr_ray_regen_"), "{why:?}");
        }
    }

    #[test]
    fn every_reason_and_the_waiting_line_have_a_text() {
        for key in [
            Unused::Card.key(),
            Unused::Upscaler.key(),
            Unused::Library.key(),
            Unused::Refused.key(),
            "status.fsr_ray_regen_waiting",
        ] {
            assert_ne!(clancy_core::i18n::text(key), key, "{key} has no text");
        }
    }

    #[test]
    fn the_camera_position_is_found_back_from_a_view_matrix() {
        // A camera at (10, -4, 3) turned 90 degrees about Z: world-to-view = T(-c) * R.
        let c = [10.0f32, -4.0, 3.0];
        let r = [[0.0f32, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let mut v = [[0.0f32; 4]; 4];
        for j in 0..3 {
            for k in 0..3 {
                v[j][k] = r[j][k];
            }
        }
        for k in 0..3 {
            v[3][k] = -(c[0] * r[0][k] + c[1] * r[1][k] + c[2] * r[2][k]);
        }
        v[3][3] = 1.0;
        let p = camera_position(&v);
        for k in 0..3 {
            assert!((p[k] - c[k]).abs() < 1e-4, "{p:?}");
        }
    }

    /// A right-handed perspective (the view looks down -Z) as row vectors, reversed Z.
    fn reversed(near: f32, far: Option<f32>) -> [[f32; 4]; 4] {
        let (a, b) = match far {
            Some(f) => (near / (f - near), near * f / (f - near)),
            None => (0.0, near),
        };
        [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]]
    }

    #[test]
    fn depth_comes_back_as_the_signed_view_distance() {
        for far in [Some(5000.0f32), None] {
            let p = reversed(0.1, far);
            let coef = depth_coefficients(&p);
            for z in [-0.1f32, -1.0, -37.5, -1200.0] {
                // The depth buffer's value of the point at view depth z.
                let clip_z = z * p[2][2] + p[3][2];
                let clip_w = z * p[2][3] + p[3][3];
                let got = linear_depth(coef, clip_z / clip_w);
                assert!((got - z).abs() <= z.abs() * 1e-3, "far {far:?}: {z} came back {got}");
            }
            // The sky (0 in reversed Z): beyond everything, on the side the view looks to.
            let sky = linear_depth(coef, 0.0);
            assert!(sky <= -4990.0, "far {far:?}: sky {sky}");
        }
    }

    #[test]
    fn the_bounds_stop_short_of_a_far_plane_and_else_are_wide() {
        assert_eq!(depth_bounds([0.1, 1000.0]), [0.0, 999.0]);
        assert_eq!(depth_bounds([1000.0, 0.1]), [0.0, 999.0]);
        assert_eq!(depth_bounds([0.1, f32::INFINITY]), [0.0, 1.0e6]);
        assert_eq!(depth_bounds([0.1, f32::MAX]), [0.0, 1.0e6]);
        assert_eq!(depth_bounds([0.0, 0.0]), [0.0, 1.0e6]);
    }

    #[test]
    fn vectors_come_to_uv_by_their_own_size() {
        assert_eq!(vectors_to_uv([1280.0, 720.0], [1280, 720]), [1.0, 1.0]);
        assert_eq!(vectors_to_uv([1.0, 1.0], [1000, 500]), [0.001, 0.002]);
        // No scale given: pixels.
        assert_eq!(vectors_to_uv([0.0, 0.0], [100, 50]), [0.01, 0.02]);
    }

    #[test]
    fn depth_formats_are_read_through_their_float_views() {
        assert_eq!(srv_format(DXGI_FORMAT_R32_TYPELESS), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(srv_format(DXGI_FORMAT_D32_FLOAT), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(srv_format(DXGI_FORMAT_R32G8X24_TYPELESS), DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS);
        assert_eq!(srv_format(DXGI_FORMAT_R24G8_TYPELESS), DXGI_FORMAT_R24_UNORM_X8_TYPELESS);
        assert_eq!(srv_format(DXGI_FORMAT_R16G16_TYPELESS), DXGI_FORMAT_R16G16_FLOAT);
        assert_eq!(srv_format(DXGI_FORMAT_R16G16_FLOAT), DXGI_FORMAT_R16G16_FLOAT);
    }

    #[test]
    fn the_prepass_compiles() {
        use windows::core::s;
        let code = crate::host::compile(PREP_HLSL, s!("main"), s!("cs_5_1")).expect("the prepass compiles");
        assert!(!code.is_empty());
        assert_eq!(PREP_DWORDS, 12);
    }

    /// The prepass on WARP: linear depth, motion in UV with the depth's change, octahedral normals
    /// with roughness, albedo, against the same sums here.
    #[test]
    #[ignore = "creates a D3D12 device (WARP): cargo test --release -p clancy-gpu prepass_on_warp -- --ignored"]
    fn the_prepass_on_warp_writes_what_the_library_asks_for() {
        warp::prepass_on_warp();
    }

    mod warp {
        use super::super::*;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

        const W: u32 = 4;
        const H: u32 = 4;

        fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
            D3D12_HEAP_PROPERTIES { Type: kind, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() }
        }

        fn tex(device: &ID3D12Device, format: DXGI_FORMAT, state: D3D12_RESOURCE_STATES, uav: bool) -> ID3D12Resource {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(W),
                Height: H,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                ..Default::default()
            };
            let mut t: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut t) }
                .expect("texture");
            t.expect("texture")
        }

        fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut b: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap(kind), D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut b) }.expect("buffer");
            b.expect("buffer")
        }

        /// Row pitch 256 (the copy's alignment) for a texture of W texels of `texel` bytes.
        const PITCH: u32 = 256;

        fn location(resource: &ID3D12Resource, format: DXGI_FORMAT) -> D3D12_TEXTURE_COPY_LOCATION {
            D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer for the call's length.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: W, Height: H, Depth: 1, RowPitch: PITCH },
                    },
                },
            }
        }

        fn whole(resource: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
            D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            }
        }

        fn transition(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        // SAFETY: a borrowed pointer for the call's length.
                        pResource: unsafe { std::mem::transmute_copy(r) },
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: from,
                        StateAfter: to,
                    }),
                },
            }
        }

        /// `values` (floats, `channels` a texel) into a new texture of `format` readable by compute.
        fn input(
            device: &ID3D12Device,
            list: &ID3D12GraphicsCommandList,
            keep: &mut Vec<ID3D12Resource>,
            format: DXGI_FORMAT,
            channels: usize,
            values: &[f32],
        ) -> ID3D12Resource {
            let up = buffer(device, D3D12_HEAP_TYPE_UPLOAD, u64::from(PITCH * H), D3D12_RESOURCE_STATE_GENERIC_READ);
            // SAFETY: a mapped upload buffer of PITCH * H bytes, written within.
            unsafe {
                let mut p = std::ptr::null_mut();
                up.Map(0, None, Some(&mut p)).expect("map");
                for y in 0..H as usize {
                    let row = p.cast::<u8>().add(y * PITCH as usize).cast::<f32>();
                    for k in 0..W as usize * channels {
                        *row.add(k) = values[y * W as usize * channels + k];
                    }
                }
                up.Unmap(0, None);
            }
            let t = tex(device, format, D3D12_RESOURCE_STATE_COPY_DEST, false);
            // SAFETY: live resources.
            unsafe {
                list.CopyTextureRegion(&whole(&t), 0, 0, 0, &location(&up, format), None);
                list.ResourceBarrier(&[transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            }
            keep.push(up);
            t
        }

        pub(super) fn prepass_on_warp() {
            // SAFETY: plain factory, adapter and device creation.
            let device = unsafe {
                let Ok(adapter) = CreateDXGIFactory1::<IDXGIFactory4>().and_then(|f| f.EnumWarpAdapter::<IDXGIAdapter>()) else {
                    eprintln!("no WARP adapter: skipped");
                    return;
                };
                let mut device: Option<ID3D12Device> = None;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("WARP device");
                device.expect("device")
            };
            let prep = Prep::new(&device).expect("the prepass");
            let p = super::reversed(0.1, Some(5000.0));
            let coef = depth_coefficients(&p);
            let n = (W * H) as usize;
            let view_z = |i: usize| -1.0 - i as f32 * 3.0;
            let depth: Vec<f32> = (0..n).map(|i| {
                let z = view_z(i);
                (z * p[2][2] + p[3][2]) / (z * p[2][3] + p[3][3])
            }).collect();
            // Every texel moves a quarter of the picture right (in pixels times the scale 2).
            let vectors: Vec<f32> = (0..n).flat_map(|_| [0.5f32, 0.0]).collect();
            let normals: Vec<f32> = (0..n).flat_map(|i| if i == 0 { [0.0f32, 0.0, -2.0, 0.25] } else { [0.0, 1.0, 0.0, 0.5] }).collect();
            let diffuse: Vec<f32> = (0..n).flat_map(|_| [0.2f32, 0.3, 0.9, 1.0]).collect();
            let specular: Vec<f32> = (0..n).flat_map(|_| [0.04f32, 0.04, 0.3, 1.0]).collect();
            // The last frame: everything 10 further away.
            let prev: Vec<f32> = (0..n).map(|i| view_z(i) - 10.0).collect();

            // SAFETY: plain list and queue use with live resources; waited for before reading.
            let out = unsafe {
                let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("queue");
                let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("list");
                let mut keep = Vec::new();
                let t_depth = input(&device, &list, &mut keep, DXGI_FORMAT_R32_FLOAT, 1, &depth);
                let t_vectors = input(&device, &list, &mut keep, DXGI_FORMAT_R32G32_FLOAT, 2, &vectors);
                let t_normals = input(&device, &list, &mut keep, DXGI_FORMAT_R32G32B32A32_FLOAT, 4, &normals);
                let t_diffuse = input(&device, &list, &mut keep, DXGI_FORMAT_R32G32B32A32_FLOAT, 4, &diffuse);
                let t_specular = input(&device, &list, &mut keep, DXGI_FORMAT_R32G32B32A32_FLOAT, 4, &specular);
                let t_prev = input(&device, &list, &mut keep, DXGI_FORMAT_R32_FLOAT, 1, &prev);
                let formats = [DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT];
                let outs: Vec<ID3D12Resource> =
                    formats.iter().map(|&f| tex(&device, f, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, true)).collect();
                let constants = PrepConstants {
                    width: W,
                    height: H,
                    mv_width: W,
                    mv_height: H,
                    mv_to_uv: vectors_to_uv([2.0, 2.0], [W, H]),
                    have_prev: 1,
                    pad: 0,
                    depth_coef: coef,
                };
                prep.record(
                    &device,
                    &list,
                    [&t_depth, &t_vectors, &t_normals, &t_diffuse, &t_specular, &t_prev],
                    [&outs[0], &outs[1], &outs[2], &outs[3]],
                    &constants,
                );
                let backs: Vec<ID3D12Resource> = outs
                    .iter()
                    .map(|_| buffer(&device, D3D12_HEAP_TYPE_READBACK, u64::from(PITCH * H), D3D12_RESOURCE_STATE_COPY_DEST))
                    .collect();
                for (o, (b, f)) in outs.iter().zip(backs.iter().zip(formats)) {
                    list.ResourceBarrier(&[transition(o, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                    list.CopyTextureRegion(&location(b, f), 0, 0, 0, &whole(o), None);
                }
                list.Close().expect("close");
                queue.ExecuteCommandLists(&[Some(list.cast().expect("list"))]);
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
                queue.Signal(&fence, 1).expect("signal");
                fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("wait");
                backs
                    .iter()
                    .zip([1usize, 4, 4, 4])
                    .map(|(b, channels)| {
                        let mut p = std::ptr::null_mut();
                        b.Map(0, None, Some(&mut p)).expect("map");
                        let mut v = Vec::new();
                        for y in 0..H as usize {
                            let row = p.cast::<u8>().add(y * PITCH as usize).cast::<f32>();
                            v.extend((0..W as usize * channels).map(|k| *row.add(k)));
                        }
                        b.Unmap(0, None);
                        v
                    })
                    .collect::<Vec<_>>()
            };
            let near = |a: f32, b: f32, tol: f32| (a - b).abs() <= tol;
            for i in 0..n {
                let (x, y) = (i % W as usize, i / W as usize);
                let z = out[0][i];
                assert!(near(z, view_z(i), view_z(i).abs() * 1e-3), "texel {i}: depth {z}, wanted {}", view_z(i));
                let m = &out[1][i * 4..i * 4 + 4];
                // 0.5 pixel x scale 2 = 1 pixel = 0.25 of the width.
                assert!(near(m[0], 0.25, 1e-5) && near(m[1], 0.0, 1e-6), "texel {i}: motion {m:?}");
                let to = if x + 1 < W as usize { Some(y * W as usize + x + 1) } else { None };
                let want = to.map_or(0.0, |j| prev[j] - view_z(i));
                assert!(near(m[2], want, 1e-2), "texel {i}: depth change {}, wanted {want}", m[2]);
                let nr = &out[2][i * 4..i * 4 + 4];
                // Straight down folds to the corner (1, 1); straight up the Y axis to (0.5, 1).
                let (oct, rough) = if i == 0 { ([1.0f32, 1.0], 0.25) } else { ([0.5f32, 1.0], 0.5) };
                assert!(near(nr[0], oct[0], 1e-5) && near(nr[1], oct[1], 1e-5) && near(nr[2], rough, 1e-6), "texel {i}: normals {nr:?}");
                let a = &out[3][i * 4..i * 4 + 4];
                assert!(near(a[0], 0.24, 1e-5) && near(a[1], 0.34, 1e-5) && near(a[2], 1.0, 1e-6), "texel {i}: albedo {a:?}");
            }
        }
    }
}
