//! Host pipelines for title pipelines (decision 0007, step 3): the
//! title's graphics state with the translated shaders, under a root
//! signature of our own that the translated shaders' bindings define
//! (`clancy_shader::emit`): per stage one block of root constants for the
//! user data, root views for the title's root views, static samplers for
//! the immediate samplers, and directly indexed heaps.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{Arc, LazyLock, OnceLock, RwLock};

use clancy_shader::emit::{ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::{Shader, Translated};
use crate::host::host;

#[cfg(test)]
#[path = "host/tests.rs"]
mod tests;

/// A stream's graphics state, owned (the title's stream lives only for the
/// creation call). Subobjects the stream leaves out keep D3D12's defaults.
pub(crate) struct GraphicsState {
    blend: D3D12_BLEND_DESC,
    sample_mask: u32,
    rasterizer: D3D12_RASTERIZER_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC,
    depth_bounds: bool,
    /// Input elements, their names pointing into `names`.
    inputs: Vec<D3D12_INPUT_ELEMENT_DESC>,
    names: Vec<CString>,
    strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    pub(crate) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    pub(crate) targets: D3D12_RT_FORMAT_ARRAY,
    depth_format: DXGI_FORMAT,
    samples: DXGI_SAMPLE_DESC,
}

// SAFETY: `inputs`'s `SemanticName` pointers reference the `CString` heap buffers owned by
// `names`; after construction the state is only read.
unsafe impl Send for GraphicsState {}
// SAFETY: as above.
unsafe impl Sync for GraphicsState {}

impl Default for GraphicsState {
    fn default() -> Self {
        let target = D3D12_RENDER_TARGET_BLEND_DESC {
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let keep = D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
            StencilPassOp: D3D12_STENCIL_OP_KEEP,
            StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        };
        GraphicsState {
            blend: D3D12_BLEND_DESC {
                RenderTarget: [target; 8],
                ..Default::default()
            },
            sample_mask: u32::MAX,
            rasterizer: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_BACK,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            depth: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                StencilReadMask: 0xff,
                StencilWriteMask: 0xff,
                FrontFace: keep,
                BackFace: keep,
                ..Default::default()
            },
            depth_bounds: false,
            inputs: Vec::new(),
            names: Vec::new(),
            strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_UNDEFINED,
            targets: D3D12_RT_FORMAT_ARRAY::default(),
            depth_format: DXGI_FORMAT_UNKNOWN,
            samples: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
        }
    }
}

/// Integer render target formats: D3D12 cannot blend into them.
fn integer_format(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_R32G32B32A32_UINT
            | DXGI_FORMAT_R32G32B32A32_SINT
            | DXGI_FORMAT_R32G32B32_UINT
            | DXGI_FORMAT_R32G32B32_SINT
            | DXGI_FORMAT_R16G16B16A16_UINT
            | DXGI_FORMAT_R16G16B16A16_SINT
            | DXGI_FORMAT_R32G32_UINT
            | DXGI_FORMAT_R32G32_SINT
            | DXGI_FORMAT_R10G10B10A2_UINT
            | DXGI_FORMAT_R8G8B8A8_UINT
            | DXGI_FORMAT_R8G8B8A8_SINT
            | DXGI_FORMAT_R16G16_UINT
            | DXGI_FORMAT_R16G16_SINT
            | DXGI_FORMAT_R32_UINT
            | DXGI_FORMAT_R32_SINT
            | DXGI_FORMAT_R8G8_UINT
            | DXGI_FORMAT_R8G8_SINT
            | DXGI_FORMAT_R16_UINT
            | DXGI_FORMAT_R16_SINT
            | DXGI_FORMAT_R8_UINT
            | DXGI_FORMAT_R8_SINT
    )
}

/// The title's blend state as the host takes it: blending off on integer
/// render targets. The console ignores blending there, and titles leave it
/// on (the world sets it on an `R8_UINT` target), but D3D12 does not allow
/// it: vkd3d-proton refuses such a pipeline with `E_INVALIDARG` ("using
/// integer format is not supported"), and its draws are lost. With one
/// description for every target, each target gets its own copy so the
/// others keep theirs.
fn host_blend(blend: &D3D12_BLEND_DESC, targets: &D3D12_RT_FORMAT_ARRAY) -> D3D12_BLEND_DESC {
    let count = (targets.NumRenderTargets as usize).min(8);
    let per_target = blend.IndependentBlendEnable.as_bool();
    let blends = |i: usize| {
        blend.RenderTarget[if per_target { i } else { 0 }]
            .BlendEnable
            .as_bool()
    };
    if !(0..count).any(|i| integer_format(targets.RTFormats[i]) && blends(i)) {
        return *blend;
    }
    let mut host = *blend;
    if !per_target {
        host.IndependentBlendEnable = true.into();
        host.RenderTarget = [blend.RenderTarget[0]; 8];
    }
    for i in 0..count {
        if integer_format(targets.RTFormats[i]) {
            host.RenderTarget[i].BlendEnable = false.into();
        }
    }
    host
}

impl GraphicsState {
    /// Whether a draw can set the quad sample mask with this pipeline (the
    /// title's dithered fade-in, `super::quad_pipeline`): depth-tested,
    /// depth format 20, triangles, one sample. Every quad mask variant seen
    /// in a catalog was of such a pipeline, but most pipelines of that kind
    /// never get one asked for.
    pub(crate) fn takes_quad_mask(&self) -> bool {
        self.depth.DepthEnable.as_bool() && self.depth_format.0 == 20 && self.topology.0 == 3 && self.samples.Count == 1
    }

    /// Takes in one subobject of a stream: its type, then its data at +4
    /// (+8 for those holding pointers). Whether it took anything from it.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`.
    pub(crate) unsafe fn read(&mut self, kind: u32, at: *const u8) -> bool {
        // SAFETY: the caller passes a whole subobject.
        unsafe {
            let data = at.add(4);
            match kind {
                8 => self.blend = data.cast::<D3D12_BLEND_DESC>().read_unaligned(),
                9 => self.sample_mask = data.cast::<u32>().read_unaligned(),
                10 => self.rasterizer = data.cast::<D3D12_RASTERIZER_DESC>().read_unaligned(),
                11 => {
                    self.depth = data.cast::<D3D12_DEPTH_STENCIL_DESC>().read_unaligned();
                    self.depth_bounds = false;
                }
                21 => {
                    let d = data.cast::<D3D12_DEPTH_STENCIL_DESC1>().read_unaligned();
                    self.depth_bounds = d.DepthBoundsTestEnable.as_bool();
                    self.depth = D3D12_DEPTH_STENCIL_DESC {
                        DepthEnable: d.DepthEnable,
                        DepthWriteMask: d.DepthWriteMask,
                        DepthFunc: d.DepthFunc,
                        StencilEnable: d.StencilEnable,
                        StencilReadMask: d.StencilReadMask,
                        StencilWriteMask: d.StencilWriteMask,
                        FrontFace: d.FrontFace,
                        BackFace: d.BackFace,
                    };
                }
                12 => {
                    let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                    if layout.pInputElementDescs.is_null() {
                        return false;
                    }
                    let elements = std::slice::from_raw_parts(
                        layout.pInputElementDescs,
                        layout.NumElements as usize,
                    );
                    self.names = elements
                        .iter()
                        .map(|e| CStr::from_ptr(e.SemanticName.0.cast()).to_owned())
                        .collect();
                    self.inputs = elements
                        .iter()
                        .zip(&self.names)
                        .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
                            SemanticName: PCSTR(name.as_ptr().cast()),
                            Format: DXGI_FORMAT(
                                crate::resource::pc_format(e.Format.0 as u32) as i32
                            ),
                            ..*e
                        })
                        .collect();
                }
                13 => {
                    self.strip_cut =
                        D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(data.cast::<i32>().read_unaligned())
                }
                14 => {
                    self.topology =
                        D3D12_PRIMITIVE_TOPOLOGY_TYPE(data.cast::<i32>().read_unaligned())
                }
                15 => {
                    self.targets = data.cast::<D3D12_RT_FORMAT_ARRAY>().read_unaligned();
                    for f in &mut self.targets.RTFormats {
                        f.0 = crate::resource::target_format(crate::resource::pc_format(
                            f.0 as u32,
                        )) as i32;
                    }
                }
                16 => {
                    let f = data.cast::<u32>().read_unaligned();
                    self.depth_format = DXGI_FORMAT(crate::resource::pc_format(f) as i32);
                }
                17 => self.samples = data.cast::<DXGI_SAMPLE_DESC>().read_unaligned(),
                _ => return false,
            }
        }
        true
    }

    /// Installs input layout elements directly from owned semantic names and
    /// `[semantic_index, format, input_slot, aligned_byte_offset, input_slot_class, instance_data_step_rate]`
    /// records (matching `read(12, ...)` without an intermediate copy).
    pub(crate) fn set_input_layout(
        &mut self,
        names: Vec<CString>,
        fields: impl IntoIterator<Item = [u32; 6]>,
    ) {
        self.names = names;
        self.inputs = self
            .names
            .iter()
            .zip(fields)
            .map(|(name, f)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: f[0],
                Format: DXGI_FORMAT(crate::resource::pc_format(f[1]) as i32),
                InputSlot: f[2],
                AlignedByteOffset: f[3],
                InputSlotClass: D3D12_INPUT_CLASSIFICATION(f[4] as i32),
                InstanceDataStepRate: f[5],
            })
            .collect();
    }

    /// Everything the state holds, as text: part of a pipeline's name in
    /// its blob on disk and of the key a title pipeline has across runs.
    pub(crate) fn describe(&self) -> String {
        let inputs: Vec<String> = self
            .inputs
            .iter()
            .zip(&self.names)
            .map(|(e, name)| {
                format!(
                    "{name:?} {} {} {} {} {} {}",
                    e.SemanticIndex, e.Format.0, e.InputSlot, e.AlignedByteOffset, e.InputSlotClass.0, e.InstanceDataStepRate
                )
            })
            .collect();
        let bounds = if self.depth_bounds {
            " depth-bounds"
        } else {
            ""
        };
        format!(
            "{:?} {} {:?} {:?}{bounds} {inputs:?} {} {} {:?} {} {:?}",
            self.blend,
            self.sample_mask,
            self.rasterizer,
            self.depth,
            self.strip_cut.0,
            self.topology.0,
            self.targets,
            self.depth_format.0,
            self.samples
        )
    }

    fn depth1(&self) -> D3D12_DEPTH_STENCIL_DESC1 {
        let d = &self.depth;
        D3D12_DEPTH_STENCIL_DESC1 {
            DepthEnable: d.DepthEnable,
            DepthWriteMask: d.DepthWriteMask,
            DepthFunc: d.DepthFunc,
            StencilEnable: d.StencilEnable,
            StencilReadMask: d.StencilReadMask,
            StencilWriteMask: d.StencilWriteMask,
            FrontFace: d.FrontFace,
            BackFace: d.BackFace,
            DepthBoundsTestEnable: self.depth_bounds.into(),
        }
    }

    /// The vertex buffer slots the input layout reads.
    fn slots(&self) -> u32 {
        self.inputs
            .iter()
            .fold(0, |m, e| m | 1 << e.InputSlot.min(31))
    }

    /// The input elements with their byte offsets worked out.
    fn elements(&self) -> Vec<Input> {
        let mut next = [0u32; 32];
        self.inputs
            .iter()
            .map(|e| {
                let slot = e.InputSlot.min(31) as usize;
                let format = e.Format.0 as u32;
                let offset = if e.AlignedByteOffset == D3D12_APPEND_ALIGNED_ELEMENT {
                    next[slot]
                } else {
                    e.AlignedByteOffset
                };
                let bytes = crate::resource::element(format).map_or(0, |(b, _)| b as u32);
                next[slot] = offset + bytes;
                Input {
                    slot: slot as u32,
                    offset,
                    format,
                    per_instance: e.InputSlotClass == D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                }
            })
            .collect()
    }
}

/// One input element: vertex buffer slot, byte offset, format.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Input {
    pub(crate) slot: u32,
    pub(crate) offset: u32,
    pub(crate) format: u32,
    pub(crate) per_instance: bool,
}

/// The console's own primitive topology types.
const RECTANGLES: i32 = 19;
const QUADS: i32 = 32;

/// One stage of a host pipeline and where its bindings go.
pub(crate) struct Stage {
    pub(crate) shader: Arc<Shader>,
    /// The root parameter of its user data, and its size in dwords.
    pub(crate) user_data: Option<(u32, u32)>,
    /// Root parameters of its root views: (title root parameter, ours).
    pub(crate) root_cbvs: Vec<(u8, u32)>,
    pub(crate) root_srvs: Vec<(u8, u32)>,
    /// Root UAVs: one-view tables.
    pub(crate) root_uavs: Vec<(u8, u32)>,
    /// The program walks structures by the sites table
    /// (`clancy_shader::emit::sites::listed`) and binds no host structure
    /// view: what `crate::rt::walks_bound` is told of at each bind.
    pub(crate) walks_listed: bool,
    /// Its replacement picks structures from the view heap
    /// (`crate::shader_replace::heap_structures`): each bind keeps what the
    /// heap's structure slots show (`crate::rt::heap_structures`).
    pub(crate) heap_structures: bool,
    /// The stage runs its program's quad mask variant (`Shader::quad_translated`).
    pub(crate) quad: bool,
    /// The stage runs its program's own translation in place of its
    /// replacement, which the host refused (`Shader::unreplaced`).
    pub(crate) unreplaced: bool,
    /// What a bind reads of the stage's program ([`Plan`]).
    pub(crate) plan: Plan,
}

