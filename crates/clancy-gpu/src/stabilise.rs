//! A pass after DLSS super resolution that steadies the stipple of the title's ray-traced reflections and shadows
//! (`CLANCY_DLSS_STABILISE`, the settings' `dlss_stabilise`; off by default).
//!
//! The title traces its reflections and shadows at half size and leaves their last clean-up to its own TAA, which
//! averages a pattern of period 2 away. DLSS super resolution is no denoiser and keeps that pattern as detail: hair,
//! chrome and glossy paint shimmer. Two parts take it out again, each chosen by [`Mode`]:
//!
//! - the notch, where the render size is the output's (native, DLAA): the luma that alternates every pixel along x,
//!   y or the diagonal, measured in a 7x7 binomial window, is taken out where it is most of the window's variance
//!   ([`NOTCH_FROM`], [`NOTCH_FULL`]). A one-pixel line, a dot or wood grain stays under that; a checker or stripes
//!   do not. Below native the stipple is not at the output's period 2, and the notch does nothing.
//! - the temporal blend: our history of the output, taken back along the title's motion vectors and held to the
//!   neighbourhood's box, is blended in where the notch acted or where a still pixel flickers more than its
//!   neighbours differ. Motion, and neighbours whose vectors part (an edge being uncovered), take the history out.
//!
//! Both work in a tone-mapped YCoCg (`c / (1 + max(c))`, exactly invertible), so the linear HDR output (the
//! context's FFX_HDR) and the SDR one go through the same numbers. A pixel neither part changed keeps DLSS's value
//! bit for bit: the shader does not write it. With [`Mode::Off`] nothing is made or recorded.
//!
//! Ray reconstruction's frames are left alone (it denoises those reflections itself, and its history is another):
//! [`skipped`] starts the history again after one.
//!
//! # Motion vectors
//!
//! The title's vectors go to NGX as they are, with the dispatch's scale (`MV.Scale`): pixels of their grid (the
//! render size, or the output's with FFX_DISPLAY_RESOLUTION_MV), from this frame to the last, as the layer's own
//! frame generation reads them (`mvfg.hlsl`). A pixel's UV in the last frame is its UV plus the vector times the
//! scale over the grid ([`to_uv`]). Jittered vectors (FFX_MV_JITTERED) would carry each frame's jitter into the
//! step back: the temporal blend is left out with them.
//!
//! # The pass ([`record`])
//!
//! In the title's list, right after the evaluation and before the sharpening (`crate::sharpen`), which runs on what
//! this pass leaves. The output stands in the unordered access layout (`crate::dlss` `output_resource`): its first
//! subresource is copied into a texture of ours, and the shader reads that copy, the history the last pass wrote
//! and the motion vectors (in the layout the evaluation read them in), and writes the output and the other history.
//! Our three textures rest in the common layout; the history written goes to the unordered access layout and back
//! around the dispatch. The views go to a ring of slots in a heap of ours; the list keeps the textures until it has
//! run; the title's next draw or dispatch sets its own state again (`crate::draw::State::after_foreign`).
//!
//! The history starts again ([`follows`]) at its first use, when its textures are made again (another size or
//! format), after a frame without a pass (a frame skipped, a second dispatch in one frame, a frame of ray
//! reconstruction's), for another output, and at a reset of the title's or DLSS's.
//!
//! A failure (the compiler, the host's objects, an output a shader cannot read and write) is said once and gives
//! the pass up for the run: the picture stays as DLSS made it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::barriers::{ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_UNORDERED_ACCESS, LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS};
use crate::host::HostList;

/// What the pass does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Nothing: DLSS's picture as it made it (the default).
    Off = 0,
    /// The notch alone (native render size only).
    Notch = 1,
    /// The temporal blend alone.
    Temporal = 2,
    /// Both.
    On = 3,
    /// Both, with wider thresholds, and the flicker followed on moving pixels too: acts on much more of the
    /// picture.
    Strong = 4,
}

impl Mode {
    /// The mode of the settings' number (0 off, 1 notch, 2 temporal, 3 on, 4 strong); any other, and none: off.
    pub fn of_value(value: Option<f64>) -> Mode {
        match value {
            Some(1.0) => Mode::Notch,
            Some(2.0) => Mode::Temporal,
            Some(3.0) => Mode::On,
            Some(4.0) => Mode::Strong,
            _ => Mode::Off,
        }
    }

    /// The mode of a word of `CLANCY_DLSS_STABILISE`'s (any case, spaces around it left out), or its number.
    pub fn of_text(text: &str) -> Option<Mode> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "off" | "0" | "false" | "no" => Mode::Off,
            "notch" | "1" => Mode::Notch,
            "temporal" | "2" => Mode::Temporal,
            "on" | "3" | "true" | "yes" => Mode::On,
            "strong" | "4" => Mode::Strong,
            _ => return None,
        })
    }

    fn notch(self) -> bool {
        matches!(self, Mode::Notch | Mode::On | Mode::Strong)
    }

    fn temporal(self) -> bool {
        matches!(self, Mode::Temporal | Mode::On | Mode::Strong)
    }

    /// Its word, as the settings and the log write it.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Notch => "notch",
            Mode::Temporal => "temporal",
            Mode::On => "on",
            Mode::Strong => "strong",
        }
    }
}

