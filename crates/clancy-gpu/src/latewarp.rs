//! NVIDIA Reflex 2 Frame Warp (Latewarp) via direct NGX (`NVSDK_NGX_Feature_Latewarp = 15`).
//!
//! Opt-in local prototype (`CLANCY_REFLEX_WARP=1`). Uses Clancy's existing NGX
//! session (`crate::dlss::ngx`) and a user-supplied local `nvngx_latewarp.dll`
//! placed in `<exe>\dlss` or `<exe>\streamline` — no third-party DLL is ever
//! bundled or tracked in this repository.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_TRANSITION_BARRIER, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::dlssfg::{Camera, LatewarpInputs};
use crate::host::{Host, HostList};

/// `NVSDK_NGX_Feature_Latewarp` (verified from `nvngx_latewarp.dll`
/// `GetFeatureRequirementsCommon`: `cmp dword ptr [r9 + 4], 0xf`).
pub const NGX_FEATURE_LATEWARP: i32 = 15;

/// Whether `CLANCY_REFLEX_WARP=1` was requested and NGX Latewarp initialized cleanly.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static FRAME_ID: AtomicU32 = AtomicU32::new(1);

// Periodic telemetry counters (logged every 10s when active).
static STAT_WARPED: AtomicU64 = AtomicU64::new(0);
static STAT_SAME_CAM: AtomicU64 = AtomicU64::new(0);
static STAT_NO_INPUTS: AtomicU64 = AtomicU64::new(0);
static STAT_SKIPPED_CUT: AtomicU64 = AtomicU64::new(0);
static STAT_WITH_HUDLESS: AtomicU64 = AtomicU64::new(0);
static STAT_FAILED: AtomicU64 = AtomicU64::new(0);
static STAT_MAX_ANGLE_MDEG: AtomicU32 = AtomicU32::new(0);
static LAST_REPORT: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether the user opted in via `CLANCY_REFLEX_WARP=1`.
pub(crate) fn requested() -> bool {
    static REQ: OnceLock<bool> = OnceLock::new();
    *REQ.get_or_init(|| parse_bool_env(std::env::var("CLANCY_REFLEX_WARP").ok().as_deref()))
}

/// Optional diagnostic yaw delta in degrees (`CLANCY_REFLEX_WARP_TEST_YAW=<deg>`),
/// applied on top of the latest camera so visible warping can be confirmed even
/// while stationary. `0.0` by default (uses real simulation-vs-render camera delta).
fn test_yaw_deg() -> f32 {
    static YAW: OnceLock<f32> = OnceLock::new();
    *YAW.get_or_init(|| parse_test_yaw(std::env::var("CLANCY_REFLEX_WARP_TEST_YAW").ok().as_deref()))
}

fn parse_bool_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
    })
}

fn parse_test_yaw(value: Option<&str>) -> f32 {
    value
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(0.0, |v| v.clamp(-30.0, 30.0))
}

/// True when Reflex 2 Frame Warp is opted in and initialized.
#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Probes NGX Latewarp capability when `CLANCY_REFLEX_WARP=1` is set.
/// Returns `None` when the user did not opt in (zero overhead / no log noise).
pub(crate) fn prepare() -> Option<String> {
    if !requested() {
        return None;
    }
    match probe_and_enable() {
        Ok(msg) => {
            ACTIVE.store(true, Ordering::Release);
            tracing::info!("reflex 2 frame warp: {msg}");
            Some(format!("reflex 2 frame warp (latewarp): {msg}"))
        }
        Err(why) => {
            ACTIVE.store(false, Ordering::Release);
            tracing::warn!("reflex 2 frame warp unavailable: {why}");
            Some(format!("reflex 2 frame warp (latewarp) off: {why}"))
        }
    }
}

fn probe_and_enable() -> Result<String, String> {
    let ngx = crate::dlss::ngx().ok_or("NGX is not ready (requires DLSS/NGX initialized)")?;
    if !crate::dlssfg::has_camera_source() {
        return Err("the title's viewport camera hook is not available for this build".to_owned());
    }
    let _guard = crate::dlss::lock();
    let mut caps = std::ptr::null_mut();
    // SAFETY: NGX export writes capability parameter map pointer.
    let rc = unsafe { (ngx.capability)(&mut caps) };
    if rc != 1 || caps.is_null() {
        return Err(format!("NGX GetCapabilityParameters failed ({rc:#x})"));
    }
    let map = crate::dlss::Map { params: caps, layout: ngx.layout };
    let avail = map.get_i32(c"Latewarp.Available");
    let old_driver = map.get_i32(c"Latewarp.NeedsUpdatedDriver");
    let min_maj = map.get_u32(c"Latewarp.MinDriverVersionMajor");
    let min_min = map.get_u32(c"Latewarp.MinDriverVersionMinor");
    let init_rc = map.get_i32(c"Latewarp.FeatureInitResult");
    // SAFETY: destroys the capability parameter map allocated above.
    unsafe { (ngx.destroy)(caps) };

    if old_driver.is_some_and(|v| v != 0) {
        return Err(format!(
            "NVIDIA driver update required (minimum {}.{:?})",
            min_maj.unwrap_or(0),
            min_min.unwrap_or(0)
        ));
    }
    if avail != Some(1) {
        return Err(format!(
            "nvngx_latewarp.dll not loaded or unsupported (Latewarp.Available={avail:?}, InitResult={init_rc:#x?}; \
             place local nvngx_latewarp.dll in bin\\dlss\\ or bin\\streamline\\)"
        ));
    }
    let yaw = test_yaw_deg();
    let yaw_note = if yaw != 0.0 { format!(", test_yaw={yaw:.2}deg") } else { String::new() };
    Ok(format!(
        "ready via direct NGX (min driver {}.{}, runs when frame generation is off{yaw_note})",
        min_maj.unwrap_or(0),
        min_min.unwrap_or(0)
    ))
}