/// What a bind of a stage reads of its program alone, laid out once when
/// the host pipeline is made (`crate::draw`'s `bind` and `table_lists`).
pub(crate) struct Plan {
    /// It reads its view tables through lists (`t<SLOT_TABLES>`).
    pub(crate) lists: bool,
    /// It reads title memory by address (`t<SLOT_MEMORY>`); it traces a
    /// host structure (a structure view's root SRV).
    pub(crate) memory: bool,
    pub(crate) structures: bool,
    /// The root SRV slots whose raw view's early bytes the shader adds
    /// (`USER_VIEW_BIAS`), one bit per slot.
    pub(crate) biased: [u64; 4],
    /// The user-data entry that holds structure view k's title address:
    /// (root parameter, dword).
    pub(crate) structure_user: [Option<(u8, u32)>; clancy_shader::emit::sites::RTAS_VIEWS as usize],
    /// The used-resource entries read through tables.
    pub(crate) table_used: Vec<clancy_shader::UsedResource>,
    /// The tables whose user-data dword the stage reads or whose entries it
    /// names, by root parameter in order.
    pub(crate) tables: Vec<TablePlan>,
}

/// One table of a [`Plan`].
pub(crate) struct TablePlan {
    pub(crate) slot: u8,
    /// Its used-resource entries.
    pub(crate) used: Vec<clancy_shader::UsedResource>,
    /// The kind the stage names entry k as (its first used-resource entry
    /// there), for k up to the highest entry it names.
    pub(crate) named: Vec<Option<clancy_shader::ResourceType>>,
    /// The entries it names, a bit each (entry k: bit k % 64 of word
    /// k / 64): what a bind tests a list's owed entries against.
    pub(crate) named_bits: Vec<u64>,
    /// The views it picks by a root constant (`root_indexed_views`).
    pub(crate) indexed: Vec<clancy_shader::resource::RootIndexedView>,
    /// The entries the shader moves halves through (`half_views`), in order,
    /// each once; and their dwords as the shader gives them.
    pub(crate) halves: Vec<u32>,
    pub(crate) half_dwords: Vec<u32>,
    /// The entries whose dword the shader takes as a view's slot alone
    /// (`slot_views`), as bits (entry k is bit k % 64 of word k / 64);
    /// `every_slot`: every entry of the table. At the others a buffer
    /// view's bytes may be named by their place.
    pub(crate) slot_bits: Vec<u64>,
    pub(crate) every_slot: bool,
    /// The constant views in the table the shader reads (`constant_reads`):
    /// dword of the view, end of its reads at fixed offsets, reads at
    /// computed ones. Diagnostics builds.
    #[cfg(feature = "diagnostics")]
    pub(crate) constant_reads: Vec<(u32, u32, u32)>,
}

impl Plan {
    fn of(t: &Translated) -> Plan {
        use clancy_shader::RootType;
        use clancy_shader::emit::{SLOT_MEMORY, SLOT_TABLES, USER_VIEW_BIAS, sites};
        let host = &t.host;
        let mut biased = [0u64; 4];
        for u in host.user_data.iter().filter(|u| u.root == RootType::Other(USER_VIEW_BIAS)) {
            biased[usize::from(u.slot / 64)] |= 1 << (u.slot % 64);
        }
        let mut structure_user = [None; sites::RTAS_VIEWS as usize];
        for (k, user) in structure_user.iter_mut().enumerate() {
            *user = host
                .user_data
                .iter()
                .find(|u| u.root == RootType::Other(sites::USER_RTAS + k as u32))
                .map(|u| (u.slot, u.dword));
        }
        let table_used: Vec<_> = t.used.iter().filter(|u| u.root == RootType::Table).copied().collect();
        let mut slots: Vec<u8> = host
            .user_data
            .iter()
            .filter(|u| u.root == RootType::Table)
            .map(|u| u.slot)
            .chain(table_used.iter().map(|u| u.slot))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let tables = slots
            .into_iter()
            .map(|slot| {
                let used: Vec<_> = table_used.iter().filter(|u| u.slot == slot).copied().collect();
                let mut named = Vec::new();
                for u in &used {
                    let k = (u.table_offset_dwords / 8) as usize;
                    if named.len() <= k {
                        named.resize(k + 1, None);
                    }
                    named[k].get_or_insert(u.kind);
                }
                let mut named_bits = vec![0u64; named.len().div_ceil(64)];
                for (k, _) in named.iter().enumerate().filter(|(_, kind)| kind.is_some()) {
                    named_bits[k / 64] |= 1 << (k % 64);
                }
                let half_dwords: Vec<u32> = host.half_views.iter().filter(|h| h.0 == slot).map(|h| h.1).collect();
                let mut halves: Vec<u32> = half_dwords.iter().map(|d| d / 8).collect();
                halves.sort_unstable();
                halves.dedup();
                TablePlan {
                    slot,
                    used,
                    named,
                    named_bits,
                    indexed: host.root_indexed_views.iter().filter(|v| v.table_slot == slot).copied().collect(),
                    halves,
                    half_dwords,
                    slot_bits: {
                        let mut bits = Vec::new();
                        for v in host.slot_views.iter().filter(|v| v.0 == slot && v.1 != clancy_shader::emit::EVERY_ENTRY) {
                            let at = v.1 as usize / 64;
                            if bits.len() <= at {
                                bits.resize(at + 1, 0u64);
                            }
                            bits[at] |= 1 << (v.1 % 64);
                        }
                        bits
                    },
                    every_slot: host.slot_views.contains(&(slot, clancy_shader::emit::EVERY_ENTRY)),
                    #[cfg(feature = "diagnostics")]
                    constant_reads: host
                        .constant_reads
                        .iter()
                        .filter(|r| r.0 == slot)
                        .map(|&(_, dword, end, computed)| (dword, end, computed))
                        .collect(),
                }
            })
            .collect();
        Plan {
            lists: host.root_srvs.contains(&SLOT_TABLES),
            memory: host.root_srvs.contains(&SLOT_MEMORY),
            structures: host.root_srvs.iter().any(|&s| sites::is_rtas_slot(s)),
            biased,
            structure_user,
            table_used,
            tables,
        }
    }

    /// Whether the shader adds the early bytes of root SRV `slot`'s raw view.
    pub(crate) fn biased(&self, slot: u8) -> bool {
        self.biased[usize::from(slot / 64)] & 1 << (slot % 64) != 0
    }
}

impl Stage {
    pub(crate) fn translated(&self) -> &Translated {
        stage_translation(&self.shader, self.quad, self.unreplaced).expect("host pipelines are made from translated shaders")
    }
}

/// What a stage runs of `s`: its quad mask variant, its own translation in
/// place of a refused replacement, or its translation.
fn stage_translation(s: &Shader, quad: bool, unreplaced: bool) -> Option<&Translated> {
    if quad {
        s.quad_translated()
    } else if unreplaced {
        s.unreplaced()
    } else {
        s.translated()
    }
}

/// Whether a pipeline the host refused is made again with its programs'
/// own translations in place of their replacements: only when the host
/// refused it (not when its making was passed over or it never reached
/// the host), when one of its programs is replaced, and while the device
/// is still there (a lost device refuses every pipeline).
fn retry_unreplaced(refused: bool, replaced: bool, device_healthy: bool) -> bool {
    refused && replaced && device_healthy
}

pub(crate) struct HostPipeline {
    /// A compute pipeline (else graphics).
    pub(crate) compute: bool,
    /// A mesh pipeline (graphics without vertex input).
    pub(crate) mesh: bool,
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root: ID3D12RootSignature,
    /// Vertex, then pixel stage, or the compute stage.
    pub(crate) stages: Vec<Stage>,
    /// The vertex buffer slots it reads (bit per slot).
    pub(crate) slots: u32,
    pub(crate) inputs: Vec<Input>,
    /// Has the geometry stage that completes the console's rectangles
    /// (`clancy_shader::emit::rect_list_gs`): its rectangle draws go out
    /// as the title gives them, three vertices a rectangle.
    pub(crate) rects: bool,
    /// Its shaders, for reports of slow submissions (shared: each list that
    /// binds it notes it, `HostList::used_pipeline`).
    pub(crate) name: std::sync::Arc<str>,
    /// Its depth, stencil, cull and blend state in short, for the frame
    /// listing (empty for compute).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(crate) state: String,
    /// The title's sample count and sample mask for it (1 and all enabled for
    /// compute): what the quad sample mask is compared with
    /// (`crate::draw::State::quad_class`).
    pub(crate) samples: u32,
    pub(crate) sample_mask: u32,
    /// A quad mask variant (`super::quad_pipeline`) of a title pipeline with
    /// no pixel stage, which it was given (`super::quad_mask_stage`).
    pub(crate) quad_stage: bool,
    /// What the card's time spent in it goes under (`crate::cardzones::pipeline`): made at its
    /// first mark and kept for the run.
    pub(crate) card_name: std::sync::OnceLock<&'static str>,
    /// Precomputed draw/mesh->OMM alpha-source metadata when `Shader` kills or blends.
    pub(crate) omm_hook: Option<OmmHookBinding>,
    /// Per-pipeline OMM capture attempt / registration counters and give-up frame stamp.
    pub(crate) omm_tries: std::sync::atomic::AtomicU32,
    pub(crate) omm_regs: std::sync::atomic::AtomicU32,
    pub(crate) omm_giveup_frame: std::sync::atomic::AtomicU32,
}

/// Vertex input element mapping for IA alpha-tested UV streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OmmIaUv {
    pub(crate) uv_slot: u32,
    pub(crate) uv_offset: u32,
    pub(crate) uv_format: u32,
}

/// Candidate descriptor-table SRV slot statically used by a shader stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OmmTableSlot {
    pub(crate) root_param: u8,
    pub(crate) table_offset: u32,
    pub(crate) stride: u32,
}

/// Precomputed draw/mesh->OMM alpha-source extraction metadata cached once per
/// graphics or mesh pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OmmHookBinding {
    pub(crate) is_mesh: bool,
    pub(crate) ia_uv: Option<OmmIaUv>,
    pub(crate) ps_tables: Vec<OmmTableSlot>,
    pub(crate) ps_bindless: bool,
    pub(crate) geom_tables: Vec<OmmTableSlot>,
    pub(crate) geom_root_srvs: Vec<u8>,
    pub(crate) geom_bindless: bool,
    /// IR-derived stream-header & skinned-position metadata for the VS/MS stage.
    pub(crate) geom_meta: Option<super::omm_meta::OmmGeomMeta>,
    /// IR-derived alpha texture source hints for the PS stage.
    pub(crate) ps_meta: Option<super::omm_meta::OmmPsMeta>,
}

/// Maps DXGI UV element formats (both 2-component and 4-component packed) to
/// the shader `UvFormat` enum used by OMM baking.
pub(crate) fn omm_uv_format(dxgi: u32) -> Option<u32> {
    use clancy_shader::emit::omm_bake::UvFormat;
    if dxgi == DXGI_FORMAT_R32G32_FLOAT.0 as u32
        || dxgi == DXGI_FORMAT_R32G32B32_FLOAT.0 as u32
        || dxgi == DXGI_FORMAT_R32G32B32A32_FLOAT.0 as u32
    {
        Some(UvFormat::F32x2 as u32)
    } else if dxgi == DXGI_FORMAT_R16G16_FLOAT.0 as u32
        || dxgi == DXGI_FORMAT_R16G16B16A16_FLOAT.0 as u32
    {
        Some(UvFormat::F16x2 as u32)
    } else if dxgi == DXGI_FORMAT_R16G16_UNORM.0 as u32
        || dxgi == DXGI_FORMAT_R16G16B16A16_UNORM.0 as u32
    {
        Some(UvFormat::U16Unorm2 as u32)
    } else if dxgi == DXGI_FORMAT_R16G16_SNORM.0 as u32
        || dxgi == DXGI_FORMAT_R16G16B16A16_SNORM.0 as u32
    {
        Some(UvFormat::I16Snorm2 as u32)
    } else {
        None
    }
}

/// Unambiguous 2-component UV formats.
pub(crate) fn is_two_comp_uv(dxgi: u32) -> bool {
    dxgi == DXGI_FORMAT_R32G32_FLOAT.0 as u32
        || dxgi == DXGI_FORMAT_R16G16_FLOAT.0 as u32
        || dxgi == DXGI_FORMAT_R16G16_UNORM.0 as u32
        || dxgi == DXGI_FORMAT_R16G16_SNORM.0 as u32
}