/// The mode asked for ([`ask`]).
static ASKED: AtomicU8 = AtomicU8::new(Mode::Off as u8);

/// Asks for `mode`, taken at the next dispatch. Off lets our textures go (the lists still to run keep theirs).
pub fn ask(mode: Mode) {
    ASKED.store(mode as u8, Relaxed);
    if mode == Mode::Off {
        let mut h = history();
        h.textures = None;
        h.last = None;
    }
}

/// The mode asked for.
pub fn mode() -> Mode {
    Mode::of_value(Some(f64::from(ASKED.load(Relaxed))))
}

/// The share of the window's variance the period-2 pattern is (its energy over the variance) from which the notch
/// starts to act, and from which it takes the whole: a one-pixel line comes to 0.45 at its centre, a dot to 0.33,
/// white noise to about 0.16, a pure checker or stripes to 1.
pub(crate) const NOTCH_FROM: f32 = 0.45;
pub(crate) const NOTCH_FULL: f32 = 0.75;
/// [`Mode::Strong`]'s: from a little over white noise.
pub(crate) const WIDE_NOTCH_FROM: f32 = 0.2;
pub(crate) const WIDE_NOTCH_FULL: f32 = 0.4;
/// Added to the window's variance (of tone-mapped luma), so a pattern of a few thousandths in a flat area is left
/// alone.
pub(crate) const NOTCH_FLOOR: f32 = 1e-6;
/// How fast the flicker follows a still pixel's squared change of luma, and how much of it a moving pixel keeps
/// each frame.
const FLICKER_FOLLOW: f32 = 0.25;
const FLICKER_KEPT: f32 = 0.75;
/// Added to the neighbourhood's luma variance the flicker is weighed against.
const FLICKER_FLOOR: f32 = 1e-6;
/// Taken off the flicker's ratio to the neighbourhood's variance before the history counts: a pixel must change
/// this much more than its neighbours differ ([`Mode::Strong`]: any change counts).
const FLICKER_OVER: f32 = 0.5;
const WIDE_FLICKER_OVER: f32 = 0.0;
/// Motion under this many output pixels a frame counts as still.
const STILL_PIXELS: f32 = 1.0;
/// [`Mode::Strong`]'s: the flicker is followed up to this fast, so reflections stay steady while the camera turns
/// or the car drives (the box keeps the history from trailing).
const WIDE_STILL_PIXELS: f32 = 64.0;
/// The least weight this frame has against the history, where the history is trusted most.
const LEAST_KEPT: f32 = 0.1;
/// Motion of this many output pixels a frame takes the history out.
const MOVING_PIXELS: f32 = 8.0;
const WIDE_MOVING_PIXELS: f32 = 32.0;
/// Neighbours' vectors parting by more than this many output pixels start to take the history out; this many more
/// take it out whole.
const PARTING_FROM: f32 = 0.5;
const PARTING_RANGE: f32 = 1.5;

const SHADER: &str = include_str!("stabilise.hlsl");

/// The shader's source: the numbers above as defines, ahead of the file.
fn source() -> String {
    let defines = [
        ("NOTCH_FROM", NOTCH_FROM),
        ("NOTCH_FULL", NOTCH_FULL),
        ("WIDE_NOTCH_FROM", WIDE_NOTCH_FROM),
        ("WIDE_NOTCH_FULL", WIDE_NOTCH_FULL),
        ("NOTCH_FLOOR", NOTCH_FLOOR),
        ("FLICKER_FOLLOW", FLICKER_FOLLOW),
        ("FLICKER_KEPT", FLICKER_KEPT),
        ("FLICKER_FLOOR", FLICKER_FLOOR),
        ("FLICKER_OVER", FLICKER_OVER),
        ("WIDE_FLICKER_OVER", WIDE_FLICKER_OVER),
        ("STILL_PIXELS", STILL_PIXELS),
        ("WIDE_STILL_PIXELS", WIDE_STILL_PIXELS),
        ("LEAST_KEPT", LEAST_KEPT),
        ("MOVING_PIXELS", MOVING_PIXELS),
        ("WIDE_MOVING_PIXELS", WIDE_MOVING_PIXELS),
        ("PARTING_FROM", PARTING_FROM),
        ("PARTING_RANGE", PARTING_RANGE),
    ];
    // `{:?}` writes a float with its point (1.0, 1e-6), which HLSL reads as a float.
    let mut text: String = defines.iter().map(|(name, value)| format!("#define {name} {value:?}\n")).collect();
    text.push_str(SHADER);
    text
}

/// A group's tile: 16 by 16 pixels (`SIDE` in the shader).
const SIDE: u32 = 16;
/// A pass's views: our copy, the history read, the motion vectors (t0-t2), the output and the history written
/// (u0, u1).
const VIEWS: u32 = 5;
const READS: u32 = 3;
/// Slots of views in our heap, used in turn: a slot is written again only after this many passes, long after the
/// list that used it has run (a frame has one pass, and no more than a few frames are on their way).
const SLOTS: u32 = 16;

/// The histories' format.
const HISTORY_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
/// The view of no motion vectors (the shader reads none then).
const NO_VECTORS: DXGI_FORMAT = DXGI_FORMAT_R16G16_FLOAT;