/// Owned NGX Latewarp feature handle and parameter map. Held via `Arc` on
/// in-flight command lists so it is never released before the GPU finishes.
struct LatewarpFeature {
    handle: usize,
    params: usize,
}

impl Drop for LatewarpFeature {
    fn drop(&mut self) {
        let Some(ngx) = crate::dlss::ngx() else { return };
        let _guard = crate::dlss::lock();
        // SAFETY: handles created by `ngx.create` / `ngx.allocate`.
        unsafe {
            if self.handle != 0 {
                let _ = (ngx.release)(self.handle as *mut c_void);
            }
            if self.params != 0 {
                let _ = (ngx.destroy)(self.params as *mut _);
            }
        }
    }
}

struct State {
    size: [u32; 2],
    format: DXGI_FORMAT,
    feature: Arc<LatewarpFeature>,
    outputs: [ID3D12Resource; 4],
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Releases cached Latewarp GPU resources before swap chain resize/destruction
/// (called after the host queue has drained via `settle_now`).
pub(crate) fn before_resize() {
    if let Ok(mut guard) = STATE.lock() {
        *guard = None;
    }
}

/// Validated per-frame data ready to record on the present command list.
pub(crate) struct PreparedWarp {
    inputs: LatewarpInputs,
    hudless: Option<ID3D12Resource>,
    size: [u32; 2],
    format: DXGI_FORMAT,
    prev_view: [[f32; 4]; 4],
    prev_proj: [[f32; 4]; 4],
    cur_view: [[f32; 4]; 4],
    cur_proj: [[f32; 4]; 4],
    frame_id: u32,
}

/// Consumes the frame's upscaler inputs and compares the rendered camera
/// (`v.index[1]`) against the latest simulation camera (`v.index[0]`).
/// Returns `Some(PreparedWarp)` when there is a valid non-zero camera delta
/// (or a diagnostic `CLANCY_REFLEX_WARP_TEST_YAW` override).
pub(crate) fn prepare_frame(
    hudless: Option<ID3D12Resource>,
    own_size: [u32; 2],
    format: DXGI_FORMAT,
) -> Option<PreparedWarp> {
    if !active() {
        return None;
    }
    maybe_report_stats();

    let inputs = match crate::dlssfg::take_for_latewarp() {
        Some(i) => i,
        None => {
            STAT_NO_INPUTS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
    };
    if inputs.reset || own_size.contains(&0) {
        STAT_SKIPPED_CUT.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let Some(rendered_cam) = inputs.camera else {
        STAT_SKIPPED_CUT.fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let Some((prev_view, prev_proj, prev_fwd, prev_pos, prev_fov)) =
        build_lh_camera(&rendered_cam, Some((inputs.planes, inputs.fov)), inputs.depth_inverted)
    else {
        STAT_SKIPPED_CUT.fetch_add(1, Ordering::Relaxed);
        return None;
    };

    // Read the freshest simulation camera from v.index[0]; fall back to rendered_cam
    // if unavailable (e.g. only when diagnostic test_yaw is set).
    let latest_cam = crate::dlssfg::latest_camera().unwrap_or(rendered_cam);
    let Some((mut cur_view, cur_proj, cur_fwd, cur_pos, cur_fov)) =
        build_lh_camera(&latest_cam, None, inputs.depth_inverted)
    else {
        STAT_SKIPPED_CUT.fetch_add(1, Ordering::Relaxed);
        return None;
    };

    // Guard against scene cuts / teleports / menu switches between render and sim ticks.
    if is_camera_cut(prev_pos, cur_pos, prev_fwd, cur_fwd, prev_fov, cur_fov) {
        STAT_SKIPPED_CUT.fetch_add(1, Ordering::Relaxed);
        return None;
    }

    let yaw = test_yaw_deg();
    if yaw != 0.0 {
        cur_view = apply_yaw_lh(&cur_view, yaw.to_radians());
    }

    if matrices_close(&prev_view, &cur_view) && matrices_close(&prev_proj, &cur_proj) {
        STAT_SAME_CAM.fetch_add(1, Ordering::Relaxed);
        return None;
    }

    // Track peak angular delta (in millidegrees) for telemetry.
    let cos_a = (prev_fwd[0] * cur_fwd[0] + prev_fwd[1] * cur_fwd[1] + prev_fwd[2] * cur_fwd[2]).clamp(-1.0, 1.0);
    let angle_deg = cos_a.acos().to_degrees() as f32 + yaw.abs();
    let mdeg = (angle_deg * 1000.0).min(u32::MAX as f32) as u32;
    STAT_MAX_ANGLE_MDEG.fetch_max(mdeg, Ordering::Relaxed);

    // Ensure hudless matches `own_size` and `format` before passing it alongside `Backbuffer`.
    let hudless = hudless.filter(|h| {
        // SAFETY: live D3D12 resource.
        let desc = unsafe { h.GetDesc() };
        desc.Width == u64::from(own_size[0]) && desc.Height == own_size[1] && desc.Format == format
    });

    let frame_id = FRAME_ID.fetch_add(1, Ordering::Relaxed);
    Some(PreparedWarp {
        inputs,
        hudless,
        size: own_size,
        format,
        prev_view,
        prev_proj,
        cur_view,
        cur_proj,
        frame_id,
    })
}

/// Records Direct NGX Latewarp evaluation on `list`.
///
/// Expects `shown` to already be in `SHADER_RESOURCE` (`NON_PIXEL_SHADER_RESOURCE`),
/// `inputs.depth` and `inputs.vectors` in `NON_PIXEL_SHADER_RESOURCE`, and
/// `hudless` (if present) in `COPY_DEST`.
///
/// On success, returns `(warped_output, target_state)` where `warped_output` is
/// transitioned to `COPY_SOURCE` (when `whole`) or `PIXEL_SHADER_RESOURCE` (when
/// `!whole`). The caller MUST call [`finish_output`] after copying/drawing it to
/// return the texture to `UNORDERED_ACCESS`.
pub(crate) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    copy: &HostList,
    shown: &ID3D12Resource,
    prepared: PreparedWarp,
    whole: bool,
) -> Option<(ID3D12Resource, D3D12_RESOURCE_STATES)> {
    let ngx = crate::dlss::ngx()?;
    let [w, h] = prepared.size;
    let format = prepared.format;

    let (feature, output) = {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let needs_new = guard
            .as_ref()
            .is_none_or(|s| s.size != [w, h] || s.format != format);
        if needs_new {
            *guard = None;
            let state = create_state(host, list, ngx, [w, h], format)?;
            *guard = Some(state);
        }
        let s = guard.as_ref()?;
        let out = s.outputs[prepared.frame_id as usize % s.outputs.len()].clone();
        (s.feature.clone(), out)
    };

    let has_hudless = prepared.hudless.is_some();
    let hudless_res = prepared.hudless.as_ref().unwrap_or(shown);

    // SAFETY: open command list, live resources in known states.
    unsafe {
        if let Some(hud) = &prepared.hudless {
            list.ResourceBarrier(&[transition(
                hud,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
    }

    let eval_rc = {
        let _guard = crate::dlss::lock();
        let map = crate::dlss::Map { params: feature.params as *mut _, layout: ngx.layout };
        map.set_resource(c"Output", output.as_raw());
        map.set_resource(c"Latewarp.HudlessColor", hudless_res.as_raw());
        // Pass Backbuffer (with baked UI) when separate HudlessColor is available so
        // Latewarp extracts the UI diff and composites it unwarped on top of the warped scene.
        map.set_resource(
            c"Latewarp.Backbuffer",
            if has_hudless { shown.as_raw() } else { std::ptr::null_mut() },
        );
        map.set_resource(c"Depth", prepared.inputs.depth.as_raw());
        map.set_resource(c"MotionVectors", prepared.inputs.vectors.as_raw());

        map.set_u32(c"Latewarp.Output.Subrect.Base.X", 0);
        map.set_u32(c"Latewarp.Output.Subrect.Base.Y", 0);
        map.set_u32(c"Latewarp.Output.Subrect.Width", w);
        map.set_u32(c"Latewarp.Output.Subrect.Height", h);

        map.set_u32(c"Latewarp.HudlessColor.Subrect.Base.X", 0);
        map.set_u32(c"Latewarp.HudlessColor.Subrect.Base.Y", 0);
        map.set_u32(c"Latewarp.HudlessColor.Subrect.Width", w);
        map.set_u32(c"Latewarp.HudlessColor.Subrect.Height", h);

        map.set_u32(c"Latewarp.Backbuffer.Subrect.Base.X", 0);
        map.set_u32(c"Latewarp.Backbuffer.Subrect.Base.Y", 0);
        map.set_u32(c"Latewarp.Backbuffer.Subrect.Width", w);
        map.set_u32(c"Latewarp.Backbuffer.Subrect.Height", h);

        map.set_u32(c"Latewarp.Depth.Subrect.Base.X", 0);
        map.set_u32(c"Latewarp.Depth.Subrect.Base.Y", 0);
        map.set_u32(c"Latewarp.Depth.Subrect.Width", prepared.inputs.render[0]);
        map.set_u32(c"Latewarp.Depth.Subrect.Height", prepared.inputs.render[1]);

        map.set_u32(c"Latewarp.MV.Subrect.Base.X", 0);
        map.set_u32(c"Latewarp.MV.Subrect.Base.Y", 0);
        map.set_u32(c"Latewarp.MV.Subrect.Width", prepared.inputs.vectors_size[0]);
        map.set_u32(c"Latewarp.MV.Subrect.Height", prepared.inputs.vectors_size[1]);

        map.set_i32(c"Latewarp.DepthInverted", i32::from(prepared.inputs.depth_inverted));
        map.set_i32(c"Latewarp.IsRenderedFrame", 0);
        map.set_u32(c"Latewarp.FrameID", prepared.frame_id);
        map.set_u32(c"Latewarp.UsePremultiplyUIAlpha", 0);
        map.set_f32(c"Jitter.Offset.X", prepared.inputs.jitter[0]);
        map.set_f32(c"Jitter.Offset.Y", prepared.inputs.jitter[1]);

        // Matrix pointers are copied immediately during EvaluateFeature (`memcpy` inside
        // `NGXLatewarp::EvaluateFeature`), so stack references remain valid for the call.
        map.set_pointer(c"Latewarp.WorldToViewMatrix", (&raw const prepared.cur_view).cast::<c_void>());
        map.set_pointer(c"Latewarp.ViewToClipMatrix", (&raw const prepared.cur_proj).cast::<c_void>());
        map.set_pointer(
            c"Latewarp.PrevRenderedWorldToViewMatrix",
            (&raw const prepared.prev_view).cast::<c_void>(),
        );
        map.set_pointer(
            c"Latewarp.PrevRenderedViewToClipMatrix",
            (&raw const prepared.prev_proj).cast::<c_void>(),
        );

        // SAFETY: live command list, valid NGX Latewarp handle and parameter map.
        unsafe { (ngx.evaluate)(list.as_raw(), feature.handle as *mut c_void, feature.params as *const _, std::ptr::null()) }
    };

    // Always restore `hudless` to its rest state (`COPY_DEST`).
    // SAFETY: open command list, live resource.
    unsafe {
        if let Some(hud) = &prepared.hudless {
            list.ResourceBarrier(&[transition(
                hud,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
        }
    }

    // Keep all referenced GPU resources and the NGX feature alive until the list finishes.
    copy.hold(Box::new((feature, output.clone(), prepared.inputs.keep, prepared.hudless)));

    if eval_rc != 1 {
        STAT_FAILED.fetch_add(1, Ordering::Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                result = format_args!("{eval_rc:#x}"),
                width = w,
                height = h,
                format = format.0,
                "reflex 2 frame warp: NGX EvaluateFeature failed; falling back to unwarped frame (said once)"
            );
        }
        return None;
    }

    let next_state = if whole {
        D3D12_RESOURCE_STATE_COPY_SOURCE
    } else {
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE
    };
    // SAFETY: output was written as UAV by NGX Latewarp and is now read for present.
    unsafe {
        list.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, next_state)]);
    }

    STAT_WARPED.fetch_add(1, Ordering::Relaxed);
    if has_hudless {
        STAT_WITH_HUDLESS.fetch_add(1, Ordering::Relaxed);
    }
    static FIRST_WARP: AtomicBool = AtomicBool::new(false);
    if !FIRST_WARP.swap(true, Ordering::Relaxed) {
        tracing::info!(
            width = w,
            height = h,
            format = format.0,
            depth_size = ?prepared.inputs.render,
            mv_size = ?prepared.inputs.vectors_size,
            has_hudless,
            "reflex 2 frame warp: first frame warped via direct NGX Latewarp"
        );
    }
    Some((output, next_state))
}

/// Restores a warped output texture back to `UNORDERED_ACCESS` after it has been
/// copied or drawn into the swap chain back buffer.
pub(crate) fn finish_output(
    list: &ID3D12GraphicsCommandList,
    output: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
) {
    // SAFETY: open command list, live output texture in `state`.
    unsafe {
        list.ResourceBarrier(&[transition(output, state, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
}

fn create_state(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    ngx: &crate::dlss::Ngx,
    size: [u32; 2],
    format: DXGI_FORMAT,
) -> Option<State> {
    let [w, h] = size;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut outs = Vec::with_capacity(4);
    for _ in 0..4 {
        let mut res: Option<ID3D12Resource> = None;
        // SAFETY: valid device and texture desc.
        if let Err(e) = unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut res,
            )
        } {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    error = %e,
                    width = w,
                    height = h,
                    format = format.0,
                    "reflex 2 frame warp: failed to create UAV output texture (said once)"
                );
            }
            return None;
        }
        outs.push(res?);
    }
    let outputs: [ID3D12Resource; 4] = outs.try_into().ok()?;

    let _guard = crate::dlss::lock();
    let mut params = std::ptr::null_mut();
    // SAFETY: NGX parameter allocation.
    let rc = unsafe { (ngx.allocate)(&mut params) };
    if rc != 1 || params.is_null() {
        tracing::warn!(result = format_args!("{rc:#x}"), "reflex 2 frame warp: NGX AllocateParameters failed");
        return None;
    }
    let map = crate::dlss::Map { params, layout: ngx.layout };
    map.set_u32(c"Latewarp.Output.Width", w);
    map.set_u32(c"Latewarp.Output.Height", h);

    let mut handle = std::ptr::null_mut();
    // SAFETY: open command list, valid parameter map.
    let rc = unsafe { (ngx.create)(list.as_raw(), NGX_FEATURE_LATEWARP, params, &mut handle) };
    if rc != 1 || handle.is_null() {
        // SAFETY: clean up allocated parameter map on failure.
        unsafe { (ngx.destroy)(params) };
        tracing::warn!(
            result = format_args!("{rc:#x}"),
            width = w,
            height = h,
            format = format.0,
            "reflex 2 frame warp: NGX CreateFeature(Latewarp) failed"
        );
        return None;
    }
    tracing::info!(
        width = w,
        height = h,
        format = format.0,
        "reflex 2 frame warp: created NGX Latewarp feature"
    );
    Some(State {
        size,
        format,
        feature: Arc::new(LatewarpFeature { handle: handle as usize, params: params as usize }),
        outputs,
    })
}

fn maybe_report_stats() {
    let mut last = LAST_REPORT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(10)) {
        return;
    }
    let first = last.is_none();
    *last = Some(now);
    drop(last);
    if first {
        return;
    }
    let warped = STAT_WARPED.swap(0, Ordering::Relaxed);
    let same_cam = STAT_SAME_CAM.swap(0, Ordering::Relaxed);
    let no_inputs = STAT_NO_INPUTS.swap(0, Ordering::Relaxed);
    let skipped_cut = STAT_SKIPPED_CUT.swap(0, Ordering::Relaxed);
    let with_hudless = STAT_WITH_HUDLESS.swap(0, Ordering::Relaxed);
    let failed = STAT_FAILED.swap(0, Ordering::Relaxed);
    let max_angle_deg = STAT_MAX_ANGLE_MDEG.swap(0, Ordering::Relaxed) as f32 / 1000.0;
    tracing::info!(
        warped,
        same_cam,
        no_inputs,
        skipped_cut,
        with_hudless,
        failed,
        max_angle_deg = format_args!("{max_angle_deg:.3}"),
        "reflex 2 frame warp: last 10s"
    );
}

/// Converts a Clancy right-handed title `Camera` (`[right, up, back, at]`,
/// looking down `-Z`) into left-handed row-vector `(worldToView, viewToClip)`
/// expected by `nvngx_latewarp.dll`, along with forward axis, world position,
/// and vertical FOV in radians.
fn build_lh_camera(
    cam: &Camera,
    dispatch_check: Option<([f32; 2], f32)>,
    depth_inverted: bool,
) -> Option<([[f32; 4]; 4], [[f32; 4]; 4], [f64; 3], [f64; 3], f64)> {
    let m = cam.matrix;
    let axis = |i: usize| [f64::from(m[i][0]), f64::from(m[i][1]), f64::from(m[i][2])];
    let (right, up, back, at) = (axis(0), axis(1), axis(2), axis(3));
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    if ![right, up, back, at].iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < 0.02;
    let ortho = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < 0.02;
    if !(unit(right) && unit(up) && unit(back) && ortho(right, up) && ortho(up, back) && ortho(back, right)) {
        return None;
    }

    const FAR_LIMIT: f64 = 1e30;
    let near = f64::from(cam.near.min(cam.far));
    let far = f64::from(cam.near.max(cam.far));
    let fov = f64::from(cam.fov_degrees).to_radians();
    let aspect = f64::from(cam.aspect);
    if !(near > 0.0 && far > near && fov > 0.01 && fov < 3.1 && aspect > 0.1 && aspect < 10.0) {
        return None;
    }
    if let Some((planes, dispatch_fov)) = dispatch_check {
        let least = f64::from(planes[0].min(planes[1]));
        let most = f64::from(planes[0].max(planes[1]));
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
        if !(close(near, least) && close(far, most) && close(fov, f64::from(dispatch_fov))) {
            return None;
        }
    }

    // Left-handed worldToView (+X right, +Y up, +Z forward = -back), row-vector layout.
    let fwd = [-back[0], -back[1], -back[2]];
    let view = [
        [right[0] as f32, up[0] as f32, fwd[0] as f32, 0.0],
        [right[1] as f32, up[1] as f32, fwd[1] as f32, 0.0],
        [right[2] as f32, up[2] as f32, fwd[2] as f32, 0.0],
        [-dot(at, right) as f32, -dot(at, up) as f32, -dot(at, fwd) as f32, 1.0],
    ];

    // Left-handed viewToClip (+Z forward -> clip.w = +view.z), matching StreamlineProjection.
    let sy = 1.0 / (fov * 0.5).tan();
    let sx = sy / aspect;
    let (a, b) = match (far >= FAR_LIMIT || !far.is_finite(), depth_inverted) {
        (false, false) => (far / (far - near), -near * far / (far - near)),
        (false, true) => (-near / (far - near), near * far / (far - near)),
        (true, false) => (1.0, -near),
        (true, true) => (0.0, near),
    };
    let proj = [
        [sx as f32, 0.0, 0.0, 0.0],
        [0.0, sy as f32, 0.0, 0.0],
        [0.0, 0.0, a as f32, 1.0],
        [0.0, 0.0, b as f32, 0.0],
    ];
    if !view.iter().chain(&proj).flatten().all(|v| v.is_finite()) {
        return None;
    }
    Some((view, proj, fwd, at, fov))
}

/// Detects discontinuous camera cuts (teleports, huge rotation jumps, or abrupt FOV changes).
fn is_camera_cut(
    prev_pos: [f64; 3],
    cur_pos: [f64; 3],
    prev_fwd: [f64; 3],
    cur_fwd: [f64; 3],
    prev_fov: f64,
    cur_fov: f64,
) -> bool {
    let dx = cur_pos[0] - prev_pos[0];
    let dy = cur_pos[1] - prev_pos[1];
    let dz = cur_pos[2] - prev_pos[2];
    if dx * dx + dy * dy + dz * dz > 25.0 * 25.0 {
        return true;
    }
    let cos_angle = prev_fwd[0] * cur_fwd[0] + prev_fwd[1] * cur_fwd[1] + prev_fwd[2] * cur_fwd[2];
    if cos_angle < 0.707 {
        return true;
    }
    (cur_fov - prev_fov).abs() > 0.25 * prev_fov
}

/// Applies an extra yaw rotation in LH view space (`view * rot_y(radians)`),
/// used only when `CLANCY_REFLEX_WARP_TEST_YAW` is set for diagnostics.
fn apply_yaw_lh(view: &[[f32; 4]; 4], radians: f32) -> [[f32; 4]; 4] {
    let (s, c) = radians.sin_cos();
    let rot: [[f32; 4]; 4] = [
        [c, 0.0, s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut out = [[0.0f32; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = (0..4).map(|k| view[i][k] * rot[k][j]).sum();
        }
    }
    out
}

fn matrices_close(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(x, y)| (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0))
}

fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: caller executes ResourceBarrier immediately while `resource` is alive.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

    #[test]
    fn env_parsing_defaults_off_and_clamps_yaw() {
        assert!(!parse_bool_env(None));
        assert!(!parse_bool_env(Some("")));
        assert!(!parse_bool_env(Some("0")));
        assert!(!parse_bool_env(Some("false")));
        assert!(parse_bool_env(Some("1")));
        assert!(parse_bool_env(Some("TRUE")));
        assert!(parse_bool_env(Some("on")));

        assert_eq!(parse_test_yaw(None), 0.0);
        assert_eq!(parse_test_yaw(Some("bad")), 0.0);
        assert_eq!(parse_test_yaw(Some("5.5")), 5.5);
        assert_eq!(parse_test_yaw(Some("99.0")), 30.0);
        assert_eq!(parse_test_yaw(Some("-99.0")), -30.0);
    }

    #[test]
    fn lh_camera_converts_right_handed_basis_and_depth_correctly() {
        // Camera at (10, 2, 5) looking down -Z (standard RH identity orientation: back = +Z).
        let cam = Camera {
            matrix: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [10.0, 2.0, 5.0, 1.0],
            ],
            near: 0.2,
            far: 1000.0,
            fov_degrees: 60.0,
            aspect: 16.0 / 9.0,
        };
        let (view, proj, fwd, pos, _fov) =
            build_lh_camera(&cam, Some(([1000.0, 0.2], 60.0_f32.to_radians())), true).unwrap();
        assert_eq!(fwd, [0.0, 0.0, -1.0]);
        assert_eq!(pos, [10.0, 2.0, 5.0]);
        // World point 10 units in front of camera is (10, 2, -5) -> LH view space (0, 0, +10).
        let p = [10.0f32, 2.0, -5.0, 1.0];
        let mut v = [0.0f32; 4];
        for j in 0..4 {
            v[j] = (0..4).map(|i| p[i] * view[i][j]).sum();
        }
        assert!(v[0].abs() < 1e-5 && v[1].abs() < 1e-5 && (v[2] - 10.0).abs() < 1e-5);
        // Inverted depth at near=0.2 -> 1.0, at far=1000.0 -> 0.0.
        let z_near = proj[2][2] + proj[3][2] / 0.2;
        let z_far = proj[2][2] + proj[3][2] / 1000.0;
        assert!((z_near - 1.0).abs() < 1e-5);
        assert!(z_far.abs() < 1e-5);
        assert_eq!(proj[2][3], 1.0);
    }

    #[test]
    fn camera_cut_detector_catches_teleports_and_large_rotations() {
        assert!(!is_camera_cut([0.0; 3], [0.5, 0.0, 0.0], [0.0, 0.0, 1.0], [0.1, 0.0, 0.995], 1.0, 1.0));
        assert!(is_camera_cut([0.0; 3], [50.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 1.0, 1.0));
        assert!(is_camera_cut([0.0; 3], [0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 1.0, 1.0));
        assert!(is_camera_cut([0.0; 3], [0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 1.0, 1.5));
    }

    #[test]
    #[ignore = "hardware smoke test: requires CLANCY_LATEWARP_SMOKE_DIR with local nvngx_latewarp.dll"]
    fn ngx_latewarp_hardware_smoke_test() {
        let dir = std::env::var("CLANCY_LATEWARP_SMOKE_DIR").expect("set CLANCY_LATEWARP_SMOKE_DIR");
        let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
        let adapter: IDXGIAdapter1 =
            unsafe { factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }.unwrap();
        let desc = unsafe { adapter.GetDesc1() }.unwrap();
        let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned();
        eprintln!("Adapter: {name}");

        let mut dev: Option<ID3D12Device> = None;
        unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut dev) }.unwrap();
        let device = dev.unwrap();

        let ngx = crate::dlss::init_ngx_for_test(&device, &dir).expect("NGX init");
        let mut caps = std::ptr::null_mut();
        let rc = unsafe { (ngx.capability)(&mut caps) };
        assert_eq!(rc, 1, "GetCapabilityParameters failed: {rc:#x}");
        let cap_map = crate::dlss::Map { params: caps, layout: ngx.layout };
        let avail = cap_map.get_i32(c"Latewarp.Available");
        let old_drv = cap_map.get_i32(c"Latewarp.NeedsUpdatedDriver");
        let min_maj = cap_map.get_u32(c"Latewarp.MinDriverVersionMajor");
        let min_min = cap_map.get_u32(c"Latewarp.MinDriverVersionMinor");
        let init_rc = cap_map.get_i32(c"Latewarp.FeatureInitResult");
        unsafe { (ngx.destroy)(caps) };
        eprintln!(
            "NGX Latewarp caps: Available={avail:?} NeedsUpdatedDriver={old_drv:?} MinDriver={min_maj:?}.{min_min:?} FeatureInitResult={init_rc:?}"
        );
        assert_eq!(old_drv, Some(0), "Driver update required!");
        assert_eq!(avail, Some(1), "Latewarp.Available != 1");

        // Test all three Clancy swap-chain formats (SDR RGBA8, 10-bit R10G10B10A2, HDR RGBA16F)
        // AND render-resolution Depth/MV (340x170 -> 512x256, matching GTA VI's DLSS ratio)
        // AND Backbuffer baked-UI preservation (red UI box at x=64 stays unwarped while white
        // scene stripe at x=256 shifts left under 5-degree yaw).
        let (w, h) = (512u32, 256u32);
        let (rw, rh) = (340u32, 170u32);
        let qdesc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&qdesc) }.unwrap();
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap();
        let mut fence_val = 0u64;

        let make_tex = |tw: u32, th: u32, fmt: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS, init: D3D12_RESOURCE_STATES| -> ID3D12Resource {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let rdesc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(tw),
                Height: th,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: fmt,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: flags,
                ..Default::default()
            };
            let mut res: Option<ID3D12Resource> = None;
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &rdesc, init, None, &mut res) }.unwrap();
            res.unwrap()
        };
        let make_buf = |size: u64, heap_type: D3D12_HEAP_TYPE, init: D3D12_RESOURCE_STATES| -> ID3D12Resource {
            let heap = D3D12_HEAP_PROPERTIES { Type: heap_type, ..Default::default() };
            let rdesc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_UNKNOWN,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut res: Option<ID3D12Resource> = None;
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &rdesc, init, None, &mut res) }.unwrap();
            res.unwrap()
        };

        let formats = [
            ("R8G8B8A8_UNORM", DXGI_FORMAT_R8G8B8A8_UNORM, 4usize),
            ("R10G10B10A2_UNORM", DXGI_FORMAT_R10G10B10A2_UNORM, 4usize),
            ("R16G16B16A16_FLOAT", DXGI_FORMAT_R16G16B16A16_FLOAT, 8usize),
        ];

        for (label, fmt, bpp) in formats {
            let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
            let list: ID3D12GraphicsCommandList =
                unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();

            let output = make_tex(w, h, fmt, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let hudless = make_tex(w, h, fmt, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let backbuf = make_tex(w, h, fmt, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let depth = make_tex(rw, rh, DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let mvec = make_tex(rw, rh, DXGI_FORMAT_R16G16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);

            let color_pitch = ((w as usize * bpp + 255) & !255) as usize;
            let depth_pitch = ((rw as usize * 4 + 255) & !255) as usize;
            let up_hud = make_buf((color_pitch * h as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let up_bb = make_buf((color_pitch * h as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let up_depth = make_buf((depth_pitch * rh as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let readback = make_buf((color_pitch * h as usize) as u64, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);

            let write_pixel = |buf: &mut [u8], o: usize, white: bool| {
                if fmt == DXGI_FORMAT_R8G8B8A8_UNORM {
                    buf[o..o + 4].copy_from_slice(if white { &[255, 255, 255, 255] } else { &[255, 0, 0, 255] });
                } else if fmt == DXGI_FORMAT_R10G10B10A2_UNORM {
                    let v: u32 = if white { 0xFFFF_FFFF } else { 0xC000_03FF };
                    buf[o..o + 4].copy_from_slice(&v.to_le_bytes());
                } else {
                    // f16 1.0 = 0x3C00
                    let px: [u16; 4] = if white { [0x3C00, 0x3C00, 0x3C00, 0x3C00] } else { [0x3C00, 0, 0, 0x3C00] };
                    for (k, c) in px.iter().enumerate() {
                        buf[o + k * 2..o + k * 2 + 2].copy_from_slice(&c.to_le_bytes());
                    }
                }
            };
            unsafe {
                let mut p = std::ptr::null_mut();
                up_hud.Map(0, None, Some(&mut p)).unwrap();
                let s_hud = std::slice::from_raw_parts_mut(p as *mut u8, color_pitch * h as usize);
                s_hud.fill(0);
                for y in 0..h as usize {
                    for x in (w as usize / 2 - 4)..(w as usize / 2 + 4) {
                        write_pixel(s_hud, y * color_pitch + x * bpp, true);
                    }
                }
                let mut p2 = std::ptr::null_mut();
                up_bb.Map(0, None, Some(&mut p2)).unwrap();
                let s_bb = std::slice::from_raw_parts_mut(p2 as *mut u8, color_pitch * h as usize);
                s_bb.copy_from_slice(s_hud);
                // Baked UI red box at x = 60..76, y = 120..136 (present only in Backbuffer, NOT in HudlessColor).
                for y in 120..136usize {
                    for x in 60..76usize {
                        write_pixel(s_bb, y * color_pitch + x * bpp, false);
                    }
                }
                up_hud.Unmap(0, None);
                up_bb.Unmap(0, None);

                let mut dp = std::ptr::null_mut();
                up_depth.Map(0, None, Some(&mut dp)).unwrap();
                let dslice = std::slice::from_raw_parts_mut(dp as *mut u8, depth_pitch * rh as usize);
                let dval = 0.05_f32.to_le_bytes();
                for y in 0..rh as usize {
                    for x in 0..rw as usize {
                        dslice[y * depth_pitch + x * 4..y * depth_pitch + x * 4 + 4].copy_from_slice(&dval);
                    }
                }
                up_depth.Unmap(0, None);
            }

            let copy_tex = |dst: &ID3D12Resource, src: &ID3D12Resource, tw: u32, th: u32, tfmt: DXGI_FORMAT, pitch: usize| {
                let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: unsafe { std::mem::transmute_copy(dst) },
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: unsafe { std::mem::transmute_copy(src) },
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: tfmt, Width: tw, Height: th, Depth: 1, RowPitch: pitch as u32 },
                        },
                    },
                };
                unsafe { list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None) };
                std::mem::forget(dst_loc);
                std::mem::forget(src_loc);
            };

            copy_tex(&hudless, &up_hud, w, h, fmt, color_pitch);
            copy_tex(&backbuf, &up_bb, w, h, fmt, color_pitch);
            copy_tex(&depth, &up_depth, rw, rh, DXGI_FORMAT_R32_FLOAT, depth_pitch);
            unsafe {
                list.ResourceBarrier(&[
                    transition(&hudless, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                    transition(&backbuf, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                    transition(&depth, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                ]);
            }

            let mut params = std::ptr::null_mut();
            assert_eq!(unsafe { (ngx.allocate)(&mut params) }, 1);
            let map = crate::dlss::Map { params, layout: ngx.layout };
            map.set_u32(c"Latewarp.Output.Width", w);
            map.set_u32(c"Latewarp.Output.Height", h);

            let mut handle = std::ptr::null_mut();
            let rc = unsafe { (ngx.create)(list.as_raw(), NGX_FEATURE_LATEWARP, params, &mut handle) };
            assert_eq!(rc, 1, "{label}: CreateFeature(Latewarp) failed: {rc:#x}");

            let aspect = w as f32 / h as f32;
            let fy = 1.0 / (0.5_f32).tan();
            let fx = fy / aspect;
            let proj: [[f32; 4]; 4] = [[fx, 0.0, 0.0, 0.0], [0.0, fy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.1, 0.0]];
            let id: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
            let rot = apply_yaw_lh(&id, 5.0_f32.to_radians());

            map.set_resource(c"Output", output.as_raw());
            map.set_resource(c"Latewarp.HudlessColor", hudless.as_raw());
            map.set_resource(c"Latewarp.Backbuffer", backbuf.as_raw());
            map.set_resource(c"Depth", depth.as_raw());
            map.set_resource(c"MotionVectors", mvec.as_raw());
            map.set_u32(c"Latewarp.Output.Subrect.Width", w);
            map.set_u32(c"Latewarp.Output.Subrect.Height", h);
            map.set_u32(c"Latewarp.HudlessColor.Subrect.Width", w);
            map.set_u32(c"Latewarp.HudlessColor.Subrect.Height", h);
            map.set_u32(c"Latewarp.Backbuffer.Subrect.Width", w);
            map.set_u32(c"Latewarp.Backbuffer.Subrect.Height", h);
            map.set_u32(c"Latewarp.Depth.Subrect.Width", rw);
            map.set_u32(c"Latewarp.Depth.Subrect.Height", rh);
            map.set_u32(c"Latewarp.MV.Subrect.Width", rw);
            map.set_u32(c"Latewarp.MV.Subrect.Height", rh);
            map.set_i32(c"Latewarp.DepthInverted", 1);
            map.set_i32(c"Latewarp.IsRenderedFrame", 0);
            map.set_u32(c"Latewarp.FrameID", 1);
            map.set_u32(c"Latewarp.UsePremultiplyUIAlpha", 0);
            map.set_f32(c"Jitter.Offset.X", 0.0);
            map.set_f32(c"Jitter.Offset.Y", 0.0);
            map.set_pointer(c"Latewarp.WorldToViewMatrix", (&raw const rot).cast::<c_void>());
            map.set_pointer(c"Latewarp.ViewToClipMatrix", (&raw const proj).cast::<c_void>());
            map.set_pointer(c"Latewarp.PrevRenderedWorldToViewMatrix", (&raw const id).cast::<c_void>());
            map.set_pointer(c"Latewarp.PrevRenderedViewToClipMatrix", (&raw const proj).cast::<c_void>());

            let rc = unsafe { (ngx.evaluate)(list.as_raw(), handle, params, std::ptr::null()) };
            assert_eq!(rc, 1, "{label}: EvaluateFeature(Latewarp) failed: {rc:#x}");

            unsafe {
                list.ResourceBarrier(&[transition(
                    &output,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
            }
            let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: unsafe { std::mem::transmute_copy(&output) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: unsafe { std::mem::transmute_copy(&readback) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: fmt, Width: w, Height: h, Depth: 1, RowPitch: color_pitch as u32 },
                    },
                },
            };
            unsafe { list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None) };
            std::mem::forget(src_loc);
            std::mem::forget(dst_loc);
            unsafe { list.Close() }.unwrap();

            fence_val += 1;
            unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
            unsafe { queue.Signal(&fence, fence_val) }.unwrap();
            unsafe { fence.SetEventOnCompletion(fence_val, event) }.unwrap();
            unsafe { WaitForSingleObject(event, INFINITE) };
            unsafe { device.GetDeviceRemovedReason() }.expect("GPU device removed");

            let read_rg = |buf: &[u8], o: usize| -> (f32, f32) {
                if fmt == DXGI_FORMAT_R8G8B8A8_UNORM {
                    (buf[o] as f32 / 255.0, buf[o + 1] as f32 / 255.0)
                } else if fmt == DXGI_FORMAT_R10G10B10A2_UNORM {
                    let v = u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
                    ((v & 0x3FF) as f32 / 1023.0, ((v >> 10) & 0x3FF) as f32 / 1023.0)
                } else {
                    let r = u16::from_le_bytes(buf[o..o + 2].try_into().unwrap());
                    let g = u16::from_le_bytes(buf[o + 2..o + 4].try_into().unwrap());
                    (if r >= 0x3800 { 1.0 } else { 0.0 }, if g >= 0x3800 { 1.0 } else { 0.0 })
                }
            };
            let mut white_xs = Vec::new();
            let mut ui_red_xs = Vec::new();
            unsafe {
                let mut p = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut p)).unwrap();
                let slice = std::slice::from_raw_parts(p as *const u8, color_pitch * h as usize);
                let y = h as usize / 2;
                for x in 0..w as usize {
                    let (r, g) = read_rg(slice, y * color_pitch + x * bpp);
                    if r > 0.5 && g > 0.5 {
                        white_xs.push(x);
                    } else if r > 0.5 && g < 0.2 {
                        ui_red_xs.push(x);
                    }
                }
                readback.Unmap(0, None);
            }
            let white_center = white_xs.iter().sum::<usize>() / white_xs.len().max(1);
            let ui_center = ui_red_xs.iter().sum::<usize>() / ui_red_xs.len().max(1);
            eprintln!(
                "[{label}] scene stripe 256 -> {white_center} (count {}), baked UI box 68 -> {ui_center} (count {})",
                white_xs.len(),
                ui_red_xs.len()
            );
            assert!(!white_xs.is_empty(), "{label}: no warped scene pixels");
            assert_ne!(white_center, w as usize / 2, "{label}: scene stripe did not warp");
            assert!(!ui_red_xs.is_empty(), "{label}: baked UI disappeared");
            assert!((ui_center as isize - 68).abs() <= 2, "{label}: baked UI warped instead of staying fixed (got {ui_center})");

            unsafe { (ngx.release)(handle) };
            unsafe { (ngx.destroy)(params) };
        }
        eprintln!("=== ALL 3 FORMATS (RGBA8 / R10G10B10A2 / RGBA16F HDR) + RENDER-RES DEPTH + BAKED-UI PRESERVATION PASSED ===");
    }
}