fn collect_omm_stage_tables(t: &Translated) -> (Vec<OmmTableSlot>, bool) {
    use clancy_shader::{ResourceType, RootType, emit::EVERY_ENTRY};
    let mut slots: Vec<OmmTableSlot> = Vec::new();
    for u in &t.used {
        if u.root != RootType::Table || u.kind != ResourceType::Srv {
            continue;
        }
        let table_offset = u.table_offset_dwords / 8;
        if !slots.iter().any(|s| s.root_param == u.slot && s.table_offset == table_offset) {
            slots.push(OmmTableSlot {
                root_param: u.slot,
                table_offset,
                stride: u.stride,
            });
        }
    }
    let unknown_table = t.host.slot_views.iter().any(|&(_, entry)| entry == EVERY_ENTRY);
    let bindless = unknown_table
        || t.resource_heap
        || t.omm_meta.get().is_some_and(|m| m.resource_heap)
        || t.used.iter().any(|u| u.root == RootType::ResourceHeap)
        || !t.host.root_indexed_views.is_empty()
        || t.host.root_srvs.contains(&clancy_shader::emit::SLOT_STRIDES);
    (slots, bindless)
}

fn compute_omm_hook_from_translated(
    stages: &[&Translated],
    inputs: &[Input],
    alpha_to_coverage: bool,
    allow_all: bool,
) -> Option<OmmHookBinding> {
    use clancy_shader::{HwStage, ResourceType, RootType, emit};
    let ps_t = stages.iter().copied().find(|t| t.host.stage == HwStage::Ps)?;
    if !allow_all && !ps_t.kills && !alpha_to_coverage {
        return None;
    }
    let geom = stages
        .iter()
        .copied()
        .find(|t| t.host.stage == HwStage::Ms)
        .or_else(|| stages.iter().copied().find(|t| t.host.stage == HwStage::Vs));
    let is_mesh = geom.is_some_and(|t| t.host.stage == HwStage::Ms);
    let (ps_tables, ps_bindless) = collect_omm_stage_tables(ps_t);
    let ia_uv = inputs
        .iter()
        .filter(|i| !i.per_instance && (i.offset > 0 || i.slot > 0) && is_two_comp_uv(i.format))
        .find_map(|i| {
            omm_uv_format(i.format).map(|uv_format| OmmIaUv {
                uv_slot: i.slot,
                uv_offset: i.offset,
                uv_format,
            })
        })
        .or_else(|| {
            inputs
                .iter()
                .filter(|i| !i.per_instance && is_two_comp_uv(i.format))
                .find_map(|i| {
                    omm_uv_format(i.format).map(|uv_format| OmmIaUv {
                        uv_slot: i.slot,
                        uv_offset: i.offset,
                        uv_format,
                    })
                })
        })
        .or_else(|| {
            inputs
                .iter()
                .filter(|i| !i.per_instance && (i.offset > 0 || i.slot > 0))
                .find_map(|i| {
                    omm_uv_format(i.format).map(|uv_format| OmmIaUv {
                        uv_slot: i.slot,
                        uv_offset: i.offset,
                        uv_format,
                    })
                })
        });
    let (geom_tables, geom_root_srvs, geom_bindless) = if let Some(gt) = geom {
        let (tables, bindless) = collect_omm_stage_tables(gt);
        let is_ours = |slot: u8| {
            slot == emit::SLOT_STRIDES
                || slot == emit::SLOT_SHIFTS
                || slot == emit::SLOT_TABLES
                || slot == emit::SLOT_MEMORY
                || slot == emit::SLOT_FAULTS
        };
        let mut root_srvs: Vec<u8> = gt
            .host
            .root_srvs
            .iter()
            .copied()
            .filter(|&slot| !is_ours(slot))
            .collect();
        for u in &gt.used {
            if u.kind == ResourceType::Srv
                && u.root == RootType::Descriptor
                && !is_ours(u.slot)
                && !root_srvs.contains(&u.slot)
            {
                root_srvs.push(u.slot);
            }
        }
        (tables, root_srvs, bindless)
    } else {
        (Vec::new(), Vec::new(), false)
    };
    let geom_meta = geom.and_then(|gt| gt.omm_meta.get().and_then(|m| m.geom.clone()));
    let ps_meta = ps_t.omm_meta.get().and_then(|m| m.ps.clone());
    let is_ps_ours = |slot: u8| slot == emit::SLOT_STRIDES || slot == emit::SLOT_MEMORY;
    let mut ps_root_srvs: Vec<u8> = ps_t
        .host
        .root_srvs
        .iter()
        .copied()
        .filter(|&slot| !is_ps_ours(slot))
        .collect();
    for u in &ps_t.used {
        if u.kind == ResourceType::Srv
            && u.root == RootType::Descriptor
            && !is_ps_ours(u.slot)
            && !ps_root_srvs.contains(&u.slot)
        {
            ps_root_srvs.push(u.slot);
        }
    }
    let has_ps_source = !ps_tables.is_empty()
        || ps_bindless
        || !ps_root_srvs.is_empty()
        || !ps_t.host.root_indexed_views.is_empty()
        || ps_meta.as_ref().is_some_and(|m| {
            !m.kill_table_textures.is_empty()
                || !m.heap_slot_sources.is_empty()
                || !m.kill_srv_tables.is_empty()
        })
        || ps_t.kills
        || alpha_to_coverage;
    let has_geom_source = ia_uv.is_some()
        || !geom_tables.is_empty()
        || !geom_root_srvs.is_empty()
        || geom_bindless
        || geom_meta.as_ref().is_some_and(|m| {
            !m.stream_headers.is_empty() || !m.skinned_positions.is_empty()
        })
        || !inputs.is_empty();
    if !has_ps_source || !has_geom_source {
        return None;
    }
    Some(OmmHookBinding {
        is_mesh,
        ia_uv,
        ps_tables,
        ps_bindless,
        geom_tables,
        geom_root_srvs,
        geom_bindless,
        geom_meta,
        ps_meta,
    })
}

fn compute_omm_hook(stages: &[Stage], inputs: &[Input], alpha_to_coverage: bool) -> Option<OmmHookBinding> {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let allow_all = *ALL.get_or_init(|| {
        std::env::var_os("CLANCY_RT_OMM_ALL")
            .is_some_and(|v| v == "1")
    });
    let translated: Vec<&Translated> = stages.iter().map(Stage::translated).collect();
    let ps_active = translated
        .iter()
        .find(|t| t.host.stage == clancy_shader::HwStage::Ps)
        .is_some_and(|ps| ps.kills || alpha_to_coverage || allow_all);
    if ps_active {
        for s in stages {
            let _ = s.shader.omm_meta();
        }
    }
    compute_omm_hook_from_translated(&translated, inputs, alpha_to_coverage, allow_all)
}

/// How [`with_rect_fallback`] ended.
#[derive(Debug)]
enum Fallback<T> {
    /// Made, with the rectangle geometry stage if the `bool`.
    Made(T, bool),
    /// Its blob is on disk: not made now (`super::blobs::unless_on_disk`),
    /// and not refused.
    PassedOver,
    /// The host refused it.
    Refused(windows::core::Error),
}

/// A graphics pipeline by `make(with_gs)`: with the rectangle geometry
/// stage if `gs`, once more without it (after `retrying`) if the host
/// refused that. A creation `passed_over` says was passed over, the first
/// or the one without the geometry stage, is neither tried again nor
/// refused.
fn with_rect_fallback<T>(
    gs: bool,
    mut make: impl FnMut(bool) -> windows::core::Result<T>,
    passed_over: impl Fn() -> bool,
    retrying: impl FnOnce(),
) -> Fallback<T> {
    let made = make(gs);
    if made.is_err() && passed_over() {
        return Fallback::PassedOver;
    }
    let (made, gs) = match made {
        // (not on a lost device: without the stage it fails as well)
        Err(ref e) if gs && !super::blobs::device_lost(e.code()) => {
            retrying();
            (make(false), false)
        }
        made => (made, gs),
    };
    match made {
        Ok(pso) => Fallback::Made(pso, gs),
        Err(_) if passed_over() => Fallback::PassedOver,
        Err(e) => Fallback::Refused(e),
    }
}

/// Logs a pipeline that gets no host pipeline, once per reason.
fn refuse(reason: &'static str, shaders: &[Arc<Shader>]) -> Option<HostPipeline> {
    static SEEN: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&reason) {
        seen.push(reason);
        tracing::warn!(?shaders, "host pipeline: none for this pipeline, {reason}");
    }
    None
}

impl HostPipeline {
    /// A host pipeline for vertex and pixel shaders with the graphics
    /// state `g`, or for one compute shader. With `quad`, the quad mask
    /// variant of the graphics one (`super::quad_pipeline`).
    ///
    /// A replacement (`crate::shader_replace`) the host refuses, its code
    /// or its interface, used to cost the pipeline: its draws were dropped
    /// for the whole run. The pipeline is then made again from the
    /// programs' own translations, which the replacement stood in for.
    pub(crate) fn new(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, quad: bool) -> Option<HostPipeline> {
        let refused = std::cell::Cell::new(false);
        if let Some(made) = Self::make(shaders, g, quad, false, &refused) {
            return Some(made);
        }
        // (no translation is made again for a pipeline the host never saw)
        if !refused.get() {
            return None;
        }
        let replaced = shaders.iter().any(|s| s.translated().is_some_and(|t| t.replaced) && s.unreplaced().is_some());
        // SAFETY: a plain query of a live device.
        let healthy = host().is_some_and(|h| unsafe { h.device.GetDeviceRemovedReason() }.is_ok());
        if !retry_unreplaced(refused.get(), replaced, healthy) {
            return None;
        }
        tracing::warn!(?shaders, "host pipeline: refused with a shader replacement, made again from the translations");
        let made = Self::make(shaders, g, quad, true, &std::cell::Cell::new(false));
        if made.is_none() {
            tracing::warn!(?shaders, "host pipeline: refused from the translations as well");
        }
        made
    }