/// The shader's `flags`.
const FOLLOWS: u32 = 1;
const LINEAR: u32 = 2;
const WIDE: u32 = 4;

/// The shader's constants (`cbuffer Constants`), in its packing.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Constants {
    size: [u32; 2],
    grid: [u32; 2],
    to_uv: [f32; 2],
    notch: f32,
    temporal: f32,
    flags: u32,
}

const CONSTANTS: u32 = (size_of::<Constants>() / 4) as u32;
const _: () = assert!(CONSTANTS == 9);
const _: () = assert!(std::mem::offset_of!(Constants, to_uv) == 16);
const _: () = assert!(std::mem::offset_of!(Constants, flags) == 32);

/// The first subresource, as a barrier's range.
const FIRST: [u32; 6] = [0; 6];

/// Why the pass was given up for the run.
static GIVEN_UP: OnceLock<String> = OnceLock::new();
/// Passes recorded, histories started again, since the start.
static PASSES: AtomicU64 = AtomicU64::new(0);
static RESTARTS: AtomicU64 = AtomicU64::new(0);
static SAID_FIRST: AtomicBool = AtomicBool::new(false);

fn give_up(why: String) {
    if GIVEN_UP.set(why.clone()).is_ok() {
        tracing::warn!("stabiliser: given up for the run; DLSS's picture is not stabilised: {why}");
    }
}

/// What the pass records with: the heap of its views, the root signature and the pipeline (made at the first
/// pass; None if it could not be).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    pipeline: OnceLock<Option<ID3D12PipelineState>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| Pass::new(device).map_err(|e| give_up(format!("its heap or root signature ({e})"))).ok())
        .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let ranges = [
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: READS,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            },
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: VIEWS - READS,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: READS,
            },
        ];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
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
        // s0: the history's bilinear reads.
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameters, ranges and sampler; the blob's bytes are used
        // before it is dropped; plain heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: SLOTS * VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                pipeline: OnceLock::new(),
            })
        }
    }

    fn pipeline(&self, device: &ID3D12Device) -> Option<&ID3D12PipelineState> {
        self.pipeline.get_or_init(|| self.make(device).map_err(|e| give_up(format!("its pipeline ({e})"))).ok()).as_ref()
    }

    fn make(&self, device: &ID3D12Device) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let code = crate::host::compile(&source(), s!("main"), s!("cs_5_1"))?;
        // SAFETY: the description points at the live code and root signature through the call.
        unsafe {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
        }
    }
}

/// Our textures for an output of one size and format: the copy of the output and the two histories, all resting
/// in the common layout.
#[derive(Clone)]
struct Textures {
    size: [u32; 2],
    format: DXGI_FORMAT,
    copy: ID3D12Resource,
    history: [ID3D12Resource; 2],
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Textures {}

impl Textures {
    /// New textures for an output of `size` and `format`; None, said, if the host cannot make them.
    fn make(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Option<Textures> {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let make = |format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS, what: &str| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: u64::from(size[0]),
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: flags,
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a texture; the common state is the common layout.
            let result = unsafe {
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
            };
            match (result, made) {
                (Ok(()), Some(t)) => {
                    crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &t);
                    crate::residency::set_resource(device, &t, crate::residency::Priority::Critical);
                    Some(t)
                }
                (result, _) => {
                    give_up(format!("{what} ({}x{}, format {}: {result:?})", size[0], size[1], format.0));
                    None
                }
            }
        };
        let copy = make(format, D3D12_RESOURCE_FLAG_NONE, "a copy of the output")?;
        let first = make(HISTORY_FORMAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, "a history")?;
        let second = make(HISTORY_FORMAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, "a history")?;
        Some(Textures { size, format, copy, history: [first, second] })
    }
}

/// What a pass saw of its frame, for the next to tell whether the history follows on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    /// `crate::frame::current` at the pass.
    frame: u64,
    /// The host texture of the output.
    output: usize,
}

/// Whether the history the pass of `last` left is the frame right before `now`'s, at the same output, with no
/// reset asked (the title's, DLSS's, or textures made again).
fn follows(last: Option<Seen>, now: Seen, reset: bool) -> bool {
    !reset && last.is_some_and(|l| l.frame.checked_add(1) == Some(now.frame) && l.output == now.output)
}

/// The history between passes: our textures, what the last pass saw, and the history (0 or 1) it wrote.
struct History {
    textures: Option<Textures>,
    last: Option<Seen>,
    written: usize,
}

static HISTORY: Mutex<History> = Mutex::new(History { textures: None, last: None, written: 0 });

fn history() -> std::sync::MutexGuard<'static, History> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner())
}

/// A frame ray reconstruction upscaled, or one without a pass of ours (`crate::dlss`): the next pass starts its
/// history again.
pub(crate) fn skipped() {
    if mode() != Mode::Off {
        history().last = None;
    }
}

/// The motion vectors' grid (the render size, or the output's for display-resolution vectors) and what takes a
/// vector, as the title writes it, to a step in UV toward the last frame: the scale over the grid.
fn to_uv(scale: [f32; 2], render: [u32; 2], upscale: [u32; 2], at_output: bool) -> ([u32; 2], [f32; 2]) {
    let grid = if at_output { upscale } else { render };
    let scale = scale.map(|s| if s == 0.0 { 1.0 } else { s });
    (grid, [scale[0] / grid[0].max(1) as f32, scale[1] / grid[1].max(1) as f32])
}