    /// [`HostPipeline::new`]'s pipeline, with `unreplaced` from the
    /// translations of replaced programs; `refused` is set when the host
    /// refused its root signature or the pipeline.
    fn make(
        shaders: &[Arc<Shader>],
        g: Option<&GraphicsState>,
        quad: bool,
        unreplaced: bool,
        refused: &std::cell::Cell<bool>,
    ) -> Option<HostPipeline> {
        let _zone = clancy_tracy::zone!("host pipeline", "{shaders:?}");
        // For the report when the host device is removed: what this thread
        // has on disk from here on.
        super::blobs::label(format!("{shaders:?}"));
        let find = |stage| shaders.iter().find(|s| s.stage == stage);
        let compute = match shaders {
            [cs] if cs.stage == "compute" => Some(cs),
            _ => None,
        };
        if compute.is_none()
            && shaders
                .iter()
                .any(|s| !matches!(s.stage, "vertex" | "pixel" | "mesh"))
        {
            return refuse(
                "only vertex, mesh, pixel and compute stages are translated",
                shaders,
            );
        }
        let mesh = find("mesh");
        // Whether a stage runs its program's own translation: on the second
        // attempt, for a replaced program (a quad mask variant never is).
        let unreplaced_of = |s: &Shader, quad: bool| unreplaced && !quad && s.translated().is_some_and(|t| t.replaced);
        if quad && compute.is_some() {
            return refuse("a quad mask variant of a compute pipeline", shaders);
        }
        // The variant's pixel stage where the pipeline has none.
        let quad_stage = match (quad, find("pixel"), mesh.or(find("vertex"))) {
            (true, None, Some(first)) => Some(super::quad_mask_stage(first, unreplaced_of(first, false))?),
            _ => None,
        };
        // Each stage, and whether it runs its program's quad mask variant.
        let stages = if let Some(cs) = compute {
            vec![(cs, D3D12_SHADER_VISIBILITY_ALL, false)]
        } else {
            let first = match (mesh, find("vertex")) {
                (Some(ms), _) => (ms, D3D12_SHADER_VISIBILITY_MESH, false),
                (None, Some(vs)) => (vs, D3D12_SHADER_VISIBILITY_VERTEX, false),
                (None, None) => return refuse("no vertex or mesh shader", shaders),
            };
            let mut stages = vec![first];
            stages.extend(find("pixel").map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, quad)));
            stages.extend(quad_stage.as_ref().map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, false)));
            stages
        };
        if mesh.is_some() && !host()?.mesh_shaders() {
            return refuse("the host GPU has no mesh shaders (or no shader model 6.6)", shaders);
        }
        for &(s, _, quad) in &stages {
            stage_translation(s, quad, unreplaced_of(s, quad))?;
        }
        let host = host()?;

        // The root signature the translated shaders' bindings define.
        let mut params: Vec<D3D12_ROOT_PARAMETER1> = Vec::new();
        // The ranges table parameters point at, alive until the root
        // signature is made.
        let mut ranges: Vec<Box<D3D12_DESCRIPTOR_RANGE1>> = Vec::new();
        let mut samplers = Vec::new();
        let mut bound = Vec::new();
        // Where the driver keeps the static samplers (`super::samplers`).
        let mut places = Vec::new();
        for &(shader, visibility, quad) in &stages {
            let unreplaced = unreplaced_of(shader, quad);
            let translated = stage_translation(shader, quad, unreplaced)?;
            let t = &translated.host;
            let mut stage = Stage {
                shader: shader.clone(),
                user_data: None,
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                walks_listed: !t.root_srvs.iter().any(|&s| clancy_shader::emit::sites::is_rtas_slot(s))
                    && u64::from_str_radix(&shader.hash, 16).is_ok_and(clancy_shader::emit::sites::listed),
                // (the replacement's: not when its program's own code runs)
                heap_structures: !unreplaced && crate::shader_replace::heap_structures(&shader.hash),
                quad,
                unreplaced,
                plan: Plan::of(translated),
            };
            let dwords = t.user_data_dwords();
            if dwords > 0 {
                stage.user_data = Some((params.len() as u32, dwords));
                params.push(D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: USER_DATA_SPACE,
                            Num32BitValues: dwords,
                        },
                    },
                    ShaderVisibility: visibility,
                });
            }
            for (slots, kind, out) in [
                (
                    &t.root_cbvs,
                    D3D12_ROOT_PARAMETER_TYPE_CBV,
                    &mut stage.root_cbvs,
                ),
                (
                    &t.root_srvs,
                    D3D12_ROOT_PARAMETER_TYPE_SRV,
                    &mut stage.root_srvs,
                ),
                (
                    &t.root_uavs,
                    D3D12_ROOT_PARAMETER_TYPE_UAV,
                    &mut stage.root_uavs,
                ),
            ] {
                for &slot in slots {
                    let uav = kind == D3D12_ROOT_PARAMETER_TYPE_UAV;
                    // A one-view table: the title's root UAVs, a view of
                    // the buffer's host copy whose size bounds the shader's
                    // writes, and our table lists (`SLOT_TABLES`), which the
                    // view of the scratch chunk bounds. Everything else is a
                    // root descriptor: the title's root SRVs and constant
                    // views, at their bytes in the host copy
                    // (`crate::draw`), and ours (the tables of strides and
                    // of raw view shifts, the directory of title memory by
                    // address and its fault notes, ray tracing's).
                    let tabled = if uav {
                        !(slot == clancy_shader::emit::SLOT_FAULTS
                            || slot == clancy_shader::emit::sites::SLOT_RT_COUNTS
                            || crate::rt::is_positions_slot(slot))
                    } else {
                        kind == D3D12_ROOT_PARAMETER_TYPE_SRV && slot == clancy_shader::emit::SLOT_TABLES
                    };
                    if tabled {
                        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                            RangeType: if uav {
                                D3D12_DESCRIPTOR_RANGE_TYPE_UAV
                            } else {
                                D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                            },
                            NumDescriptors: 1,
                            BaseShaderRegister: u32::from(slot),
                            RegisterSpace: ROOT_CBV_SPACE,
                            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                                | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                            OffsetInDescriptorsFromTableStart: 0,
                        }));
                        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
                        out.push((slot, params.len() as u32));
                        params.push(D3D12_ROOT_PARAMETER1 {
                            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                                    NumDescriptorRanges: 1,
                                    pDescriptorRanges: range,
                                },
                            },
                            ShaderVisibility: visibility,
                        });
                        continue;
                    }
                    out.push((slot, params.len() as u32));
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: kind,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                ShaderRegister: u32::from(slot),
                                RegisterSpace: ROOT_CBV_SPACE,
                                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                            },
                        },
                        ShaderVisibility: visibility,
                    });
                }
            }
            places.extend(super::samplers::places(&host.device, &t.static_samplers));
            for (n, s) in t.static_samplers.iter().enumerate() {
                samplers.push(D3D12_STATIC_SAMPLER_DESC {
                    Filter: D3D12_FILTER(s.filter as i32),
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                    MipLODBias: s.mip_lod_bias,
                    MaxAnisotropy: s.max_anisotropy,
                    ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                    BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                    MinLOD: s.min_lod,
                    MaxLOD: s.max_lod,
                    ShaderRegister: n as u32,
                    RegisterSpace: SAMPLER_SPACE,
                    ShaderVisibility: visibility,
                });
            }
            bound.push(stage);
        }
        let (root, mut root_blob) = match root_signature(&host.device, &params, &samplers, compute.is_some()) {
            Ok(root) => root,
            Err(e) => {
                tracing::warn!(error = %e, ?shaders, "host root signature: refused");
                refused.set(true);
                return None;
            }
        };
        // Only names the cached blobs from here on.
        root_blob.extend(places);
        let code = |i: usize| {
            bound.get(i).map(Stage::translated).map_or(
                D3D12_SHADER_BYTECODE::default(),
                |t| D3D12_SHADER_BYTECODE {
                    pShaderBytecode: t.host.dxil.as_ptr().cast(),
                    BytecodeLength: t.host.dxil.len(),
                },
            )
        };
        // The same code as bytes for the pipeline's name on disk, borrowed
        // (a stage's DXIL runs to hundreds of kilobytes).
        let dxil = |i: usize| code_slice(bound.get(i).map(Stage::translated));
        if compute.is_some() {
            let wants_omm = crate::rt_hw::omm_pipelines()
                && (bound[0].plan.structures || bound[0].heap_structures);
            let make_pso = |flags: D3D12_PIPELINE_STATE_FLAGS, tag: &str| {
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    // SAFETY: a borrowed pointer the description never releases.
                    pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                    CS: code(0),
                    Flags: flags,
                    ..Default::default()
                };
                let name = super::blobs::name("compute", &root_blob, &[dxil(0)], tag);
                // Before the host compiles it: a crash in the driver's compiler
                // leaves this line without the "made" line after it.
                tracing::trace!(?shaders, "host pipeline: creating");
                super::blobs::pipeline(
                    &host.device,
                    &name,
                    "compute",
                    // SAFETY: the description points at live data; the cached
                    // blob outlives the call.
                    |cached| unsafe {
                        host.device.CreateComputePipelineState(&*with_cached(&desc, cached, |d, c| d.CachedPSO = c))
                    },
                )
            };
            let omm_flag = D3D12_PIPELINE_STATE_FLAGS(
                clancy_shader::emit::omm::d3d12::PIPELINE_FLAG_RAYQUERY_ALLOW_OMM_PRE_SM69,
            );
            let mut made = if wants_omm {
                make_pso(omm_flag, "omm")
            } else {
                make_pso(D3D12_PIPELINE_STATE_FLAG_NONE, "")
            };
            if wants_omm
                && let Err(ref e) = made
                && e.code() == windows::Win32::Foundation::E_INVALIDARG
            {
                static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(
                        error = %e,
                        "D3D12 refused RAYQUERY_ALLOW_OMM_PRE_SM69 (0x80) — Agility SDK 1.620 D3D12Core.dll missing or older; retrying compute pipelines without OMM flag"
                    );
                }
                made = make_pso(D3D12_PIPELINE_STATE_FLAG_NONE, "");
            }
            let pso = match made {
                Ok(pso) => pso,
                Err(_) if super::blobs::passed_over() => return None,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                    host.log_messages();
                    refused.set(true);
                    return None;
                }
            };
            tracing::trace!(?shaders, "host pipeline: made");
            crate::host::name(&pso, || format!("{shaders:?}"));
            return Some(HostPipeline {
                compute: true,
                mesh: false,
                pso,
                root,
                stages: bound,
                name: format!("{shaders:?}").into(),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                state: String::new(),
                samples: 1,
                sample_mask: u32::MAX,
                quad_stage: false,
                card_name: std::sync::OnceLock::new(),
                omm_hook: None,
                omm_tries: std::sync::atomic::AtomicU32::new(0),
                omm_regs: std::sync::atomic::AtomicU32::new(0),
                omm_giveup_frame: std::sync::atomic::AtomicU32::new(0),
            });
        }
        let Some(g) = g else {
            return refuse("graphics state not kept (plain description)", shaders);
        };
        let depth_bounds = if g.depth_bounds {
            if host.depth_bounds() {
                true
            } else {
                static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                if SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4 {
                    tracing::warn!(
                        "depth bounds test: a pipeline enables it and the host GPU does not support it, its draws pass \
                         at every depth"
                    );
                }
                false
            }
        } else {
            false
        };
        // The variant's sample mask: all enabled, the quad mask in its place.
        let sample_mask = if quad { u32::MAX } else { g.sample_mask };
        let state = if quad { format!("{} quad mask", g.describe()) } else { g.describe() };
        let wants_omm_gfx = crate::rt_hw::omm_pipelines()
            && bound.iter().any(|s| s.plan.structures || s.heap_structures);
        let omm_flag = D3D12_PIPELINE_STATE_FLAGS(
            clancy_shader::emit::omm::d3d12::PIPELINE_FLAG_RAYQUERY_ALLOW_OMM_PRE_SM69,
        );
        if mesh.is_some() {
            // "triangles": the stream names its topology (`mesh_pipeline`).
            let mesh_state = |omm: bool| {
                if !omm {
                    state.clone()
                } else if state.is_empty() {
                    "omm".to_owned()
                } else {
                    format!("{state} omm")
                }
            };
            let (linked_ms, linked_ps): (Option<clancy_shader::emit::HostShader>, Option<clancy_shader::emit::HostShader>) =
                (|| {
                    if !clancy_shader::emit::mesh_link_enabled()
                        || quad_stage.is_some()
                        || bound.iter().any(|s| s.translated().replaced)
                    {
                        return (None, None);
                    }
                    let ms_dxil = dxil(0);
                    let ps_opt = (!dxil(1).is_empty()).then_some(dxil(1));
                    let over_limit = clancy_shader::emit::mesh_requires_link(ms_dxil).unwrap_or(false);
                    let prunable = if clancy_shader::emit::mesh_link_limit_only() {
                        false
                    } else {
                        clancy_shader::emit::mesh_prunable(ms_dxil, ps_opt).unwrap_or(false)
                    };
                    if !over_limit && !prunable {
                        return (None, None);
                    }
                    let linked_ps = if let Some(&(ps, _, quad_ps)) = stages.get(1) {
                        match crate::shader_cache::linked_shader(
                            ps.container(),
                            crate::shader_cache::MeshLink::Pixel { masked: quad_ps },
                        ) {
                            Ok(host) => Some(host),
                            Err(e) => {
                                tracing::warn!(
                                    hash = %ps.hash,
                                    error = %e,
                                    "mesh link: pixel stage linking failed, falling back to unlinked pipeline"
                                );
                                return (None, None);
                            }
                        }
                    } else {
                        None
                    };
                    let ps_sig = match linked_ps.as_ref() {
                        Some(p) => match clancy_shader::emit::pixel_signature_key(&p.dxil) {
                            Ok(sig) => Some(sig),
                            Err(e) => {
                                tracing::warn!(
                                    hash = %stages[0].0.hash,
                                    error = %e,
                                    "mesh link: pixel ISG1 parse failed, falling back to unlinked pipeline"
                                );
                                return (None, None);
                            }
                        },
                        None => None,
                    };
                    match crate::shader_cache::linked_shader(
                        stages[0].0.container(),
                        crate::shader_cache::MeshLink::Mesh(ps_sig.as_deref()),
                    ) {
                        Ok(ms_host) => (Some(ms_host), linked_ps),
                        Err(e) => {
                            tracing::warn!(
                                hash = %stages[0].0.hash,
                                error = %e,
                                "mesh link: mesh stage linking failed, falling back to unlinked pipeline"
                            );
                            (None, None)
                        }
                    }
                })();
            let (ms_dxil, ps_dxil) = match (&linked_ms, &linked_ps) {
                (Some(ms), _) => (
                    ms.dxil.as_slice(),
                    linked_ps.as_ref().map_or(&[][..], |p| p.dxil.as_slice()),
                ),
                _ => (dxil(0), dxil(1)),
            };
            let to_bytecode = |bytes: &[u8]| {
                if bytes.is_empty() {
                    D3D12_SHADER_BYTECODE::default()
                } else {
                    D3D12_SHADER_BYTECODE {
                        pShaderBytecode: bytes.as_ptr().cast(),
                        BytecodeLength: bytes.len(),
                    }
                }
            };
            let try_mesh_pso = |ms_bytes: &[u8], ps_bytes: &[u8]| {
                let omm_name = super::blobs::name("mesh triangles", &root_blob, &[ms_bytes, ps_bytes], &mesh_state(wants_omm_gfx));
                // Before the host compiles it: a crash in the driver's compiler
                // leaves this line without the "made" line after it.
                tracing::trace!(?shaders, "host pipeline: creating");
                let initial_flags = if wants_omm_gfx { omm_flag } else { D3D12_PIPELINE_STATE_FLAG_NONE };
                let mut made = mesh_pipeline(
                    &host.device,
                    &root,
                    to_bytecode(ms_bytes),
                    to_bytecode(ps_bytes),
                    g,
                    sample_mask,
                    depth_bounds,
                    initial_flags,
                    &omm_name,
                );
                if wants_omm_gfx
                    && let Err(ref e) = made
                    && e.code() == windows::Win32::Foundation::E_INVALIDARG
                {
                    warn_omm_flag_unsupported(e);
                    let plain_name = super::blobs::name("mesh triangles", &root_blob, &[ms_bytes, ps_bytes], &state);
                    made = mesh_pipeline(
                        &host.device,
                        &root,
                        to_bytecode(ms_bytes),
                        to_bytecode(ps_bytes),
                        g,
                        sample_mask,
                        depth_bounds,
                        D3D12_PIPELINE_STATE_FLAG_NONE,
                        &plain_name,
                    );
                }
                made
            };
            let linked_pair = linked_ms.as_ref().map(|_| (ms_dxil, ps_dxil));
            let made = make_mesh_pso_with_fallback(
                linked_pair,
                (dxil(0), dxil(1)),
                &stages[0].0.hash,
                super::blobs::passed_over,
                try_mesh_pso,
            );
            let pso = match made {
                Ok(pso) => pso,
                // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
                Err(_) if super::blobs::passed_over() => return None,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "host mesh pipeline: refused");
                    host.log_messages();
                    refused.set(true);
                    return None;
                }
            };
            tracing::trace!(?shaders, "host mesh pipeline: made");
            crate::host::name(&pso, || format!("{shaders:?}"));
            let omm_hook = compute_omm_hook(&bound, &[], g.blend.AlphaToCoverageEnable.as_bool());
            return Some(HostPipeline {
                compute: false,
                mesh: true,
                pso,
                root,
                stages: bound,
                name: format!("{shaders:?}").into(),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                state: String::new(),
                samples: g.samples.Count.max(1),
                sample_mask: g.sample_mask,
                quad_stage: quad_stage.is_some(),
                card_name: std::sync::OnceLock::new(),
                omm_hook,
                omm_tries: std::sync::atomic::AtomicU32::new(0),
                omm_regs: std::sync::atomic::AtomicU32::new(0),
                omm_giveup_frame: std::sync::atomic::AtomicU32::new(0),
            });
        }

        // A pipeline the title makes for rectangles gets a geometry stage
        // that completes each one from the three vertices the vertex
        // shader made. Without it (refused here or by the host) the draws
        // fall back on what `draw` does for rectangles.
        let mut rect_gs = None;
        if g.topology.0 == RECTANGLES {
            let ps = bound.get(1).map(Stage::translated);
            let vs = &bound[0].translated().host.dxil;
            match clancy_shader::emit::rect_list_gs(vs, ps.map(|t| &t.host.dxil[..])) {
                Ok(gs) => rect_gs = Some(gs),
                Err(e) => tracing::warn!(error = %e, ?shaders, "rectangle geometry stage: not made, the draws fall back"),
            }
        }
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed pointer the description never releases.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            VS: code(0),
            PS: code(1),
            GS: rect_gs.as_ref().map_or(D3D12_SHADER_BYTECODE::default(), |gs| {
                D3D12_SHADER_BYTECODE {
                    pShaderBytecode: gs.as_ptr().cast(),
                    BytecodeLength: gs.len(),
                }
            }),
            BlendState: host_blend(&g.blend, &g.targets),
            SampleMask: sample_mask,
            RasterizerState: g.rasterizer,
            DepthStencilState: g.depth,
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: g.inputs.as_ptr(),
                NumElements: g.inputs.len() as u32,
            },
            IBStripCutValue: g.strip_cut,
            // The console's rectangle and quad types draw as triangles on
            // the host (see `draw`).
            PrimitiveTopologyType: match g.topology.0 {
                RECTANGLES | QUADS => D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                _ => g.topology,
            },
            NumRenderTargets: g.targets.NumRenderTargets,
            RTVFormats: g.targets.RTFormats,
            DSVFormat: g.depth_format,
            SampleDesc: g.samples,
            ..Default::default()
        };
        // A pipeline with the geometry stage has a name of its own on
        // disk; the others keep theirs.
        let gfx_state = |omm: bool| {
            if !omm {
                state.clone()
            } else if state.is_empty() {
                "omm".to_owned()
            } else {
                format!("{state} omm")
            }
        };
        let name = |gs: Option<&Vec<u8>>, omm: bool| {
            let s = gfx_state(omm);
            match gs {
                Some(gs) => super::blobs::name("graphics rectangles", &root_blob, &[dxil(0), dxil(1), &gs[..]], &s),
                None => super::blobs::name("graphics", &root_blob, &[dxil(0), dxil(1)], &s),
            }
        };
        let make = |desc: &mut D3D12_GRAPHICS_PIPELINE_STATE_DESC, gs_slice: Option<&Vec<u8>>| {
            let make_with_flags = |desc: &mut D3D12_GRAPHICS_PIPELINE_STATE_DESC, flags: D3D12_PIPELINE_STATE_FLAGS, n: &str| {
                desc.Flags = flags;
                if depth_bounds {
                    return graphics_depth_bounds_pipeline(&host.device, &root, desc, g.depth1(), n);
                }
                super::blobs::pipeline(
                    &host.device,
                    n,
                    "graphics",
                    // SAFETY: the description points at live data; the cached
                    // blob outlives the call.
                    |cached| unsafe {
                        host.device.CreateGraphicsPipelineState(&*with_cached(desc, cached, |d, c| d.CachedPSO = c))
                    },
                )
            };
            let initial_flags = if wants_omm_gfx { omm_flag } else { D3D12_PIPELINE_STATE_FLAG_NONE };
            let res = make_with_flags(desc, initial_flags, &name(gs_slice, wants_omm_gfx));
            if wants_omm_gfx
                && let Err(ref e) = res
                && e.code() == windows::Win32::Foundation::E_INVALIDARG
            {
                warn_omm_flag_unsupported(e);
                return make_with_flags(desc, D3D12_PIPELINE_STATE_FLAG_NONE, &name(gs_slice, false));
            }
            res
        };
        // Before the host compiles it: a crash in the driver's compiler
        // leaves this line without the "made" line after it.
        tracing::trace!(?shaders, "host pipeline: creating");
        let made = with_rect_fallback(
            rect_gs.is_some(),
            |with_gs| {
                if !with_gs {
                    desc.GS = D3D12_SHADER_BYTECODE::default();
                }
                make(&mut desc, rect_gs.as_ref().filter(|_| with_gs))
            },
            super::blobs::passed_over,
            || {
                tracing::warn!(?shaders, "host pipeline: refused with the rectangle geometry stage, made again without it");
                host.log_messages();
            },
        );
        let pso = match made {
            Fallback::Made(pso, with_gs) => {
                if !with_gs {
                    rect_gs = None;
                }
                pso
            }
            // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
            Fallback::PassedOver => return None,
            Fallback::Refused(e) => {
                tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                host.log_messages();
                refused.set(true);
                return None;
            }
        };
        tracing::trace!(?shaders, "host pipeline: made");
        crate::host::name(&pso, || format!("{shaders:?}"));
        tracing::trace!(
            ?shaders,
            depth = ?g.depth,
            depth_bounds,
            dsv = g.depth_format.0,
            targets = ?&g.targets.RTFormats[..g.targets.NumRenderTargets.min(8) as usize],
            blend = ?g.blend.RenderTarget[0],
            cull = g.rasterizer.CullMode.0,
            "host pipeline: graphics state"
        );
        let gfx_inputs = g.elements();
        let omm_hook = compute_omm_hook(&bound, &gfx_inputs, g.blend.AlphaToCoverageEnable.as_bool());
        Some(HostPipeline {
            compute: false,
            mesh: false,
            pso,
            root,
            stages: bound,
            name: format!("{shaders:?}").into(),
            slots: g.slots(),
            inputs: gfx_inputs,
            rects: rect_gs.is_some(),
            samples: g.samples.Count.max(1),
            sample_mask: g.sample_mask,
            quad_stage: quad_stage.is_some(),
            card_name: std::sync::OnceLock::new(),
            omm_hook,
            omm_tries: std::sync::atomic::AtomicU32::new(0),
            omm_regs: std::sync::atomic::AtomicU32::new(0),
            omm_giveup_frame: std::sync::atomic::AtomicU32::new(0),
            state: {
                let (d, r, b) = (&g.depth, &g.rasterizer, &g.blend.RenderTarget[0]);
                let face = |f: &D3D12_DEPTH_STENCILOP_DESC| {
                    format!(
                        "fail {} depth-fail {} pass {} func {}",
                        f.StencilFailOp.0, f.StencilDepthFailOp.0, f.StencilPassOp.0, f.StencilFunc.0
                    )
                };
                let bounds = if depth_bounds { " bounds true" } else { "" };
                format!(
                    "depth {} write {} func {}{bounds}; stencil {} read {:#x} write {:#x} front [{}] back [{}]; cull {} front-ccw {}; blend {} src {} dst {} op {} mask {:#x}",
                    d.DepthEnable.as_bool(),
                    d.DepthWriteMask.0,
                    d.DepthFunc.0,
                    d.StencilEnable.as_bool(),
                    d.StencilReadMask,
                    d.StencilWriteMask,
                    face(&d.FrontFace),
                    face(&d.BackFace),
                    r.CullMode.0,
                    r.FrontCounterClockwise.as_bool(),
                    b.BlendEnable.as_bool(),
                    b.SrcBlend.0,
                    b.DestBlend.0,
                    b.BlendOp.0,
                    b.RenderTargetWriteMask
                )
            },
        })
    }
}

/// The host's cached pipeline in `cached` (none: an empty one), as a
/// description or a stream gives it at creation (`pipeline::blobs`).
fn cached_pso(cached: Option<&[u8]>) -> D3D12_CACHED_PIPELINE_STATE {
    cached.map_or(D3D12_CACHED_PIPELINE_STATE::default(), |bytes| D3D12_CACHED_PIPELINE_STATE {
        pCachedBlob: bytes.as_ptr().cast(),
        CachedBlobSizeInBytes: bytes.len(),
    })
}

/// A copy of `desc` with `cached` set in it by `set` (`pipeline::blobs`).
/// Bit for bit, and never dropped: the description's root signature is a
/// borrowed pointer that neither copy releases.
fn with_cached<D>(
    desc: &D,
    cached: Option<&[u8]>,
    set: impl FnOnce(&mut D, D3D12_CACHED_PIPELINE_STATE),
) -> std::mem::ManuallyDrop<D> {
    // SAFETY: a plain description; the copy is never dropped (above).
    let mut copy = std::mem::ManuallyDrop::new(unsafe { std::ptr::read(desc) });
    set(&mut copy, cached_pso(cached));
    copy
}

fn warn_omm_flag_unsupported(e: &windows::core::Error) {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!(
            error = %e,
            "D3D12 refused RAYQUERY_ALLOW_OMM_PRE_SM69 (0x80) — Agility SDK 1.620 D3D12Core.dll missing or older; retrying graphics/mesh pipelines without OMM flag"
        );
    }
}

/// Appends a `FLAGS` subobject to a pipeline-state stream when non-empty.
fn stream_pipeline_flagged<S>(
    device: &ID3D12Device,
    stream: &mut S,
    flags: D3D12_PIPELINE_STATE_FLAGS,
    name: &str,
    kind: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    if flags == D3D12_PIPELINE_STATE_FLAG_NONE {
        return stream_pipeline(device, stream, name, kind);
    }
    #[repr(C)]
    struct WithFlags<S> {
        base: std::mem::ManuallyDrop<S>,
        flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
    }
    let mut with = WithFlags {
        // SAFETY: `stream` holds plain subobjects with borrowed pointers, copied once for the call.
        base: std::mem::ManuallyDrop::new(unsafe { std::ptr::read(stream) }),
        flags: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, flags),
    };
    stream_pipeline(device, &mut with, name, kind)
}

/// A stream subobject: its type, then its description, pointer-aligned.
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

fn stream_pipeline<S>(
    device: &ID3D12Device,
    stream: &mut S,
    name: &str,
    kind: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    /// The stream with a cached pipeline after its subobjects
    /// (`pipeline::blobs`).
    #[repr(C)]
    struct Cached<S> {
        stream: std::mem::ManuallyDrop<S>,
        cached: Sub<D3D12_CACHED_PIPELINE_STATE>,
    }
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<S>(),
        pPipelineStateSubobjectStream: std::ptr::from_mut(stream).cast(),
    };
    let cast;
    let device2 = match device2(device) {
        Some(device) => device,
        None => {
            cast = device.cast::<ID3D12Device2>()?;
            &cast
        }
    };
    super::blobs::pipeline(
        device,
        name,
        kind,
        |cached| match cached {
            // SAFETY: the stream holds whole subobjects pointing at live data.
            None => unsafe { device2.CreatePipelineState(&desc) },
            Some(_) => {
                let mut with = Cached {
                    // SAFETY: subobjects of plain data and borrowed
                    // pointers, copied bit for bit and never dropped.
                    stream: std::mem::ManuallyDrop::new(unsafe { std::ptr::read(&*stream) }),
                    cached: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CACHED_PSO, cached_pso(cached)),
                };
                let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                    SizeInBytes: size_of::<Cached<S>>(),
                    pPipelineStateSubobjectStream: std::ptr::from_mut(&mut with).cast(),
                };
                // SAFETY: as above; the cached blob outlives the call.
                unsafe { device2.CreatePipelineState(&desc) }
            }
        },
    )
}