/// The parts that run at a frame: the notch at the native render size only, the temporal blend only with motion
/// vectors the shader can read (a plain 2D texture, not jittered). None: neither, and no pass is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Parts {
    notch: bool,
    temporal: bool,
}

fn parts(mode: Mode, native: bool, vectors: bool) -> Option<Parts> {
    let parts = Parts { notch: mode.notch() && native, temporal: mode.temporal() && vectors };
    (parts.notch || parts.temporal).then_some(parts)
}

/// What [`record`] takes of a DLSS super resolution dispatch.
pub(crate) struct Frame {
    /// The host textures of the output and the motion vectors.
    pub(crate) output: *mut c_void,
    pub(crate) vectors: *mut c_void,
    pub(crate) render: [u32; 2],
    pub(crate) upscale: [u32; 2],
    /// The dispatch's motion vector scale.
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) vectors_at_output: bool,
    pub(crate) vectors_jittered: bool,
    /// The context's FFX_HDR: the output is linear HDR.
    pub(crate) hdr: bool,
    /// The history was reset at this evaluation (the title's or DLSS's).
    pub(crate) reset: bool,
}

/// A DLSS super resolution evaluation was recorded into `list`, writing `frame.output` (`crate::dlss` `dispatch`):
/// where the mode asks, the pass is recorded behind it (module comment), and the title's state is set again by its
/// next draw or dispatch.
pub(crate) fn record(list: &HostList, state: &mut crate::draw::State, frame: &Frame) {
    let mode = mode();
    if mode == Mode::Off || GIVEN_UP.get().is_some() {
        return;
    }
    // SAFETY: the host textures of the title's output and motion vectors, alive while the title's resources are,
    // through this call.
    let (output, vectors) =
        unsafe { (ID3D12Resource::from_raw_borrowed(&frame.output), ID3D12Resource::from_raw_borrowed(&frame.vectors)) };
    let Some(output) = output else { return };
    // The motion vectors, where the shader can read them: a plain 2D texture, not jittered.
    let vectors = vectors.and_then(|v| {
        // SAFETY: a live resource.
        let d = unsafe { v.GetDesc() };
        let plain = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.DepthOrArraySize == 1 && d.SampleDesc.Count == 1;
        (plain && !frame.vectors_jittered).then(|| (v, crate::mvfg::read_format(d.Format)))
    });
    let Some(parts) = parts(mode, frame.render == frame.upscale, vectors.is_some()) else {
        skipped();
        return;
    };
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let Some(pass) = pass(device) else { return };
    let Some(pipeline) = pass.pipeline(device) else { return };
    // SAFETY: a live resource.
    let desc = unsafe { output.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.DepthOrArraySize != 1 || desc.SampleDesc.Count != 1 {
        give_up(format!("the output is no plain 2D texture ({desc:?})"));
        return;
    }
    if !crate::sharpen::usable(device, desc.Format) {
        give_up(format!("the output's format {} cannot be sampled and stored by shaders on this host", desc.Format.0));
        return;
    }
    let size = [desc.Width as u32, desc.Height];
    let now = Seen { frame: crate::frame::current(), output: frame.output as usize };
    let (textures, follows, read) = {
        let mut h = history();
        let fits = h.textures.as_ref().is_some_and(|t| t.size == size && t.format == desc.Format);
        let made = !fits;
        if made {
            let Some(made) = Textures::make(device, size, desc.Format) else { return };
            tracing::info!(
                size = format_args!("{}x{}", size[0], size[1]),
                format = desc.Format.0,
                mode = mode.name(),
                "stabiliser: textures made for DLSS's output"
            );
            h.textures = Some(made);
        }
        let follows = follows(h.last, now, frame.reset || made);
        let read = h.written;
        h.written = 1 - read;
        h.last = Some(now);
        // (Made above when missing.)
        let Some(textures) = h.textures.clone() else { return };
        (textures, follows, read)
    };
    RESTARTS.fetch_add(u64::from(!follows), Relaxed);
    let (grid, to_uv) = to_uv(frame.vectors_scale, frame.render, frame.upscale, frame.vectors_at_output);
    let constants = Constants {
        size,
        grid,
        to_uv,
        notch: if parts.notch { 1.0 } else { 0.0 },
        temporal: if parts.temporal { 1.0 } else { 0.0 },
        flags: (if follows && parts.temporal { FOLLOWS } else { 0 })
            | (if frame.hdr { LINEAR } else { 0 })
            | (if mode == Mode::Strong { WIDE } else { 0 }),
    };
    let (history_read, history_written) = (&textures.history[read], &textures.history[1 - read]);
    let slot = pass.next.fetch_add(1, Relaxed) % SLOTS * VIEWS;
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let read_view = |format| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let write_view = |format| D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    let location = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let [output_there, output_back] = crate::barriers::around(output, FIRST, LAYOUT_UNORDERED_ACCESS, ACCESS_COPY_SOURCE);
    let [copy_there, copy_back] = crate::barriers::around(&textures.copy, FIRST, LAYOUT_COMMON, ACCESS_COPY_DEST);
    let [history_there, history_back] = crate::barriers::around(history_written, FIRST, LAYOUT_COMMON, ACCESS_UNORDERED_ACCESS);
    crate::cardzones::own(list, "layer: stabilising DLSS's picture");
    #[cfg(feature = "diagnostics")]
    list.note_op(|| "stabiliser (ours): DLSS's output copied, stabilised back into it".to_owned());
    let l = &list.list;
    // SAFETY: an open list; a slot of our heap whose last list has run (`SLOTS`); the output and the motion
    // vectors, live, and our textures, which the list keeps; our heap, root signature and pipeline, live as long as
    // the process; constants of the root signature's count.
    unsafe {
        device.CreateShaderResourceView(&textures.copy, Some(&read_view(desc.Format)), cpu(0));
        crate::shows::wrote(cpu(0), Some(&textures.copy), "as the stabiliser's view of its copy of the upscaled picture");
        device.CreateShaderResourceView(history_read, Some(&read_view(HISTORY_FORMAT)), cpu(1));
        crate::shows::wrote(cpu(1), Some(history_read), "as the stabiliser's view of its history");
        match vectors {
            Some((v, format)) => {
                device.CreateShaderResourceView(v, Some(&read_view(format)), cpu(2));
                crate::shows::wrote(cpu(2), Some(v), "as the stabiliser's view of the motion vectors");
            }
            None => {
                device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&read_view(NO_VECTORS)), cpu(2));
                crate::shows::wrote(cpu(2), None, "as the stabiliser's view of no motion vectors");
            }
        }
        device.CreateUnorderedAccessView(output, None::<&ID3D12Resource>, Some(&write_view(desc.Format)), cpu(3));
        crate::shows::wrote(cpu(3), Some(output), "as the stabiliser's view of the upscaled picture");
        device.CreateUnorderedAccessView(history_written, None::<&ID3D12Resource>, Some(&write_view(HISTORY_FORMAT)), cpu(4));
        crate::shows::wrote(cpu(4), Some(history_written), "as the stabiliser's view of its next history");
        crate::barriers::record_textures(l, &[output_there, copy_there]);
        l.CopyTextureRegion(&location(&textures.copy), 0, 0, 0, &location(output), None);
        crate::barriers::record_textures(l, &[output_back, copy_back, history_there]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(pipeline);
        l.SetComputeRoot32BitConstants(0, CONSTANTS, (&raw const constants).cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.Dispatch(size[0].div_ceil(SIDE), size[1].div_ceil(SIDE), 1);
        crate::barriers::record_textures(l, &[history_back]);
    }
    list.keep(&textures.copy);
    list.keep(&textures.history[0]);
    list.keep(&textures.history[1]);
    state.after_foreign(list);
    PASSES.fetch_add(1, Relaxed);
    if !SAID_FIRST.swap(true, Relaxed) {
        tracing::info!(
            mode = mode.name(),
            notch = parts.notch,
            temporal = parts.temporal,
            hdr = frame.hdr,
            "stabiliser: first pass on DLSS's picture"
        );
    }
}

/// Whether the settings menu shows the row: on NVIDIA's cards, the only ones DLSS runs on.
pub fn offered() -> bool {
    crate::host::host_if_initialized().is_some_and(|h| h.is_nvidia())
}

/// Whether the row does nothing as things stand: DLSS does not answer.
pub fn unused() -> bool {
    crate::dlss::upscaler() != crate::dlss::DLSS
}

/// For the settings menu: what the pass does, or why nothing.
pub fn status() -> String {
    if mode() == Mode::Off {
        return clancy_core::i18n::text("status.stabilise_off").to_owned();
    }
    if let Some(why) = GIVEN_UP.get() {
        return clancy_core::i18n::format("status.stabilise_failed", &[why]);
    }
    if crate::dlss::upscaler() != crate::dlss::DLSS {
        return clancy_core::i18n::text("status.stabilise_not_dlss").to_owned();
    }
    clancy_core::i18n::format("status.stabilise_running", &[&mode().name()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_compiles_under_d3dcompile() {
        let code = crate::host::compile(&source(), windows::core::s!("main"), windows::core::s!("cs_5_1"));
        let code = code.unwrap_or_else(|e| panic!("the stabiliser's pass does not compile: {e}"));
        assert!(!code.is_empty());
    }

    #[test]
    fn the_shader_calls_nothing_wines_compiler_lacks() {
        for missing in ["isnan(", "ByteAddressBuffer"] {
            assert!(!SHADER.contains(missing), "{missing}");
        }
    }

    #[test]
    fn the_shader_reads_the_constants_in_the_structs_order() {
        let fields = ["uint2 size;", "uint2 grid;", "float2 to_uv;", "float notch;", "float temporal;", "uint flags;"];
        let at: Vec<usize> = fields.iter().map(|f| SHADER.find(f).unwrap_or_else(|| panic!("{f} missing"))).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "the cbuffer's order changed: {at:?}");
        assert!(SHADER.contains("static const uint FOLLOWS = 1;") && FOLLOWS == 1);
        assert!(SHADER.contains("static const uint LINEAR = 2;") && LINEAR == 2);
        assert!(SHADER.contains("static const uint WIDE = 4;") && WIDE == 4);
        assert!(SHADER.contains("#define SIDE 16") && SIDE == 16);
    }

    #[test]
    fn every_number_the_shader_uses_is_defined_once() {
        let text = source();
        let names = [
            "NOTCH_FROM", "NOTCH_FULL", "WIDE_NOTCH_FROM", "WIDE_NOTCH_FULL", "NOTCH_FLOOR", "FLICKER_FOLLOW", "FLICKER_KEPT",
            "FLICKER_FLOOR", "FLICKER_OVER", "WIDE_FLICKER_OVER", "STILL_PIXELS", "WIDE_STILL_PIXELS", "LEAST_KEPT",
            "MOVING_PIXELS", "WIDE_MOVING_PIXELS", "PARTING_FROM", "PARTING_RANGE",
        ];
        for name in names {
            assert_eq!(text.matches(&format!("#define {name} ")).count(), 1, "{name}");
            assert!(SHADER.contains(name), "{name} is not used by the shader");
        }
        assert!(text.contains("#define NOTCH_FROM 0.45\n"), "a float HLSL reads: {}", &text[..60]);
        assert!(text.contains("#define STILL_PIXELS 1.0\n"));
    }

    fn seen(frame: u64, output: usize) -> Option<Seen> {
        Some(Seen { frame, output })
    }

    #[test]
    fn the_history_follows_only_the_frame_right_before_at_the_same_output() {
        let now = Seen { frame: 10, output: 0x1000 };
        assert!(follows(seen(9, 0x1000), now, false), "the frame before");
        assert!(!follows(None, now, false), "first use, or started again");
        assert!(!follows(seen(9, 0x1000), now, true), "a reset");
        assert!(!follows(seen(8, 0x1000), now, false), "a frame skipped");
        assert!(!follows(seen(10, 0x1000), now, false), "a second dispatch in one frame");
        assert!(!follows(seen(9, 0x2000), now, false), "another output");
        assert!(!follows(seen(u64::MAX, 0x1000), Seen { frame: 0, output: 0x1000 }, false), "no wrap");
    }

    #[test]
    fn a_frame_neither_part_runs_at_records_no_pass() {
        let both = Some(Parts { notch: true, temporal: true });
        assert_eq!(parts(Mode::On, true, true), both);
        assert_eq!(parts(Mode::Strong, true, true), both);
        assert_eq!(parts(Mode::On, false, false), None, "scaled, jittered vectors");
        assert_eq!(parts(Mode::Notch, false, true), None, "the notch alone below native");
        assert_eq!(parts(Mode::Temporal, true, false), None, "the blend alone without vectors");
        assert_eq!(parts(Mode::Off, true, true), None);
        assert_eq!(parts(Mode::On, false, true), Some(Parts { notch: false, temporal: true }));
        assert_eq!(parts(Mode::On, true, false), Some(Parts { notch: true, temporal: false }));
    }

    #[test]
    fn the_modes_words_and_numbers_and_off_by_default() {
        assert_eq!(Mode::of_value(None), Mode::Off);
        assert_eq!(Mode::of_value(Some(f64::NAN)), Mode::Off);
        assert_eq!(Mode::of_value(Some(9.0)), Mode::Off);
        for (m, n) in [(Mode::Off, 0.0), (Mode::Notch, 1.0), (Mode::Temporal, 2.0), (Mode::On, 3.0), (Mode::Strong, 4.0)] {
            assert_eq!(Mode::of_value(Some(n)), m);
            assert_eq!(Mode::of_text(m.name()), Some(m));
            assert_eq!(Mode::of_text(&format!(" {} ", m.name().to_uppercase())), Some(m));
        }
        assert_eq!(Mode::of_text("1"), Some(Mode::Notch));
        assert_eq!(Mode::of_text("maybe"), None);
        assert!(Mode::Strong.notch() && Mode::Strong.temporal());
        assert!(Mode::Notch.notch() && !Mode::Notch.temporal());
        assert!(!Mode::Temporal.notch() && Mode::Temporal.temporal());
        assert!(!Mode::Off.notch() && !Mode::Off.temporal());
    }

    /// The pixel at `p` (its centre, in output pixels) taken back as the shader does: its UV plus the vector times
    /// `to_uv`, in output pixels again.
    fn back(p: [f32; 2], v: [f32; 2], to_uv: [f32; 2], size: [u32; 2]) -> [f32; 2] {
        [0, 1].map(|i| ((p[i] / size[i] as f32) + v[i] * to_uv[i]) * size[i] as f32)
    }

    #[test]
    fn a_vector_points_from_this_frame_to_the_last_in_pixels_of_its_grid() {
        // Native: (+4, -2) render pixels at (100.5, 50.5) were at (104.5, 48.5) the frame before.
        let (grid, uv) = to_uv([1.0, 1.0], [2560, 1440], [2560, 1440], false);
        assert_eq!(grid, [2560, 1440]);
        let b = back([100.5, 50.5], [4.0, -2.0], uv, [2560, 1440]);
        assert!((b[0] - 104.5).abs() < 1e-3 && (b[1] - 48.5).abs() < 1e-3, "{b:?}");
        // Half the size: 2 render pixels are 4 output pixels.
        let (grid, uv) = to_uv([1.0, 1.0], [1280, 720], [2560, 1440], false);
        assert_eq!(grid, [1280, 720]);
        let b = back([100.5, 50.5], [2.0, 1.0], uv, [2560, 1440]);
        assert!((b[0] - 104.5).abs() < 1e-3 && (b[1] - 52.5).abs() < 1e-3, "{b:?}");
        // Display-resolution vectors are output pixels; a scale of 2 doubles them, one of 0 is 1, as NGX is told.
        let (grid, uv) = to_uv([2.0, 0.0], [1280, 720], [2560, 1440], true);
        assert_eq!(grid, [2560, 1440]);
        let b = back([100.5, 50.5], [1.0, -1.0], uv, [2560, 1440]);
        assert!((b[0] - 102.5).abs() < 1e-3 && (b[1] - 49.5).abs() < 1e-3, "{b:?}");
        assert!(to_uv([1.0, 1.0], [0, 0], [0, 0], false).1.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn a_skipped_frame_or_off_starts_the_history_again() {
        let was = mode();
        ask(Mode::On);
        history().last = seen(9, 0x1000);
        skipped();
        assert_eq!(history().last, None);
        history().last = seen(9, 0x1000);
        ask(Mode::Off);
        assert_eq!(history().last, None);
        assert_eq!(mode(), Mode::Off);
        ask(was);
    }

    /// A half float's value.
    fn half(bits: u16) -> f32 {
        let (sign, exp, frac) = ((bits >> 15) & 1, (bits >> 10) & 0x1f, bits & 0x3ff);
        let v = match exp {
            0 => f32::from(frac) * 2f32.powi(-24),
            31 => f32::INFINITY,
            e => (1.0 + f32::from(frac) / 1024.0) * 2f32.powi(i32::from(e) - 15),
        };
        if sign == 1 { -v } else { v }
    }

    fn to_half(v: f32) -> u16 {
        // Exact for the values used here (multiples of 1/16 in [0, 1)).
        if v == 0.0 {
            return 0;
        }
        let e = v.log2().floor() as i32;
        let frac = ((v / 2f32.powi(e) - 1.0) * 1024.0).round() as u16;
        (((e + 15) as u16) << 10) | frac
    }

    /// The pass on WARP, at native size with the notch alone: a checker comes out as one flat grey (its mean in the
    /// tone-mapped space), and the pixels of a flat area are not written at all (the output keeps its zeros).
    #[test]
    fn the_pass_runs_on_warp() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        const N: u32 = 48;
        // SAFETY: plain DXGI and D3D12 calls on objects made here, waited for before they are read or dropped.
        unsafe {
            let Ok(adapter) = CreateDXGIFactory1::<IDXGIFactory4>().and_then(|f| f.EnumWarpAdapter::<IDXGIAdapter>()) else {
                eprintln!("no WARP adapter: skipped");
                return;
            };
            let mut device: Option<ID3D12Device> = None;
            if D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).is_err() {
                eprintln!("no WARP device: skipped");
                return;
            }
            let device = device.expect("device");
            let pass = Pass::new(&device).expect("heap and root signature");
            let pipeline = pass.make(&device).expect("pipeline");
            let heap = |kind| D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let texture = |format, flags, state| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(N),
                    Height: N,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: flags,
                    ..Default::default()
                };
                let mut t: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut t).expect("texture");
                t.expect("texture")
            };
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            let picture = texture(DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let output = texture(DXGI_FORMAT_R16G16B16A16_FLOAT, uav, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let earlier = texture(HISTORY_FORMAT, uav, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            let later = texture(HISTORY_FORMAT, uav, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            // The picture: a checker of 0.625 and 0.375 on the left half, 0.25 flat on the right.
            let row_pitch = 512u32;
            let size = u64::from(row_pitch * N);
            let buffer = |kind, state| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: size,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let mut b: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap(kind), D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut b).expect("buffer");
                b.expect("buffer")
            };
            let upload = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let readback = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let value = |x: u32, y: u32| if x < N / 2 { if (x + y) % 2 == 0 { 0.625 } else { 0.375 } } else { 0.25 };
            let mut at = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut at)).expect("map");
            for y in 0..N {
                let row = at.cast::<u8>().add((y * row_pitch) as usize).cast::<u16>();
                for x in 0..N {
                    let h = to_half(value(x, y));
                    for c in 0..4 {
                        row.add((x * 4 + c) as usize).write(if c == 3 { to_half(0.5) } else { h });
                    }
                }
            }
            upload.Unmap(0, None);
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R16G16B16A16_FLOAT, Width: N, Height: N, Depth: 1, RowPitch: row_pitch },
            };
            let place = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let sub = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let transition = |r: &ID3D12Resource, from, to| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(r),
                        Subresource: 0,
                        StateBefore: from,
                        StateAfter: to,
                    }),
                },
                ..Default::default()
            };
            let at_cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (i * pass.step) as usize };
            let read = |format| D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
            };
            device.CreateShaderResourceView(&picture, Some(&read(DXGI_FORMAT_R16G16B16A16_FLOAT)), at_cpu(0));
            device.CreateShaderResourceView(&earlier, Some(&read(HISTORY_FORMAT)), at_cpu(1));
            device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&read(NO_VECTORS)), at_cpu(2));
            device.CreateUnorderedAccessView(&output, None::<&ID3D12Resource>, None, at_cpu(3));
            device.CreateUnorderedAccessView(&later, None::<&ID3D12Resource>, None, at_cpu(4));
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("list");
            list.CopyTextureRegion(&sub(&picture), 0, 0, 0, &place(&upload), None);
            list.ResourceBarrier(&[transition(&picture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            let constants = Constants { size: [N, N], grid: [N, N], to_uv: [1.0 / N as f32; 2], notch: 1.0, temporal: 0.0, flags: LINEAR };
            list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
            list.SetComputeRootSignature(&pass.root);
            list.SetPipelineState(&pipeline);
            list.SetComputeRoot32BitConstants(0, CONSTANTS, (&raw const constants).cast(), 0);
            list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu });
            list.Dispatch(N.div_ceil(SIDE), N.div_ceil(SIDE), 1);
            list.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&place(&readback), 0, 0, 0, &sub(&output), None);
            list.Close().expect("close");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("list"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
            queue.Signal(&fence, 1).expect("signal");
            while fence.GetCompletedValue() < 1 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(device.GetDeviceRemovedReason().is_ok(), "the device was removed");
            let mut at = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut at)).expect("map");
            let pixel = |x: u32, y: u32, c: u32| half(at.cast::<u8>().add((y * row_pitch) as usize).cast::<u16>().add((x * 4 + c) as usize).read());
            // The checker's mean in the tone-mapped space: (0.625 / 1.625 + 0.375 / 1.375) / 2, mapped back.
            let t = (0.625 / 1.625 + 0.375 / 1.375) / 2.0;
            let flat = t / (1.0 - t);
            for y in 4..N - 4 {
                for x in 4..N / 2 - 4 {
                    let v = pixel(x, y, 0);
                    assert!((v - flat).abs() < 0.01, "the checker at ({x}, {y}): {v}, not {flat}");
                    assert!((pixel(x, y, 3) - 0.5).abs() < 1e-3, "alpha kept");
                }
                for x in N / 2 + 4..N {
                    assert_eq!(pixel(x, y, 0), 0.0, "a flat pixel at ({x}, {y}) was written");
                }
            }
            readback.Unmap(0, None);
        }
    }

    // --- The notch's arithmetic, on the CPU as the shader does it -----------------------------------------------

    const W: [f32; 7] = [1.0, 6.0, 15.0, 20.0, 15.0, 6.0, 1.0];

    /// The notched luma of a `w` x `h` image (row-major), edges clamped, in the window's direct 7x7 form.
    fn notched(y: &[f32], w: usize, h: usize, from: f32, full: f32) -> Vec<f32> {
        let at = |x: isize, v: isize| y[v.clamp(0, h as isize - 1) as usize * w + x.clamp(0, w as isize - 1) as usize];
        let sign = |t: isize| if t % 2 == 0 { 1.0 } else { -1.0 };
        let smooth = |a: f32, b: f32, x: f32| {
            let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        (0..w * h)
            .map(|n| {
                let (x, v) = ((n % w) as isize, (n / w) as isize);
                let (mut mean, mut square, mut ax, mut ay, mut ad) = (0.0f32, 0.0, 0.0, 0.0, 0.0);
                for j in -3isize..=3 {
                    for i in -3isize..=3 {
                        let weight = W[(i + 3) as usize] * W[(j + 3) as usize] / 4096.0;
                        let s = at(x + i, v + j);
                        mean += weight * s;
                        square += weight * s * s;
                        ax += sign(i) * weight * s;
                        ay += sign(j) * weight * s;
                        ad += sign(i) * sign(j) * weight * s;
                    }
                }
                let spread = (square - mean * mean).max(0.0);
                let share = (ax * ax + ay * ay + ad * ad) / (spread + NOTCH_FLOOR);
                at(x, v) - smooth(from, full, share) * (ax + ay + ad)
            })
            .collect()
    }

    #[test]
    fn a_checker_goes_flat_and_a_line_stays() {
        let (w, h) = (16, 16);
        let checker: Vec<f32> = (0..w * h).map(|n| if (n % w + n / w) % 2 == 0 { 0.6 } else { 0.4 }).collect();
        let out = notched(&checker, w, h, NOTCH_FROM, NOTCH_FULL);
        // (Away from the edges, where the clamp breaks the pattern.)
        for v in &out[(w * 8 + 3)..(w * 8 + 13)] {
            assert!((v - 0.5).abs() < 1e-3, "the checker's mean, not {v}");
        }
        let stripes: Vec<f32> = (0..w * h).map(|n| if n % 2 == 0 { 0.7 } else { 0.3 }).collect();
        let out = notched(&stripes, w, h, NOTCH_FROM, NOTCH_FULL);
        assert!((out[w * 8 + 8] - 0.5).abs() < 1e-3, "{}", out[w * 8 + 8]);
        // A one-pixel line on flat grey is under the threshold and kept.
        let line: Vec<f32> = (0..w * h).map(|n| if n % w == 8 { 0.9 } else { 0.2 }).collect();
        let out = notched(&line, w, h, NOTCH_FROM, NOTCH_FULL);
        assert!((out[w * 8 + 8] - 0.9).abs() < 0.02, "the line's centre: {}", out[w * 8 + 8]);
        // Flat stays flat.
        let flat = vec![0.3; w * h];
        assert!(notched(&flat, w, h, NOTCH_FROM, NOTCH_FULL).iter().all(|v| (v - 0.3).abs() < 1e-6));
    }
}