/// The host device's `ID3D12Device2`, asked of it once rather than at each
/// stream pipeline (mesh pipelines and those with the depth bounds test).
/// Shared between threads: D3D12 devices are free-threaded (as `make`'s
/// `Pending` relies on), and the binding marks the interface `Send + Sync`.
struct Device2(ID3D12Device2);

/// The `ID3D12Device2` of `device` if it is the device the first stream
/// pipeline was made on and has one; `None` for any other (a test's second
/// device), whose caller asks it afresh. The kept interface holds a
/// reference on that device, so its address is never reused by another.
fn device2(device: &ID3D12Device) -> Option<&'static ID3D12Device2> {
    use windows::core::Interface;
    static DEVICE2: OnceLock<(usize, Option<Device2>)> = OnceLock::new();
    let raw = device.as_raw() as usize;
    let (saved, device2) = DEVICE2.get_or_init(|| (raw, device.cast::<ID3D12Device2>().ok().map(Device2)));
    if *saved == raw { device2.as_ref().map(|d| &d.0) } else { None }
}

/// A graphics pipeline enabling the depth bounds test: `D3D12_GRAPHICS_PIPELINE_STATE_DESC`
/// has no field for `DepthBoundsTestEnable`, so it is created and loaded as a
/// pipeline-state stream with `DEPTH_STENCIL1`.
fn graphics_depth_bounds_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    d: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC1,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        vs: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
        input: Sub<D3D12_INPUT_LAYOUT_DESC>,
        strip_cut: Sub<D3D12_INDEX_BUFFER_STRIP_CUT_VALUE>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
    }
    #[repr(C)]
    struct StreamGs {
        base: Stream,
        gs: Sub<D3D12_SHADER_BYTECODE>,
    }
    let targets = D3D12_RT_FORMAT_ARRAY {
        RTFormats: d.RTVFormats,
        NumRenderTargets: d.NumRenderTargets,
    };
    let base = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        vs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, d.VS),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, d.PS),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, d.BlendState),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, d.SampleMask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, d.RasterizerState),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        input: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, d.InputLayout),
        strip_cut: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE, d.IBStripCutValue),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, d.PrimitiveTopologyType),
        targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, targets),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, d.DSVFormat),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, d.SampleDesc),
    };
    if d.GS.pShaderBytecode.is_null() {
        let mut stream = base;
        stream_pipeline_flagged(device, &mut stream, d.Flags, name, "graphics")
    } else {
        let mut stream = StreamGs {
            base,
            gs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, d.GS),
        };
        stream_pipeline_flagged(device, &mut stream, d.Flags, name, "graphics")
    }
}

/// A mesh pipeline from the title's graphics state: the pipeline-state
/// stream form (no input layout).
///
/// The stream names a triangle topology, which D3D12 does not need for a
/// mesh shader but the debug layer wants to agree with the shader (1323).
/// The translation makes triangle mesh shaders only (`mesh_prologue`
/// refuses others).
/// Attempts linked mesh PSO creation and retries once with unlinked bytecode
/// only when a real creation error occurred (`!passed_over()`), never when
/// warming skipped an already-cached PSO via `blobs::unless_on_disk` (`E_ABORT`).
fn make_mesh_pso_with_fallback<T, E>(
    linked: Option<(&[u8], &[u8])>,
    unlinked: (&[u8], &[u8]),
    hash: &str,
    passed_over: impl Fn() -> bool,
    mut try_pso: impl FnMut(&[u8], &[u8]) -> Result<T, E>,
) -> Result<T, E>
where
    E: std::fmt::Display,
{
    match linked {
        Some((ms, ps)) => {
            let made = try_pso(ms, ps);
            if !passed_over()
                && let Err(ref e) = made
            {
                tracing::warn!(
                    hash = %hash,
                    error = %e,
                    "mesh link: linked PSO failed, retrying unlinked pipeline"
                );
                return try_pso(unlinked.0, unlinked.1);
            }
            made
        }
        None => try_pso(unlinked.0, unlinked.1),
    }
}

// The graphics pipeline's inputs as the caller holds them.
#[allow(clippy::too_many_arguments)]
fn mesh_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    ms: D3D12_SHADER_BYTECODE,
    ps: D3D12_SHADER_BYTECODE,
    g: &GraphicsState,
    sample_mask: u32,
    depth_bounds: bool,
    flags: D3D12_PIPELINE_STATE_FLAGS,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream<D> {
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    }
    let build = |depth: Sub<_>| {
        let mut stream = Stream {
            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host_blend(&g.blend, &g.targets)),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
            depth,
            targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
            dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline_flagged(device, &mut stream, flags, name, "mesh")
    };
    if depth_bounds {
        let mut stream = Stream {
            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host_blend(&g.blend, &g.targets)),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
            depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, g.depth1()),
            targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
            dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline_flagged(device, &mut stream, flags, name, "mesh")
    } else {
        build(Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, g.depth))
    }
}

/// The bytes of a stage's shader code, borrowed from its translation (none
/// for an absent stage): what [`HostPipeline::new`]'s `code` points the
/// description at.
fn code_slice(t: Option<&Translated>) -> &[u8] {
    t.map_or(&[], |t| &t.host.dxil[..])
}

fn root_signature(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER1],
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
    compute: bool,
) -> windows::core::Result<(ID3D12RootSignature, Vec<u8>)> {
    let input = if compute {
        D3D12_ROOT_SIGNATURE_FLAG_NONE
    } else {
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT
    };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: input
                    | D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
            },
        },
    };
    // SAFETY: the description points at live arrays; the blob is read in
    // full before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if let Err(e) = D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)) {
            if let Some(error) = error {
                let text = std::slice::from_raw_parts(
                    error.GetBufferPointer().cast::<u8>(),
                    error.GetBufferSize(),
                );
                tracing::warn!("host root signature: not serialized: {}", String::from_utf8_lossy(text));
            }
            return Err(e);
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        Ok((cached_root(device, bytes)?, bytes.to_vec()))
    }
}

/// A root signature shared by every host pipeline whose serialized root
/// signature is the same. Made once, never changed after, and only read:
/// D3D12 root signatures are free-threaded immutable objects (as `make`'s
/// `Pending` relies on), and the binding marks the interface `Send + Sync`.
struct SharedRoot(ID3D12RootSignature);

/// The root signature `device` makes of the serialized `bytes`, made once
/// per device and bytes: many title pipelines translate to the same few
/// root signatures, and the host makes each anew otherwise. A failure is
/// not kept. Keyed by the device's address as well, so a second device (a
/// test's) never gets the first one's; the host itself makes one device for
/// the run (`crate::host::host`).
///
/// Keying by the raw address is sound although the map holds no reference
/// to the device itself: every root signature kept under an address is a
/// child of that device, and a D3D12 device child holds a reference on the
/// device that made it (`ID3D12DeviceChild::GetDevice` hands it back). The
/// entries are never removed, so a device with an entry here stays alive
/// for the process, and its address can never be freed and reused by
/// another device that would then be served the first one's root signatures.
fn cached_root(device: &ID3D12Device, bytes: &[u8]) -> windows::core::Result<ID3D12RootSignature> {
    use windows::core::Interface;
    type Roots = HashMap<usize, HashMap<Vec<u8>, SharedRoot>>;
    static ROOTS: LazyLock<RwLock<Roots>> = LazyLock::new(Default::default);
    let raw = device.as_raw() as usize;
    if let Some(root) = ROOTS.read().unwrap_or_else(|e| e.into_inner()).get(&raw).and_then(|roots| roots.get(bytes)) {
        return Ok(root.0.clone());
    }
    // Made outside the lock: the driver may take a while.
    // SAFETY: `bytes` is a whole serialized root signature.
    let made: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, bytes)? };
    let mut roots = ROOTS.write().unwrap_or_else(|e| e.into_inner());
    // Another thread may have made the same one meanwhile: every caller
    // takes the one kept first.
    let kept = roots.entry(raw).or_default().entry(bytes.to_vec()).or_insert(SharedRoot(made));
    Ok(kept.0.clone())
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn borrowed_code_names_blobs_as_copied_code_did() {
        let vs: Vec<u8> = (0..4096u32).map(|i| (i * 31 % 251) as u8).collect();
        let ps: Vec<u8> = (0..777u32).map(|i| (i * 7 % 13) as u8).collect();
        // The copies the names were made of before: a stage's bytes out of
        // its description, none for an absent stage.
        let copied = |code: Option<&[u8]>| -> Vec<u8> {
            let desc = code.map_or(D3D12_SHADER_BYTECODE::default(), |c| D3D12_SHADER_BYTECODE {
                pShaderBytecode: c.as_ptr().cast(),
                BytecodeLength: c.len(),
            });
            if desc.pShaderBytecode.is_null() {
                return Vec::new();
            }
            // SAFETY: points at `code`, alive here.
            unsafe { std::slice::from_raw_parts(desc.pShaderBytecode.cast::<u8>(), desc.BytecodeLength) }.to_vec()
        };
        let root = [9u8, 8, 7];
        let gs = [5u8; 33];
        for (kind, code, state) in [
            ("compute", vec![Some(&vs[..])], ""),
            ("graphics", vec![Some(&vs[..]), Some(&ps[..])], "state"),
            ("graphics", vec![Some(&vs[..]), None], "state"),
            ("mesh triangles", vec![Some(&ps[..]), Some(&vs[..])], "mesh state"),
        ] {
            let borrowed: Vec<&[u8]> = code.iter().map(|c| c.unwrap_or(&[])).collect();
            let copies: Vec<Vec<u8>> = code.iter().map(|&c| copied(c)).collect();
            let copies: Vec<&[u8]> = copies.iter().map(|c| &c[..]).collect();
            assert_eq!(
                super::super::blobs::name(kind, &root, &borrowed, state),
                super::super::blobs::name(kind, &root, &copies, state),
                "{kind}"
            );
            let mut with_gs = borrowed.clone();
            with_gs.push(&gs);
            let mut copies_gs = copies.clone();
            copies_gs.push(&gs);
            assert_eq!(
                super::super::blobs::name(kind, &root, &with_gs, state),
                super::super::blobs::name(kind, &root, &copies_gs, state),
            );
        }
        assert!(code_slice(None).is_empty());
    }

    /// A serialized root signature with `constants` root constants.
    fn serialized_root(constants: u32) -> Vec<u8> {
        let param = D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: constants },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 { NumParameters: 1, pParameters: &param, ..Default::default() },
            },
        };
        let mut blob: Option<ID3DBlob> = None;
        // SAFETY: the description points at `param`, alive here.
        unsafe {
            D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).expect("serialized");
            let blob = blob.expect("blob");
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
        }
    }

    #[test]
    #[ignore = "requires a D3D12 hardware adapter and WARP"]
    fn root_signatures_and_device2_are_kept_per_device() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        use windows::core::Interface;
        let device = |adapter: Option<&windows::core::IUnknown>| {
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: a plain device creation.
            unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.expect("device");
            device.expect("device")
        };
        let hardware = device(None);
        // SAFETY: plain DXGI calls.
        let warp: IDXGIAdapter = unsafe { CreateDXGIFactory1::<IDXGIFactory4>().expect("factory").EnumWarpAdapter() }
            .expect("WARP");
        let warp = device(Some(&warp.cast().expect("IUnknown")));
        // vkd3d-proton (clancy under Wine) hands back the hardware device for
        // the WARP adapter, so there is no second device to compare with.
        let two_devices = hardware.as_raw() != warp.as_raw();
        if !two_devices {
            eprintln!("WARP gave the hardware device itself; the cross-device checks are skipped");
        }

        let (four, eight) = (serialized_root(4), serialized_root(8));
        let a = cached_root(&hardware, &four).expect("made");
        let b = cached_root(&hardware, &four).expect("kept");
        assert_eq!(a.as_raw(), b.as_raw(), "one root signature per device and bytes");
        assert_ne!(a.as_raw(), cached_root(&hardware, &eight).expect("made").as_raw());
        if two_devices {
            let w = cached_root(&warp, &four).expect("made on WARP");
            assert_ne!(a.as_raw(), w.as_raw(), "another device makes its own");
            assert_eq!(
                w.as_raw(),
                cached_root(&warp, &four).expect("kept").as_raw()
            );
        }
        assert!(cached_root(&hardware, b"not a root signature").is_err());
        assert!(cached_root(&hardware, b"not a root signature").is_err(), "a failure is not kept");

        let first = device2(&hardware).expect("ID3D12Device2");
        assert!(std::ptr::eq(first, device2(&hardware).expect("kept")));
        if two_devices {
            assert!(device2(&warp).is_none(), "another device asks afresh");
        }
    }
}

#[cfg(test)]
mod quad_mask_tests {
    use super::*;

    /// A state that takes the quad mask: depth test on, depth format 20
    /// (`DXGI_FORMAT_D32_FLOAT_S8X24_UINT`), triangles, one sample.
    fn eligible() -> GraphicsState {
        let mut g = GraphicsState::default();
        g.depth.DepthEnable = true.into();
        g.depth_format = DXGI_FORMAT(20);
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE(3);
        g.samples.Count = 1;
        g
    }

    #[test]
    fn takes_quad_mask_accepts_depth_tested_single_sample_triangles() {
        assert!(eligible().takes_quad_mask());
    }

    #[test]
    fn takes_quad_mask_rejects_each_other_case() {
        let mut g = eligible();
        g.depth.DepthEnable = false.into();
        assert!(!g.takes_quad_mask(), "depth test off");

        let mut g = eligible();
        g.depth_format = DXGI_FORMAT(40); // D32_FLOAT
        assert!(!g.takes_quad_mask(), "other depth format");
        g.depth_format = DXGI_FORMAT(0);
        assert!(!g.takes_quad_mask(), "no depth format");

        for topology in [0, 1, 2, 4] {
            let mut g = eligible();
            g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE(topology);
            assert!(!g.takes_quad_mask(), "topology type {topology}");
        }

        for count in [2, 4, 8] {
            let mut g = eligible();
            g.samples.Count = count;
            assert!(!g.takes_quad_mask(), "{count} samples");
        }
    }

    #[test]
    fn the_default_state_does_not_take_the_quad_mask() {
        // Topology undefined and no depth format: not prewarmed.
        assert!(!GraphicsState::default().takes_quad_mask());
    }
}

#[cfg(test)]
mod omm_hook_tests {
    use super::*;

    fn fake_translated(stage: clancy_shader::HwStage, kills: bool) -> Translated {
        Translated {
            host: clancy_shader::emit::HostShader {
                stage,
                dxil: Vec::new(),
                user_data: Vec::new(),
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                root_indexed_views: Vec::new(),
                half_views: Vec::new(),
                half_accesses: 0,
                lds_meetings: [0, 0],
                constant_reads: Vec::new(),
                slot_views: Vec::new(),
            },
            used: Vec::new(),
            stores: false,
            stores_by_address: false,
            stores_images: false,
            threads: None,
            replaced: false,
            kills,
            resource_heap: false,
            omm_meta: Default::default(),
        }
    }

    #[test]
    fn omm_hook_detects_resource_heap_and_keeps_stage_meta() {
        use crate::pipeline::omm_meta::{
            OmmGeomMeta, OmmHeaderUvSpec, OmmPsMeta, OmmPsSlotSource, OmmPsSrvTableHint,
            OmmStageMeta, OmmStreamHeaderSpec,
        };
        use clancy_shader::HwStage;
        use clancy_shader::emit::omm_bake::UvFormat;

        let ms = fake_translated(HwStage::Ms, false);
        let _ = ms.omm_meta.set(OmmStageMeta {
            resource_heap: false,
            geom: Some(OmmGeomMeta {
                stream_headers: vec![OmmStreamHeaderSpec {
                    root_srv_slot: 3,
                    pos_hdr_byte: Some(0),
                    pos_elem_offset: 0,
                    uv_streams: vec![OmmHeaderUvSpec {
                        hdr_byte: 12,
                        uv_offset: 0,
                        fmt_4b: Some(UvFormat::I16Snorm2),
                        fmt_8b: Some(UvFormat::F32x2),
                        feeds_texcoord: true,
                        min_texcoord: 0,
                    }],
                }],
                skinned_positions: Vec::new(),
            }),
            ps: None,
        });

        let mut ps_rh = fake_translated(HwStage::Ps, true);
        ps_rh.resource_heap = true;
        let _ = ps_rh.omm_meta.set(OmmStageMeta {
            resource_heap: true,
            geom: None,
            ps: Some(OmmPsMeta {
                kill_table_textures: Vec::new(),
                heap_slot_sources: vec![OmmPsSlotSource::FixedHeapSlot(77)],
                kill_srv_tables: vec![OmmPsSrvTableHint {
                    root_param: 2,
                    table_offset: 0,
                    stride: 288,
                    feeds_kill: true,
                    field_byte_offsets: vec![16],
                }],
            }),
        });

        let hook = compute_omm_hook_from_translated(&[&ms, &ps_rh], &[], false, false)
            .expect("mesh + ResourceHeap PS should be captured from omm_meta even with empty `used`");
        assert!(hook.is_mesh);
        assert!(hook.ps_bindless);
        assert!(hook.geom_meta.as_ref().is_some_and(|g| g.stream_headers.len() == 1));
        assert!(
            hook.ps_meta
                .as_ref()
                .is_some_and(|p| p.heap_slot_sources == vec![OmmPsSlotSource::FixedHeapSlot(77)])
        );
    }
}

#[cfg(test)]
mod mesh_link_pso_tests {
    use super::*;

    type SigRow = (&'static str, u32, u32, u32, u8, u8);

    const MS_CLIP_CNTL: usize = 0x194;
    const MS_INFO: usize = 0x448;
    const MS_OUTPUTS: usize = 0xc8;
    const MS_OUTPUT_COUNT: usize = 0x188;
    const PS_INPUTS: usize = 0x24;
    const PS_INPUT_COUNT: usize = 0x124;
    const PS_INPUT_ADDR: usize = 0x134;
    const KIND_NATIVE: u32 = 0x0d;
    const XBCH_VERSION: u32 = 3;
    const FSSM_VERSION: u32 = 0x101;
    const XDAT_OFFSET: usize = 0x18;

    fn zlib_stored(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        if data.is_empty() {
            out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
        } else {
            let chunks: Vec<&[u8]> = data.chunks(0xFFFF).collect();
            for (i, chunk) in chunks.iter().enumerate() {
                let last = u8::from(i + 1 == chunks.len());
                let len = chunk.len() as u16;
                out.push(last);
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&(!len).to_le_bytes());
                out.extend_from_slice(chunk);
            }
        }
        let (mut s1, mut s2) = (1u32, 0u32);
        for &b in data {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        let adler = (s2 << 16) | s1;
        out.extend_from_slice(&adler.to_be_bytes());
        out
    }

    fn dxbc_build(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let table = 0x20 + 4 * parts.len();
        let total = table + parts.iter().map(|(_, d)| 8 + d.len()).sum::<usize>();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"DXBC");
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
        let mut off = table as u32;
        for (_, d) in parts {
            out.extend_from_slice(&off.to_le_bytes());
            off += 8 + d.len() as u32;
        }
        for (fourcc, d) in parts {
            out.extend_from_slice(*fourcc);
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(d);
        }
        out
    }

    fn fssm(stages: &[(u8, &[u8])]) -> Vec<u8> {
        // 0 = PS (slot 0x30), 1 = MS (slot 0x48)
        let mut payload = vec![0u8; 0x68];
        payload[0..8].copy_from_slice(&6u64.to_le_bytes());
        for off in [0x08usize, 0x10, 0x18, 0x20, 0x28, 0x30, 0x48, 0x60] {
            payload[off..off + 8].copy_from_slice(&0xDEAD_BEEF_DEAD_BEEFu64.to_le_bytes());
        }
        for &(stage, code) in stages {
            let rec_at = payload.len();
            let slot_off = if stage == 0 { 0x30 } else { 0x48 };
            payload[slot_off..slot_off + 8].copy_from_slice(&(rec_at as u64).to_le_bytes());
            let stage_size = if stage == 0 { 0x1000 } else { 0x460 };
            let code_at = rec_at + 0x54 + stage_size;
            payload.resize(code_at, 0);
            payload[rec_at..rec_at + 8].copy_from_slice(&(code_at as u64).to_le_bytes());
            payload[rec_at + 8..rec_at + 16].copy_from_slice(&(code.len() as u64).to_le_bytes());
            payload[rec_at + 0x50..rec_at + 0x54].copy_from_slice(&16u32.to_le_bytes());
            payload.extend_from_slice(code);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"FSSM");
        out.extend_from_slice(&FSSM_VERSION.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn stage_data_at(blob: &[u8], slot_off: usize) -> usize {
        let rec = u64::from_le_bytes(blob[0x10 + slot_off..][..8].try_into().unwrap()) as usize;
        0x10 + rec + 0x54
    }

    fn xbch(unpacked: &[u8]) -> Vec<u8> {
        let stream = zlib_stored(unpacked);
        let mut out = b"XBCH".to_vec();
        out.extend_from_slice(&XBCH_VERSION.to_le_bytes());
        out.extend_from_slice(&(stream.len() as u64).to_le_bytes());
        out.extend_from_slice(&(unpacked.len() as u64).to_le_bytes());
        out.extend_from_slice(&stream);
        out
    }

    fn xdat_part(blobs: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; XDAT_OFFSET];
        out.extend_from_slice(b"XDAT");
        out.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x24u32.to_le_bytes());
        let mut offset = out.len() + 12 * blobs.len();
        for (kind, blob) in blobs {
            for v in [*kind, offset as u32, blob.len() as u32] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            offset += blob.len();
        }
        for (_, blob) in blobs {
            out.extend_from_slice(blob);
        }
        out
    }

    fn signature_part(rows: &[SigRow]) -> Vec<u8> {
        let mut out = Vec::new();
        for v in [rows.len() as u32, 8] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let mut names = Vec::new();
        for &(name, index, system, register, mask, rw) in rows {
            let name_at = (8 + 32 * rows.len() + names.len()) as u32;
            for v in [0, name_at, index, system, 3, register] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&[mask, rw, 0, 0]);
            out.extend_from_slice(&0u32.to_le_bytes());
            names.extend_from_slice(name.as_bytes());
            names.push(0);
        }
        out.extend_from_slice(&names);
        out
    }

    fn ms_container(osg: &[SigRow], param_rows: &[SigRow], with_clip_dist: bool) -> Vec<u8> {
        let mut words = vec![0x7E00_02F2u32]; // v_mov_b32 v0, 1.0
        let total = 1 + usize::from(with_clip_dist) + param_rows.len();
        // pos0 (target 12)
        words.push(0xF800_00CF | (u32::from(total == 1) << 11));
        words.push(0x0000_0000);
        if with_clip_dist {
            // pos1 (target 13, en=0x1)
            let last = param_rows.is_empty();
            words.push(0xF800_00D1 | (u32::from(last) << 11));
            words.push(0x0000_0000);
        }
        for i in 0..param_rows.len() {
            let target = 32 + i as u32;
            let last = i + 1 == param_rows.len();
            words.push(0xF800_000F | (target << 4) | (u32::from(last) << 11));
            words.push(0x0000_0000);
        }
        words.push(0xBF81_0000); // s_endpgm
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut blob = fssm(&[(1, &code)]);
        let e = stage_data_at(&blob, 0x48);
        if with_clip_dist {
            blob[e + MS_CLIP_CNTL..][..4].copy_from_slice(&1u32.to_le_bytes());
        }
        for (i, r) in param_rows.iter().enumerate() {
            let at = e + MS_OUTPUTS + i * 6;
            blob[at..at + 6].copy_from_slice(&[r.4, r.3 as u8, i as u8, r.3 as u8, i as u8, 0]);
        }
        blob[e + MS_OUTPUT_COUNT..][..4].copy_from_slice(&(param_rows.len() as u32).to_le_bytes());
        blob[e + MS_INFO..][..8].copy_from_slice(&[0x40, 0, 0x40, 0, 0x40, 0, 0, 2]);
        let native = xdat_part(&[(KIND_NATIVE, &xbch(&blob))]);
        dxbc_build(&[(b"DXIL", &native), (b"OSG1", &signature_part(osg))])
    }

    fn ps_container(
        isg: &[SigRow],
        interp: Option<(usize, u8, u8)>, // (isg_idx, attr_slot, chan)
        front_face: bool,
    ) -> Vec<u8> {
        // v0, v1 = barycentrics; if front_face, v2 = FrontFace
        let mut words = vec![0x7E06_02F2u32]; // v_mov_b32 v3, 1.0
        if let Some((_, attr, chan)) = interp {
            // v_interp_p1_f32 v3, v0, attr<attr>.<chan>
            words.push(0xC800_0000 | (3 << 18) | (u32::from(attr) << 10) | (u32::from(chan) << 8));
            // v_interp_p2_f32 v3, v1, attr<attr>.<chan>
            words.push(0xC801_0001 | (3 << 18) | (u32::from(attr) << 10) | (u32::from(chan) << 8));
        }
        // exp mrt0, v3, v2, v3, v3 done vm (reads v2 when front_face is on)
        let srcs = if front_face { 0x0303_0203u32 } else { 0x0303_0303u32 };
        words.extend_from_slice(&[0xF800_180F, srcs, 0xBF81_0000]);
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut blob = fssm(&[(0, &code)]);
        let stage = stage_data_at(&blob, 0x30);
        let input_addr = (1u32 << 1) | if front_face { 1u32 << 12 } else { 0 };
        blob[stage + PS_INPUT_ADDR..][..4].copy_from_slice(&input_addr.to_le_bytes());
        blob[stage + PS_INPUT_COUNT..][..4].copy_from_slice(&(isg.len() as u32).to_le_bytes());
        let mut attr_idx = 0u8;
        for (i, r) in isg.iter().enumerate() {
            let usage = if r.2 != 0 {
                // system values: SV_IsFrontFace uses usage 0 or generic; skip parameter attr
                0
            } else {
                r.5
            };
            let at = stage + PS_INPUTS + 8 * i;
            blob[at..at + 8].copy_from_slice(&[usage, r.3 as u8, r.4, attr_idx, 0, r.3 as u8, attr_idx, 2]);
            if r.2 == 0 {
                attr_idx += 1;
            }
        }
        let native = xdat_part(&[(KIND_NATIVE, &xbch(&blob))]);
        let target: [SigRow; 1] = [("SV_Target", 0, 64, 0, 0xF, 0)];
        dxbc_build(&[
            (b"DXIL", &native),
            (b"ISG1", &signature_part(isg)),
            (b"OSG1", &signature_part(&target)),
        ])
    }

    fn mesh_device() -> Option<ID3D12Device> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        use windows::core::Interface;
        let try_dev = |adapter: Option<&windows::core::IUnknown>| -> Option<ID3D12Device> {
            let mut dev: Option<ID3D12Device> = None;
            unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_12_0, &mut dev) }.ok()?;
            let dev = dev?;
            if crate::host::mesh_shaders_supported(&dev) == Some(true) {
                Some(dev)
            } else {
                None
            }
        };
        if let Some(hw) = try_dev(None) {
            return Some(hw);
        }
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory4>() }.ok()?;
        let warp: IDXGIAdapter = unsafe { factory.EnumWarpAdapter() }.ok()?;
        try_dev(Some(&warp.cast().ok()?))
    }

    fn empty_root_bytes() -> Vec<u8> {
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1::default(),
            },
        };
        let mut blob: Option<ID3DBlob> = None;
        unsafe {
            D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).expect("serialize empty root");
            let blob = blob.expect("blob");
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
        }
    }

    fn color_gfx_state() -> GraphicsState {
        let mut g = GraphicsState::default();
        g.rasterizer.FillMode = D3D12_FILL_MODE_SOLID;
        g.rasterizer.CullMode = D3D12_CULL_MODE_NONE;
        g.rasterizer.DepthClipEnable = true.into();
        g.targets.NumRenderTargets = 1;
        g.targets.RTFormats[0] = DXGI_FORMAT(28); // DXGI_FORMAT_R8G8B8A8_UNORM
        g.blend.RenderTarget[0].RenderTargetWriteMask = 0xF;
        g.samples.Count = 1;
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        g
    }

    #[test]
    fn linked_mesh_pso_links_on_d3d12() {
        let Some(device) = mesh_device() else {
            eprintln!("no SM 6.6 mesh-shader D3D12 device/WARP available; PSO test skipped");
            return;
        };
        let root = cached_root(&device, &empty_root_bytes()).expect("root sig");
        let g = color_gfx_state();
        let bc = |b: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: b.as_ptr().cast(),
            BytecodeLength: b.len(),
        };

        // 1. Under-limit pair: MS writes SV_Position + TEXCOORD0..2; PS reads only TEXCOORD1.x.
        {
            let ms = ms_container(
                &[
                    ("SV_Position", 0, 1, 0, 0xF, 0),
                    ("TEXCOORD", 0, 0, 1, 0xF, 0),
                    ("TEXCOORD", 1, 0, 2, 0xF, 0),
                    ("TEXCOORD", 2, 0, 3, 0xF, 0),
                ],
                &[
                    ("TEXCOORD", 0, 0, 1, 0xF, 0),
                    ("TEXCOORD", 1, 0, 2, 0xF, 0),
                    ("TEXCOORD", 2, 0, 3, 0xF, 0),
                ],
                false,
            );
            let ps = ps_container(
                &[
                    ("TEXCOORD", 0, 0, 1, 0xF, 0),
                    ("TEXCOORD", 1, 0, 2, 0xF, 0x1),
                    ("TEXCOORD", 2, 0, 3, 0xF, 0),
                ],
                Some((1, 1, 0)),
                false,
            );
            let linked_ps = clancy_shader::emit::link_pixel(&ps).expect("link_pixel under-limit");
            let linked_ms = clancy_shader::emit::link_mesh(&ms, Some(&linked_ps.dxil))
                .expect("link_mesh under-limit");
            mesh_pipeline(
                &device,
                &root,
                bc(&linked_ms.dxil),
                bc(&linked_ps.dxil),
                &g,
                u32::MAX,
                false,
                D3D12_PIPELINE_STATE_FLAG_NONE,
                "mesh_link_test_under_limit",
            )
            .expect("D3D12 CreatePipelineState failed for under-limit linked pair");
        }

        // 2. PS reads only .y (0x2): both MS and PS keep 2 columns (`xy` mask 0x3) with shift = 0.
        {
            let ms = ms_container(
                &[
                    ("SV_Position", 0, 1, 0, 0xF, 0),
                    ("TEXCOORD", 0, 0, 1, 0xF, 0),
                ],
                &[("TEXCOORD", 0, 0, 1, 0xF, 0)],
                false,
            );
            let ps = ps_container(&[("TEXCOORD", 0, 0, 1, 0xF, 0x2)], Some((0, 0, 1)), false);
            let linked_ps = clancy_shader::emit::link_pixel(&ps).expect("link_pixel y-only");
            let linked_ms = clancy_shader::emit::link_mesh(&ms, Some(&linked_ps.dxil))
                .expect("link_mesh y-only");
            assert_eq!(
                clancy_shader::emit::pixel_signature_key(&linked_ps.dxil).unwrap(),
                vec![("texcoord".into(), 0, 0x2)]
            );
            mesh_pipeline(
                &device,
                &root,
                bc(&linked_ms.dxil),
                bc(&linked_ps.dxil),
                &g,
                u32::MAX,
                false,
                D3D12_PIPELINE_STATE_FLAG_NONE,
                "mesh_link_test_y_only",
            )
            .expect("D3D12 CreatePipelineState failed for .y-only linked pair");
        }

        // 3. PS has SV_IsFrontFace alongside MS having SV_ClipDistance, plus dropped row 2 & kept row 3.
        {
            let ms = ms_container(
                &[
                    ("SV_Position", 0, 1, 0, 0xF, 0),
                    ("SV_ClipDistance", 0, 2, 1, 0x1, 0),
                    ("TEXCOORD", 0, 0, 2, 0xF, 0),
                    ("TEXCOORD", 1, 0, 3, 0xF, 0),
                ],
                &[
                    ("TEXCOORD", 0, 0, 2, 0xF, 0),
                    ("TEXCOORD", 1, 0, 3, 0xF, 0),
                ],
                true,
            );
            let ps = ps_container(
                &[
                    ("TEXCOORD", 0, 0, 2, 0xF, 0),
                    ("TEXCOORD", 1, 0, 3, 0xF, 0x1),
                    ("SV_IsFrontFace", 0, 9, 4, 0x1, 0),
                ],
                Some((1, 1, 0)),
                true,
            );
            let linked_ps = clancy_shader::emit::link_pixel(&ps).expect("link_pixel frontface");
            let linked_ms = clancy_shader::emit::link_mesh(&ms, Some(&linked_ps.dxil))
                .expect("link_mesh clipdist");
            mesh_pipeline(
                &device,
                &root,
                bc(&linked_ms.dxil),
                bc(&linked_ps.dxil),
                &g,
                u32::MAX,
                false,
                D3D12_PIPELINE_STATE_FLAG_NONE,
                "mesh_link_test_frontface_clipdist",
            )
            .expect("D3D12 CreatePipelineState failed for SV_IsFrontFace + SV_ClipDistance linked pair");

            // 4. Depth-only linked MS PSO (PS = null).
            let depth_ms = clancy_shader::emit::link_mesh(&ms, None).expect("link_mesh depth-only");
            let mut dg = GraphicsState::default();
            dg.rasterizer.FillMode = D3D12_FILL_MODE_SOLID;
            dg.rasterizer.CullMode = D3D12_CULL_MODE_NONE;
            dg.rasterizer.DepthClipEnable = true.into();
            dg.depth_format = DXGI_FORMAT(40); // DXGI_FORMAT_D32_FLOAT
            dg.samples.Count = 1;
            dg.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
            mesh_pipeline(
                &device,
                &root,
                bc(&depth_ms.dxil),
                D3D12_SHADER_BYTECODE::default(),
                &dg,
                u32::MAX,
                false,
                D3D12_PIPELINE_STATE_FLAG_NONE,
                "mesh_link_test_depth_only",
            )
            .expect("D3D12 CreatePipelineState failed for depth-only linked mesh");
        }
    }

    #[test]
    fn passed_over_skips_unlinked_mesh_pso_retry() {
        let mut attempts: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let res: Result<(), &str> = make_mesh_pso_with_fallback(
            Some((b"linked-ms", b"linked-ps")),
            (b"unlinked-ms", b"unlinked-ps"),
            "deadbeef",
            || true,
            |ms, ps| {
                attempts.push((ms.to_vec(), ps.to_vec()));
                Err("E_ABORT")
            },
        );
        assert_eq!(res, Err("E_ABORT"));
        assert_eq!(attempts, vec![(b"linked-ms".to_vec(), b"linked-ps".to_vec())]);

        // Without passed_over, a real creation failure retries once with unlinked bytes.
        let mut retry_attempts: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let res2: Result<&'static str, &str> = make_mesh_pso_with_fallback(
            Some((b"linked-ms", b"linked-ps")),
            (b"unlinked-ms", b"unlinked-ps"),
            "deadbeef",
            || false,
            |ms, ps| {
                retry_attempts.push((ms.to_vec(), ps.to_vec()));
                if ms == b"linked-ms" {
                    Err("linkage error")
                } else {
                    Ok("unlinked ok")
                }
            },
        );
        assert_eq!(res2, Ok("unlinked ok"));
        assert_eq!(
            retry_attempts,
            vec![
                (b"linked-ms".to_vec(), b"linked-ps".to_vec()),
                (b"unlinked-ms".to_vec(), b"unlinked-ps".to_vec()),
            ]
        );
    }
}

#[cfg(test)]
mod unreplaced_tests {
    use super::{Shader, Stage, Translated, retry_unreplaced, stage_translation};
    use std::sync::{Arc, OnceLock};

    fn translated(tag: u8, replaced: bool) -> Translated {
        Translated {
            host: clancy_shader::emit::HostShader {
                stage: clancy_shader::HwStage::Ps,
                dxil: vec![0x44, 0x58, 0x42, 0x43, tag],
                user_data: Vec::new(),
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                root_indexed_views: Vec::new(),
                half_views: Vec::new(),
                half_accesses: 0,
                lds_meetings: [0, 0],
                constant_reads: Vec::new(),
                slot_views: Vec::new(),
            },
            used: Vec::new(),
            stores: false,
            stores_by_address: false,
            stores_images: false,
            threads: None,
            replaced,
            kills: false,
            resource_heap: false,
            omm_meta: Default::default(),
        }
    }

    /// A pixel shader whose translation is `first`, and whose own
    /// translation (behind a replacement) is `own` if given.
    fn shader(first: Translated, own: Option<Translated>) -> Arc<Shader> {
        let (translated, unreplaced) = (OnceLock::new(), OnceLock::new());
        let _ = translated.set(Some(first));
        if let Some(own) = own {
            let _ = unreplaced.set(Some(own));
        }
        Arc::new(Shader {
            stage: "pixel",
            hash: "00000000000000aa".to_owned(),
            container: Arc::from([]),
            translated,
            quad: OnceLock::new(),
            unreplaced,
        })
    }

    #[test]
    fn a_refused_replacement_is_made_again_only_on_a_healthy_device() {
        assert!(retry_unreplaced(true, true, true));
        // Passed over or never at the host, no replacement, or a lost device.
        assert!(!retry_unreplaced(false, true, true));
        assert!(!retry_unreplaced(true, false, true));
        assert!(!retry_unreplaced(true, true, false));
    }

    #[test]
    fn a_stage_without_its_replacement_runs_its_own_translation() {
        let s = shader(translated(1, true), Some(translated(2, false)));
        assert_eq!(stage_translation(&s, false, false).unwrap().host.dxil[4], 1);
        assert_eq!(stage_translation(&s, false, true).unwrap().host.dxil[4], 2);
        let stage = Stage {
            shader: s.clone(),
            user_data: None,
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            walks_listed: false,
            heap_structures: false,
            quad: false,
            unreplaced: true,
            plan: super::Plan::of(s.unreplaced().unwrap()),
        };
        assert!(!stage.translated().replaced);
        assert!(std::ptr::eq(stage.translated(), s.unreplaced().unwrap()));
    }

    #[test]
    fn a_program_that_is_not_replaced_has_no_other_translation() {
        // Not replaced: nothing is translated again, even with a cell set.
        let s = shader(translated(1, false), Some(translated(2, false)));
        assert!(s.unreplaced().is_none());
        // Replaced, with a container that does not translate: none either.
        let s = shader(translated(1, true), None);
        assert!(s.unreplaced().is_none());
    }
}
