//! NVIDIA DLSS Ray Reconstruction (`NVSDK_NGX_Feature_RayReconstruction = 13`)
//! via direct NGX.
//!
//! Opt-in (`CLANCY_DLSS_RR=1`, off by default with zero overhead when off).
//! Uses Clancy's existing NGX session ([`crate::dlss::ngx`]) and a user-supplied
//! local `nvngx_dlssd.dll` placed in `CLANCY_DLSS_PATH` or `<exe>\dlss` — no
//! third-party DLL is ever bundled or tracked in this repository.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows::core::Interface;

use crate::dlss::{Map, Ngx, Params, init_result_text, lock, ngx, result_text, succeeded};

/// `NVSDK_NGX_Feature_RayReconstruction` (`nvsdk_ngx_defs.h`).
pub const NGX_FEATURE_RAY_RECONSTRUCTION: i32 = 13;

// `NVSDK_NGX_DLSS_Feature_Flags` (`nvsdk_ngx_defs.h`).
pub const DLSS_IS_HDR: i32 = 1 << 0;
pub const DLSS_MV_LOW_RES: i32 = 1 << 1;
pub const DLSS_MV_JITTERED: i32 = 1 << 2;
pub const DLSS_DEPTH_INVERTED: i32 = 1 << 3;
pub const DLSS_AUTO_EXPOSURE: i32 = 1 << 6;

// `NVSDK_NGX_RayReconstruction_Hint_Render_Preset` (`nvsdk_ngx_defs.h`).
pub const PRESET_DEFAULT: u32 = 0;
pub const PRESET_D: u32 = 4;
pub const PRESET_E: u32 = 5;
pub const PRESET_F: u32 = 6;
/// Default Ray Reconstruction preset requested when `CLANCY_DLSS_RR_PRESET` is unset.
/// `PRESET_F` (6) explicitly selects NVIDIA's Transformer RR model (`CLANCY_DLSS_RR_PRESET=0`
/// still delegates to NGX's built-in default).
pub const DEFAULT_PRESET: u32 = PRESET_F;

/// `NVSDK_NGX_DLSS_Denoise_Mode` (`DLSS.Denoise.Mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DenoiseMode {
    /// Disable denoising (pass-through).
    Off = 0,
    /// Unified deep-learning denoising + upscaling (`DLUnified`).
    DlUnified = 1,
}

/// `NVSDK_NGX_DLSS_Roughness_Mode` (`DLSS.Roughness.Mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum RoughnessMode {
    /// Roughness is provided in a separate `GBuffer.Roughness` texture.
    Unpacked = 0,
    /// Roughness is packed in the W channel of `GBuffer.Normals`.
    PackedInNormalsW = 1,
}

/// `NVSDK_NGX_DLSS_Depth_Type` (`DLSS.Use.HW.Depth`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DepthType {
    /// Linear view-space depth.
    Linear = 0,
    /// Hardware NDC depth buffer (optionally reversed-Z via `DLSS_DEPTH_INVERTED`).
    Hardware = 1,
}

/// User preference states for `WANTED`.
const WANT_UNSET: u8 = 0;
const WANT_OFF: u8 = 1;
const WANT_ON: u8 = 2;

/// Capability probe states for `CAPABLE`.
const CAP_UNCHECKED: u8 = 0;
const CAP_READY: u8 = 1;
const CAP_UNAVAILABLE: u8 = 2;

/// Sentinel for `PRESET` indicating fallback to `CLANCY_DLSS_RR_PRESET` / [`DEFAULT_PRESET`].
const PRESET_UNSET: u32 = u32::MAX;

/// User preference (`WANT_UNSET` falls back to `CLANCY_DLSS_RR` env var).
static WANTED: AtomicU8 = AtomicU8::new(WANT_UNSET);
/// Live preset override (`PRESET_UNSET` falls back to `CLANCY_DLSS_RR_PRESET` / [`DEFAULT_PRESET`]).
static PRESET: AtomicU32 = AtomicU32::new(PRESET_UNSET);
/// Monotonic counter bumped on live RR toggle, preset switch, or frame reset so
/// `dlss.rs` always pulses `Reset = 1` and clears any stale refusal cache.
static STATE_GEN: AtomicU64 = AtomicU64::new(0);
/// Cached NGX Ray Reconstruction probe status.
static CAPABLE: AtomicU8 = AtomicU8::new(CAP_UNCHECKED);
static UNAVAILABLE_REASON: Mutex<Option<String>> = Mutex::new(None);
/// True when DLSS Ray Reconstruction is opted in AND NGX probed ready.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Frames evaluated by DLSS Ray Reconstruction in this session (since last toggle).
static EVALUATED: AtomicU64 = AtomicU64::new(0);
/// Frames where DLSS-RR fell back to standard DLSS-SR (missing G-buffer / unpack / NGX error).
static FALLBACKS: AtomicU64 = AtomicU64::new(0);
/// Most recent fallback reason (for F10 status); logged once per distinct reason.
static LAST_FALLBACK: Mutex<Option<String>> = Mutex::new(None);
/// True while the most recent dispatch ran on DLSS-RR rather than falling back to SR.
static LAST_EVAL_OK: AtomicBool = AtomicBool::new(false);
/// True when the most recent successful RR evaluation had a valid `SpecularHitDistance`.
static LAST_HAS_HIT_DISTANCE: AtomicBool = AtomicBool::new(false);
/// True when the most recent successful RR evaluation had valid RH camera matrices.
static LAST_HAS_CAMERA: AtomicBool = AtomicBool::new(false);

/// Records a successful DLSS Ray Reconstruction frame evaluation.
#[inline]
pub(crate) fn note_evaluated(has_camera: bool, has_hit_distance: bool, reactive_source: &'static str) {
    let prev = EVALUATED.fetch_add(1, Ordering::Relaxed);
    LAST_EVAL_OK.store(true, Ordering::Relaxed);
    let prev_hit = LAST_HAS_HIT_DISTANCE.swap(has_hit_distance, Ordering::Relaxed);
    let prev_cam = LAST_HAS_CAMERA.swap(has_camera, Ordering::Relaxed);
    if prev == 0 {
        tracing::info!(
            preset = preset_name(preset()),
            camera = has_camera,
            hit_distance = has_hit_distance,
            reactive = reactive_source,
            "DLSS Ray Reconstruction: first frame evaluated via direct NGX"
        );
    } else if prev_hit != has_hit_distance {
        tracing::info!(
            preset = preset_name(preset()),
            hit_distance = has_hit_distance,
            prev_hit_distance = prev_hit,
            camera = has_camera,
            "DLSS Ray Reconstruction: SpecularHitDistance state changed"
        );
    } else if prev_cam != has_camera {
        tracing::info!(
            preset = preset_name(preset()),
            camera = has_camera,
            prev_camera = prev_cam,
            hit_distance = has_hit_distance,
            "DLSS Ray Reconstruction: camera matrix state changed"
        );
    }
}

/// Records a fallback from DLSS Ray Reconstruction to standard DLSS-SR for the
/// current frame. Logs a warning once per distinct reason (no per-frame spam).
pub(crate) fn note_fallback(reason: &str) {
    FALLBACKS.fetch_add(1, Ordering::Relaxed);
    LAST_EVAL_OK.store(false, Ordering::Relaxed);
    if let Ok(mut guard) = LAST_FALLBACK.lock()
        && guard.as_deref() != Some(reason)
    {
        tracing::warn!(reason, "DLSS Ray Reconstruction: falling back to DLSS-SR (said once per reason)");
        *guard = Some(reason.to_owned());
    }
}

/// Number of frames evaluated by DLSS Ray Reconstruction since enabled.
#[inline]
pub fn evaluated_count() -> u64 {
    EVALUATED.load(Ordering::Relaxed)
}

/// Number of frames that fell back from DLSS-RR to DLSS-SR since enabled.
#[inline]
pub fn fallback_count() -> u64 {
    FALLBACKS.load(Ordering::Relaxed)
}

/// Whether `CLANCY_DLSS_RR=1` was set in the process environment.
fn env_requested() -> bool {
    static REQ: OnceLock<bool> = OnceLock::new();
    *REQ.get_or_init(|| parse_bool_env(std::env::var("CLANCY_DLSS_RR").ok().as_deref()))
}

fn parse_bool_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
    })
}

/// Whether the user currently wants DLSS Ray Reconstruction enabled.
/// Zero locks or allocations on the hot path (1 atomic + 1 OnceLock load).
#[inline]
pub fn requested() -> bool {
    match WANTED.load(Ordering::Acquire) {
        WANT_ON => true,
        WANT_OFF => false,
        _ => env_requested(),
    }
}

/// True when DLSS Ray Reconstruction is opted in and NGX probed ready.
#[inline]
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// True once NGX Ray Reconstruction has been probed ready (`CAP_READY`).
///
/// Used by `crate::gbuffer::should_track` to keep lightweight hit-distance and
/// specular normal/roughness capture warm across live RR OFF <-> ON toggles,
/// while remaining a single relaxed atomic `false` (zero overhead) when RR has
/// never been enabled.
#[inline]
pub fn capable() -> bool {
    CAPABLE.load(Ordering::Acquire) == CAP_READY
}

/// Monotonic generation bumped on live RR toggle, preset switch, or frame reset.
#[inline]
pub(crate) fn state_generation() -> u64 {
    STATE_GEN.load(Ordering::Acquire)
}

/// Notifies DLSS-RR runtime state of a title frame reset (F10 upscaler/scale/resolution
/// reset) so temporal history pulses `Reset = 1` and diagnostics re-log cleanly.
pub(crate) fn note_frame_reset() {
    STATE_GEN.fetch_add(1, Ordering::AcqRel);
    LAST_HAS_HIT_DISTANCE.store(false, Ordering::Relaxed);
    LAST_HAS_CAMERA.store(false, Ordering::Relaxed);
}

/// Whether the opt-in synthetic HDR-luma reactive mask is enabled
/// (`CLANCY_DLSS_RR_REACTIVE=hdr`). Off by default because GTA VI's un-exposed
/// physical HDR radiance exceeds fixed luma thresholds across ~70% of the frame,
/// which would otherwise force `Bias.Current.Color.Mask` to discard temporal history.
#[inline]
pub fn synthetic_reactive_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        parse_reactive_env(std::env::var("CLANCY_DLSS_RR_REACTIVE").ok().as_deref())
    })
}

fn parse_reactive_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "hdr" | "hdr-luma" | "luma" | "1" | "on" | "true" | "yes"
        )
    })
}

/// Whether `DLSSD.SpecularHitDistance` capture/binding is enabled
/// (`CLANCY_DLSS_RR_HIT_DIST`, on by default; set to `0`/`off`/`false`/`no` for A/B testing).
#[inline]
pub fn hit_distance_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        parse_hit_dist_env(std::env::var("CLANCY_DLSS_RR_HIT_DIST").ok().as_deref())
    })
}

fn parse_hit_dist_env(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    })
}

/// Live toggle for DLSS Ray Reconstruction (settings menu or programmatic).
/// Probes NGX lazily on the first live enable if NGX is already initialized.
pub fn set(on: bool) {
    let next = if on { WANT_ON } else { WANT_OFF };
    let prev = WANTED.swap(next, Ordering::AcqRel);
    if prev != next {
        STATE_GEN.fetch_add(1, Ordering::AcqRel);
    }
    if !on {
        ACTIVE.store(false, Ordering::Release);
        EVALUATED.store(0, Ordering::Relaxed);
        FALLBACKS.store(0, Ordering::Relaxed);
        LAST_EVAL_OK.store(false, Ordering::Relaxed);
        LAST_HAS_HIT_DISTANCE.store(false, Ordering::Relaxed);
        LAST_HAS_CAMERA.store(false, Ordering::Relaxed);
        if let Ok(mut guard) = LAST_FALLBACK.lock() {
            *guard = None;
        }
        return;
    }
    match CAPABLE.load(Ordering::Acquire) {
        CAP_READY => ACTIVE.store(true, Ordering::Release),
        CAP_UNAVAILABLE => ACTIVE.store(false, Ordering::Release),
        _ => {
            if ngx().is_some() {
                let _ = ensure_probed();
            }
        }
    }
}

/// Human-readable status for diagnostics or the settings menu.
pub fn status() -> String {
    if !requested() {
        return String::new();
    }
    match CAPABLE.load(Ordering::Acquire) {
        CAP_READY => {
            if LAST_EVAL_OK.load(Ordering::Relaxed) {
                let hit = if !hit_distance_enabled() {
                    ", hit-dist off"
                } else if LAST_HAS_HIT_DISTANCE.load(Ordering::Relaxed) {
                    ", hit-dist"
                } else {
                    ", no hit-dist"
                };
                format!("on (direct NGX, preset {}{hit})", preset_name(preset()))
            } else if FALLBACKS.load(Ordering::Relaxed) > 0 {
                let why = LAST_FALLBACK
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_else(|| "missing G-buffer".to_owned());
                format!("fallback to DLSS-SR ({why})")
            } else {
                format!("on (direct NGX, preset {})", preset_name(preset()))
            }
        }
        CAP_UNAVAILABLE => {
            let why = UNAVAILABLE_REASON
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| "needs local nvngx_dlssd.dll".to_owned());
            format!("unavailable: {why}")
        }
        _ => "pending NGX init".to_owned(),
    }
}

/// Environment-configured Ray Reconstruction preset (`CLANCY_DLSS_RR_PRESET`),
/// parsed once; defaults to [`DEFAULT_PRESET`] (`PRESET_F`).
fn env_preset() -> u32 {
    static ENV_PRESET: OnceLock<u32> = OnceLock::new();
    *ENV_PRESET.get_or_init(|| {
        let value = std::env::var("CLANCY_DLSS_RR_PRESET").ok();
        parse_preset(value.as_deref()).unwrap_or_else(|v| {
            tracing::warn!(
                "CLANCY_DLSS_RR_PRESET=\"{v}\" is not a valid NGX RR preset (A to O, or 0 to 15): preset {} is used",
                preset_name(DEFAULT_PRESET)
            );
            DEFAULT_PRESET
        })
    })
}

/// The active Ray Reconstruction preset (`0` = NGX default, `4` = D, `5` = E, `6` = F).
/// Uses any live F10/programmatic override set via [`set_preset`], falling back to
/// `CLANCY_DLSS_RR_PRESET` or [`DEFAULT_PRESET`] (`PRESET_F`).
#[inline]
pub fn preset() -> u32 {
    match PRESET.load(Ordering::Acquire) {
        PRESET_UNSET => env_preset(),
        p => p,
    }
}

/// Live setter for the Ray Reconstruction preset (`None` restores default /
/// `CLANCY_DLSS_RR_PRESET`; `Some(n)` clamps to `0..=15` and recreates the
/// NGX RR feature + pulses `Reset = 1` on the next dispatch when changed).
pub fn set_preset(value: Option<u32>) {
    let before = preset();
    let stored = match value {
        Some(n) if n <= 15 => n,
        Some(_) => DEFAULT_PRESET,
        None => PRESET_UNSET,
    };
    PRESET.store(stored, Ordering::Release);
    let after = preset();
    if before != after {
        STATE_GEN.fetch_add(1, Ordering::AcqRel);
        tracing::info!(
            from = preset_name(before),
            to = preset_name(after),
            "DLSS Ray Reconstruction: preset changed (feature will recreate cleanly)"
        );
    }
}

/// Parses `CLANCY_DLSS_RR_PRESET`: `A`..`O` map to 1..=15, `auto`/`default` map
/// to `0`, numeric `0`..=`15` are taken as-is, empty/unset yields [`DEFAULT_PRESET`].
fn parse_preset(value: Option<&str>) -> Result<u32, &str> {
    let v = value.unwrap_or("").trim();
    if v.is_empty() {
        return Ok(DEFAULT_PRESET);
    }
    if v.eq_ignore_ascii_case("auto") {
        return Ok(PRESET_DEFAULT);
    }
    match v.parse::<u32>() {
        Ok(n @ 0..=15) => Ok(n),
        Ok(_) => Err(v),
        Err(_) => match v.to_ascii_uppercase().as_bytes() {
            [c @ b'A'..=b'O'] => Ok(u32::from(c - b'A') + 1),
            _ => Err(v),
        },
    }
}

/// Validates a row-major, row-vector right-handed `WorldToViewMatrix`
/// (`v_view = v_world * M`):
/// - All 16 elements finite
/// - Affine right column `[0, 0, 0, 1]` (tolerance `1e-4`)
/// - Orthonormal 3x3 rotation submatrix (tolerance `0.02`, matching `dlssfg::View`)
/// - Positive determinant `det(R) > 0.9` (proper right-handed rotation matching
///   RAGE's Z-up world-space normals without chirality flip)
pub fn validate_w2v_rh(m: &[[f32; 4]; 4]) -> bool {
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return false;
    }
    if m[0][3].abs() > 1e-4
        || m[1][3].abs() > 1e-4
        || m[2][3].abs() > 1e-4
        || (m[3][3] - 1.0).abs() > 1e-4
    {
        return false;
    }
    let col = |j: usize| [f64::from(m[0][j]), f64::from(m[1][j]), f64::from(m[2][j])];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (c0, c1, c2) = (col(0), col(1), col(2));
    for c in [c0, c1, c2] {
        if (dot(c, c) - 1.0).abs() > 0.02 {
            return false;
        }
    }
    if dot(c0, c1).abs() > 0.02 || dot(c1, c2).abs() > 0.02 || dot(c2, c0).abs() > 0.02 {
        return false;
    }
    let cross = [
        c0[1] * c1[2] - c0[2] * c1[1],
        c0[2] * c1[0] - c0[0] * c1[2],
        c0[0] * c1[1] - c0[1] * c1[0],
    ];
    let det = dot(cross, c2);
    det > 0.9
}

/// Validates a row-major, row-vector right-handed `ViewToClipMatrix`
/// (`v_clip = v_view * M`):
/// - All 16 elements finite
/// - Positive focal scales (`m[0][0] > 0`, `m[1][1] > 0`)
/// - Right-handed perspective divide `w_clip = -z_view` (`m[2][3] ≈ -1.0`, `m[3][3] ≈ 0.0`)
/// - Reversed-Z (`depth_inverted`): `m[2][2] >= 0.0` and `m[3][2] > 0.0`
/// - Standard-Z (`!depth_inverted`): `m[2][2] <= -1.0` and `m[3][2] < 0.0`
pub fn validate_v2c_rh(m: &[[f32; 4]; 4], depth_inverted: bool) -> bool {
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return false;
    }
    if m[0][0] <= 0.0 || m[1][1] <= 0.0 {
        return false;
    }
    if (m[2][3] + 1.0).abs() > 1e-4 || m[3][3].abs() > 1e-4 {
        return false;
    }
    if depth_inverted {
        m[2][2] >= 0.0 && m[3][2] > 0.0
    } else {
        m[2][2] <= -1.0 && m[3][2] < 0.0
    }
}

/// Human-readable label for a Ray Reconstruction preset value.
pub fn preset_name(preset: u32) -> String {
    match preset {
        0 => "default".to_owned(),
        1..=15 => char::from(b'A' + (preset - 1) as u8).to_string(),
        n => n.to_string(),
    }
}

/// `NVSDK_NGX_PerfQuality_Value` derived from a render-to-output width ratio.
pub fn perf_quality(ratio: f32) -> i32 {
    match ratio {
        r if r >= 0.98 => 5, // DLAA
        r if r >= 0.65 => 2, // MaxQuality (0.667)
        r if r >= 0.57 => 1, // Balanced (0.58)
        r if r >= 0.49 => 0, // MaxPerf (0.5)
        _ => 3,              // UltraPerformance (0.333)
    }
}

/// Result of querying NGX capability parameters for `SuperSamplingDenoising`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub available: bool,
    pub needs_updated_driver: bool,
    pub min_driver_major: u32,
    pub min_driver_minor: u32,
    pub feature_init_result: Option<i32>,
}

/// Probes NGX Ray Reconstruction capabilities against the global NGX session.
pub fn probe() -> Result<Capabilities, String> {
    let ngx = ngx().ok_or("NGX is not ready (requires DLSS/NGX initialized)")?;
    probe_with(ngx)
}

/// Probes NGX Ray Reconstruction capabilities against an explicit NGX instance.
pub(crate) fn probe_with(ngx: &Ngx) -> Result<Capabilities, String> {
    let _guard = lock();
    let mut caps = std::ptr::null_mut();
    // SAFETY: NGX export writes capability parameter map pointer.
    let rc = unsafe { (ngx.capability)(&mut caps) };
    if !succeeded(rc) || caps.is_null() {
        return Err(format!("NGX GetCapabilityParameters failed ({})", result_text(rc)));
    }
    let map = Map { params: caps, layout: ngx.layout };
    let avail = map.get_i32(c"SuperSamplingDenoising.Available");
    let old_driver = map.get_i32(c"SuperSamplingDenoising.NeedsUpdatedDriver");
    let min_maj = map.get_u32(c"SuperSamplingDenoising.MinDriverVersionMajor").unwrap_or(0);
    let min_min = map.get_u32(c"SuperSamplingDenoising.MinDriverVersionMinor").unwrap_or(0);
    let init_result = map.get_i32(c"SuperSamplingDenoising.FeatureInitResult");
    // SAFETY: destroys the capability parameter map allocated above.
    unsafe { (ngx.destroy)(caps) };

    Ok(Capabilities {
        available: avail == Some(1),
        needs_updated_driver: old_driver.is_some_and(|v| v != 0),
        min_driver_major: min_maj,
        min_driver_minor: min_min,
        feature_init_result: init_result,
    })
}

fn probe_and_describe() -> Result<String, String> {
    let caps = probe()?;
    if caps.needs_updated_driver {
        return Err(format!(
            "NVIDIA driver update required (minimum {}.{})",
            caps.min_driver_major, caps.min_driver_minor
        ));
    }
    if !caps.available {
        return Err(format!(
            "nvngx_dlssd.dll not loaded or unsupported (SuperSamplingDenoising.Available=0, FeatureInitResult {}; \
             place local nvngx_dlssd.dll in bin\\dlss\\)",
            init_result_text(caps.feature_init_result)
        ));
    }
    Ok(format!(
        "ready via direct NGX (preset {}, min driver {}.{})",
        preset_name(preset()),
        caps.min_driver_major,
        caps.min_driver_minor
    ))
}

fn ensure_probed() -> Result<String, String> {
    match probe_and_describe() {
        Ok(msg) => {
            CAPABLE.store(CAP_READY, Ordering::Release);
            if let Ok(mut reason) = UNAVAILABLE_REASON.lock() {
                *reason = None;
            }
            ACTIVE.store(requested(), Ordering::Release);
            tracing::info!("DLSS Ray Reconstruction: {msg}");
            Ok(msg)
        }
        Err(why) => {
            CAPABLE.store(CAP_UNAVAILABLE, Ordering::Release);
            if let Ok(mut reason) = UNAVAILABLE_REASON.lock() {
                *reason = Some(why.clone());
            }
            ACTIVE.store(false, Ordering::Release);
            tracing::warn!("DLSS Ray Reconstruction unavailable: {why}");
            Err(why)
        }
    }
}

/// Probes NGX Ray Reconstruction when `CLANCY_DLSS_RR=1` is opted in.
/// Returns `None` immediately when disabled (zero overhead / no log noise).
pub fn prepare() -> Option<String> {
    if !requested() {
        return None;
    }
    match ensure_probed() {
        Ok(msg) => Some(format!("DLSS Ray Reconstruction: {msg}")),
        Err(why) => Some(format!("DLSS Ray Reconstruction off: {why}")),
    }
}

/// Parameters for creating an NGX Ray Reconstruction feature (`Feature = 13`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateDesc {
    /// Maximum input render resolution `[width, height]`.
    pub render: [u32; 2],
    /// Target display output resolution `[width, height]`.
    pub output: [u32; 2],
    /// Bitmask of `DLSS_*` feature create flags (`DLSS.Feature.Create.Flags`).
    pub flags: i32,
    /// Denoising mode (`DLSS.Denoise.Mode`).
    pub denoise_mode: DenoiseMode,
    /// Roughness packing mode (`DLSS.Roughness.Mode`).
    pub roughness_mode: RoughnessMode,
    /// Depth buffer encoding (`DLSS.Use.HW.Depth`).
    pub depth_type: DepthType,
    /// Render preset hint (`RayReconstruction.Hint.Render.Preset.*`).
    pub preset: u32,
    /// Optional explicit `PerfQualityValue`; when `None`, derived from `render[0] / output[0]`.
    pub perf_quality: Option<i32>,
}

impl CreateDesc {
    /// Builds a standard Ray Reconstruction descriptor (`DLUnified`, roughness
    /// packed in `GBuffer.Normals.w`, hardware depth, and the configured preset).
    pub fn new(render: [u32; 2], output: [u32; 2], flags: i32) -> Self {
        Self::with_preset(render, output, flags, preset())
    }

    /// Builds a standard Ray Reconstruction descriptor with an explicit preset
    /// snapshot so callers sampling [`preset`] once per frame avoid mid-frame races.
    pub fn with_preset(render: [u32; 2], output: [u32; 2], flags: i32, preset: u32) -> Self {
        Self {
            render,
            output,
            flags,
            denoise_mode: DenoiseMode::DlUnified,
            roughness_mode: RoughnessMode::PackedInNormalsW,
            depth_type: DepthType::Hardware,
            preset,
            perf_quality: None,
        }
    }

    /// Resolves the `PerfQualityValue` sent to NGX.
    pub fn resolved_perf_quality(&self) -> i32 {
        self.perf_quality
            .unwrap_or_else(|| perf_quality(self.render[0] as f32 / self.output[0].max(1) as f32))
    }
}

/// Per-frame GPU resources and camera/temporal parameters for evaluating a
/// Ray Reconstruction [`Feature`].
pub struct EvalInputs<'a> {
    /// Noisy HDR/LDR input color (`Color`), in `NON_PIXEL_SHADER_RESOURCE`.
    pub color: &'a ID3D12Resource,
    /// Denoised + upscaled output (`Output`), in `UNORDERED_ACCESS`.
    pub output: &'a ID3D12Resource,
    /// Scene depth buffer (`Depth`), in `NON_PIXEL_SHADER_RESOURCE`.
    pub depth: &'a ID3D12Resource,
    /// Screen-space motion vectors (`MotionVectors`), in `NON_PIXEL_SHADER_RESOURCE`.
    pub motion_vectors: &'a ID3D12Resource,
    /// Optional 1x1 exposure texture (`ExposureTexture`).
    pub exposure: Option<&'a ID3D12Resource>,
    /// Diffuse albedo G-buffer (`DLSS.Input.DiffuseAlbedo`).
    pub diffuse_albedo: &'a ID3D12Resource,
    /// Specular albedo G-buffer (`DLSS.Input.SpecularAlbedo`).
    pub specular_albedo: &'a ID3D12Resource,
    /// World-space normals G-buffer (`GBuffer.Normals`), optionally with roughness in W.
    pub normals: &'a ID3D12Resource,
    /// Roughness G-buffer (`GBuffer.Roughness`); `None` when `RoughnessMode::PackedInNormalsW`.
    pub roughness: Option<&'a ID3D12Resource>,
    /// Optional specular reflection ray hit-distance guide (`DLSSD.SpecularHitDistance`).
    pub specular_hit_distance: Option<&'a ID3D12Resource>,
    /// Optional diffuse ray hit-distance guide (`DLSSD.DiffuseHitDistance`).
    pub diffuse_hit_distance: Option<&'a ID3D12Resource>,
    /// Optional specular motion vectors (`GBuffer.SpecularMvec`).
    pub specular_mvec: Option<&'a ID3D12Resource>,
    /// Optional reactive / bias-current-color mask (`DLSS.Input.Bias.Current.Color.Mask`).
    pub reactive_mask: Option<&'a ID3D12Resource>,
    /// Optional row-major 4x4 world-to-view matrix (`WorldToViewMatrix`).
    pub world_to_view: Option<[[f32; 4]; 4]>,
    /// Optional row-major 4x4 view-to-clip projection matrix (`ViewToClipMatrix`).
    pub view_to_clip: Option<[[f32; 4]; 4]>,
    /// Active render subrect dimensions `[width, height]`.
    pub render: [u32; 2],
    /// Sub-pixel camera jitter offset `[x, y]` in render pixels.
    pub jitter: [f32; 2],
    /// Motion vector scale `[x, y]` (`0.0` defaults to `1.0`).
    pub mv_scale: [f32; 2],
    /// Pre-exposure factor (`0.0` defaults to `1.0`).
    pub pre_exposure: f32,
    /// Exposure scale (`0.0` defaults to `1.0`).
    pub exposure_scale: f32,
    /// Frame delta in milliseconds (`FrameTimeDeltaInMsec`).
    pub frame_time_ms: f32,
    /// True on camera cuts / first frame to discard temporal history.
    pub reset: bool,
}

/// Owned NGX Ray Reconstruction feature handle and parameter map.
///
/// Safe to wrap in `Arc<Feature>` and keep alive via `HostList::hold` until the
/// recording command list completes on the GPU.
pub struct Feature {
    handle: usize,
    params: usize,
    render: [u32; 2],
    output: [u32; 2],
    flags: i32,
    roughness_mode: RoughnessMode,
    preset: u32,
}

impl Feature {
    /// Creates an NGX Ray Reconstruction feature on `list` using the global NGX session.
    pub fn create(list: &ID3D12GraphicsCommandList, desc: &CreateDesc) -> Result<Self, String> {
        let ngx = ngx().ok_or("NGX is not ready")?;
        Self::create_with(ngx, list, desc)
    }

    /// Creates an NGX Ray Reconstruction feature on `list` using an explicit NGX instance.
    pub(crate) fn create_with(
        ngx: &Ngx,
        list: &ID3D12GraphicsCommandList,
        desc: &CreateDesc,
    ) -> Result<Self, String> {
        if desc.render.contains(&0) || desc.output.contains(&0) {
            return Err(format!(
                "invalid Ray Reconstruction dimensions: render={}x{} output={}x{}",
                desc.render[0], desc.render[1], desc.output[0], desc.output[1]
            ));
        }
        let _guard = lock();
        let mut params = std::ptr::null_mut();
        // SAFETY: NGX parameter allocation export writes `params`.
        let rc = unsafe { (ngx.allocate)(&mut params) };
        if !succeeded(rc) || params.is_null() {
            return Err(format!("NGX AllocateParameters failed ({})", result_text(rc)));
        }

        let map = Map { params, layout: ngx.layout };
        let quality = desc.resolved_perf_quality();

        map.set_u32(c"CreationNodeMask", 1);
        map.set_u32(c"VisibilityNodeMask", 1);
        map.set_u32(c"Width", desc.render[0]);
        map.set_u32(c"Height", desc.render[1]);
        map.set_u32(c"OutWidth", desc.output[0]);
        map.set_u32(c"OutHeight", desc.output[1]);
        map.set_i32(c"PerfQualityValue", quality);
        map.set_i32(c"DLSS.Feature.Create.Flags", desc.flags);
        map.set_i32(c"DLSS.Enable.Output.Subrects", 0);
        map.set_i32(c"FreeMemOnReleaseFeature", 1);
        map.set_i32(c"DLSS.Denoise.Mode", desc.denoise_mode as i32);
        map.set_i32(c"DLSS.Roughness.Mode", desc.roughness_mode as i32);
        map.set_i32(c"DLSS.Use.HW.Depth", desc.depth_type as i32);

        for hint in [
            c"RayReconstruction.Hint.Render.Preset.DLAA",
            c"RayReconstruction.Hint.Render.Preset.Quality",
            c"RayReconstruction.Hint.Render.Preset.Balanced",
            c"RayReconstruction.Hint.Render.Preset.Performance",
            c"RayReconstruction.Hint.Render.Preset.UltraPerformance",
            c"RayReconstruction.Hint.Render.Preset.UltraQuality",
        ] {
            map.set_u32(hint, desc.preset);
        }

        let mut handle = std::ptr::null_mut();
        // SAFETY: open host command list, live parameter map, writable handle out-pointer.
        let rc = unsafe { (ngx.create)(list.as_raw(), NGX_FEATURE_RAY_RECONSTRUCTION, params, &mut handle) };
        if !succeeded(rc) || handle.is_null() {
            // SAFETY: destroys the parameter map allocated above.
            unsafe { (ngx.destroy)(params) };
            return Err(format!(
                "NGX CreateFeature(RayReconstruction=13) failed ({}; render={}x{}, output={}x{}, preset={}, flags={:#x})",
                result_text(rc),
                desc.render[0],
                desc.render[1],
                desc.output[0],
                desc.output[1],
                preset_name(desc.preset),
                desc.flags
            ));
        }

        tracing::info!(
            render = format_args!("{}x{}", desc.render[0], desc.render[1]),
            output = format_args!("{}x{}", desc.output[0], desc.output[1]),
            perf_quality = quality,
            preset = preset_name(desc.preset),
            roughness_mode = ?desc.roughness_mode,
            flags = format_args!("{:#x}", desc.flags),
            "DLSS Ray Reconstruction: feature created"
        );

        Ok(Self {
            handle: handle as usize,
            params: params as usize,
            render: desc.render,
            output: desc.output,
            flags: desc.flags,
            roughness_mode: desc.roughness_mode,
            preset: desc.preset,
        })
    }

    /// Records a Ray Reconstruction evaluation onto `list` using the global NGX session.
    pub fn evaluate(&self, list: &ID3D12GraphicsCommandList, inputs: &EvalInputs<'_>) -> Result<(), u32> {
        let Some(ngx) = ngx() else {
            return Err(0xBAD0_0007); // NVSDK_NGX_Result_FAIL_NotInitialized
        };
        self.evaluate_with(ngx, list, inputs)
    }

    /// Records a Ray Reconstruction evaluation onto `list` using an explicit NGX instance.
    pub(crate) fn evaluate_with(
        &self,
        ngx: &Ngx,
        list: &ID3D12GraphicsCommandList,
        inputs: &EvalInputs<'_>,
    ) -> Result<(), u32> {
        let _guard = lock();
        let map = Map { params: self.params as *mut Params, layout: ngx.layout };

        map.set_resource(c"Color", inputs.color.as_raw());
        map.set_resource(c"Output", inputs.output.as_raw());
        map.set_resource(c"Depth", inputs.depth.as_raw());
        map.set_resource(c"MotionVectors", inputs.motion_vectors.as_raw());
        map.set_resource(
            c"ExposureTexture",
            inputs.exposure.map_or(std::ptr::null_mut(), Interface::as_raw),
        );

        map.set_resource(c"DLSS.Input.DiffuseAlbedo", inputs.diffuse_albedo.as_raw());
        map.set_resource(c"DLSS.Input.SpecularAlbedo", inputs.specular_albedo.as_raw());
        map.set_resource(c"GBuffer.Normals", inputs.normals.as_raw());
        map.set_resource(
            c"GBuffer.Roughness",
            inputs.roughness.map_or(std::ptr::null_mut(), Interface::as_raw),
        );

        map.set_resource(
            c"DLSSD.SpecularHitDistance",
            inputs.specular_hit_distance.map_or(std::ptr::null_mut(), Interface::as_raw),
        );
        map.set_resource(
            c"DLSSD.DiffuseHitDistance",
            inputs.diffuse_hit_distance.map_or(std::ptr::null_mut(), Interface::as_raw),
        );
        map.set_resource(
            c"GBuffer.SpecularMvec",
            inputs.specular_mvec.map_or(std::ptr::null_mut(), Interface::as_raw),
        );
        map.set_resource(
            c"DLSS.Input.Bias.Current.Color.Mask",
            inputs.reactive_mask.map_or(std::ptr::null_mut(), Interface::as_raw),
        );

        // Matrices are copied synchronously during `EvaluateFeature`; keep local
        // stack bindings alive through the call.
        let view = inputs.world_to_view;
        let proj = inputs.view_to_clip;
        map.set_pointer(
            c"WorldToViewMatrix",
            view.as_ref().map_or(std::ptr::null(), |m| (&raw const *m).cast::<c_void>()),
        );
        map.set_pointer(
            c"ViewToClipMatrix",
            proj.as_ref().map_or(std::ptr::null(), |m| (&raw const *m).cast::<c_void>()),
        );

        map.set_f32(c"Jitter.Offset.X", inputs.jitter[0]);
        map.set_f32(c"Jitter.Offset.Y", inputs.jitter[1]);
        map.set_f32(c"MV.Scale.X", if inputs.mv_scale[0] == 0.0 { 1.0 } else { inputs.mv_scale[0] });
        map.set_f32(c"MV.Scale.Y", if inputs.mv_scale[1] == 0.0 { 1.0 } else { inputs.mv_scale[1] });
        map.set_i32(c"Reset", i32::from(inputs.reset));
        map.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", inputs.render[0]);
        map.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", inputs.render[1]);
        let pre_exp = if inputs.pre_exposure.is_finite() && inputs.pre_exposure > 0.0 {
            inputs.pre_exposure
        } else {
            1.0
        };
        let exp_scale = if inputs.exposure_scale.is_finite() && inputs.exposure_scale > 0.0 {
            inputs.exposure_scale
        } else {
            1.0
        };
        map.set_f32(c"DLSS.Pre.Exposure", pre_exp);
        map.set_f32(c"DLSS.Exposure.Scale", exp_scale);
        map.set_f32(c"FrameTimeDeltaInMsec", inputs.frame_time_ms);

        // SAFETY: open host command list, live NGX Ray Reconstruction feature and parameter map.
        let rc = unsafe {
            (ngx.evaluate)(list.as_raw(), self.handle as *const c_void, map.params, std::ptr::null())
        };
        if succeeded(rc) { Ok(()) } else { Err(rc) }
    }

    /// Whether this feature can evaluate a frame of `render` -> `output` with
    /// the given exposure, roughness mode, and preset without recreating the feature.
    pub fn fits(
        &self,
        render: [u32; 2],
        output: [u32; 2],
        auto_exposure: bool,
        roughness_mode: RoughnessMode,
        preset: u32,
    ) -> bool {
        self.output == output
            && render[0] <= self.render[0]
            && render[1] <= self.render[1]
            && (self.auto_exposure() || !auto_exposure)
            && self.roughness_mode == roughness_mode
            && self.preset == preset
    }

    /// Maximum render resolution `[width, height]` this feature was created for.
    pub fn render(&self) -> [u32; 2] {
        self.render
    }

    /// Target output resolution `[width, height]` this feature was created for.
    pub fn output(&self) -> [u32; 2] {
        self.output
    }

    /// Feature create flags bitmask.
    pub fn flags(&self) -> i32 {
        self.flags
    }

    /// Whether the feature was created with `DLSS_AUTO_EXPOSURE`.
    pub fn auto_exposure(&self) -> bool {
        self.flags & DLSS_AUTO_EXPOSURE != 0
    }

    /// Roughness packing mode configured on this feature.
    pub fn roughness_mode(&self) -> RoughnessMode {
        self.roughness_mode
    }

    /// Preset hint configured on this feature.
    pub fn preset(&self) -> u32 {
        self.preset
    }

    #[cfg(test)]
    fn release_with(mut self, ngx: &Ngx) {
        let _guard = lock();
        // SAFETY: handles created by `ngx.create` / `ngx.allocate`.
        unsafe {
            if self.handle != 0 {
                let _ = (ngx.release)(self.handle as *mut c_void);
                self.handle = 0;
            }
            if self.params != 0 {
                let _ = (ngx.destroy)(self.params as *mut Params);
                self.params = 0;
            }
        }
    }
}

impl Drop for Feature {
    fn drop(&mut self) {
        if self.handle == 0 && self.params == 0 {
            return;
        }
        let Some(ngx) = ngx() else { return };
        let _guard = lock();
        // SAFETY: handles created by `ngx.create` / `ngx.allocate`; caller kept
        // `Arc<Feature>` alive until every referencing command list completed.
        unsafe {
            if self.handle != 0 {
                let rc = (ngx.release)(self.handle as *mut c_void);
                if !succeeded(rc) {
                    tracing::warn!(result = %result_text(rc), "DLSS Ray Reconstruction: release failed");
                }
            }
            if self.params != 0 {
                let _ = (ngx.destroy)(self.params as *mut Params);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
        D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
        D3D12_HEAP_TYPE_UPLOAD, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_BARRIER,
        D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
        D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
        D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
        D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER,
        D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
        D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12CommandAllocator, ID3D12CommandQueue,
        ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_R16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1,
        IDXGIFactory6,
    };
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

    #[test]
    fn parse_bool_env_recognizes_opt_in_values() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("false"), Some("no"), Some("random")] {
            assert!(!parse_bool_env(off), "{off:?}");
        }
        for on in [Some("1"), Some(" 1 "), Some("on"), Some("ON"), Some("true"), Some("Yes")] {
            assert!(parse_bool_env(on), "{on:?}");
        }
    }

    #[test]
    fn parse_preset_handles_letters_numbers_and_rejects_invalid() {
        assert_eq!(DEFAULT_PRESET, PRESET_F);
        for empty in [None, Some(""), Some("  "), Some("\t")] {
            assert_eq!(parse_preset(empty), Ok(PRESET_F), "{empty:?}");
        }
        assert_eq!(parse_preset(Some("0")), Ok(PRESET_DEFAULT));
        assert_eq!(parse_preset(Some("auto")), Ok(PRESET_DEFAULT));
        assert_eq!(parse_preset(Some(" AUTO ")), Ok(PRESET_DEFAULT));
        assert_eq!(parse_preset(Some("D")), Ok(PRESET_D));
        assert_eq!(parse_preset(Some(" e ")), Ok(PRESET_E));
        assert_eq!(parse_preset(Some("F")), Ok(PRESET_F));
        assert_eq!(parse_preset(Some("6")), Ok(PRESET_F));
        assert_eq!(parse_preset(Some("15")), Ok(15));
        assert_eq!(parse_preset(Some("O")), Ok(15));

        assert_eq!(preset_name(0), "default");
        assert_eq!(preset_name(4), "D");
        assert_eq!(preset_name(5), "E");
        assert_eq!(preset_name(6), "F");

        for bad in ["Z", "DE", "16", "-1", "1.5"] {
            assert_eq!(parse_preset(Some(bad)), Err(bad), "{bad:?}");
        }
    }

    #[test]
    fn perf_quality_thresholds_match_dlss_modes() {
        assert_eq!(perf_quality(1.0), 5); // DLAA
        assert_eq!(perf_quality(0.67), 2); // Quality
        assert_eq!(perf_quality(0.58), 1); // Balanced
        assert_eq!(perf_quality(0.50), 0); // Performance
        assert_eq!(perf_quality(0.33), 3); // UltraPerformance
    }

    #[test]
    fn create_desc_and_feature_fits_logic() {
        let flags = DLSS_IS_HDR | DLSS_MV_LOW_RES | DLSS_DEPTH_INVERTED | DLSS_AUTO_EXPOSURE;
        let desc = CreateDesc::with_preset([1280, 720], [1920, 1080], flags, PRESET_F);
        assert_eq!(desc.denoise_mode, DenoiseMode::DlUnified);
        assert_eq!(desc.roughness_mode, RoughnessMode::PackedInNormalsW);
        assert_eq!(desc.depth_type, DepthType::Hardware);
        assert_eq!(desc.preset, PRESET_F);
        assert_eq!(desc.resolved_perf_quality(), 2); // 1280/1920 = 0.667 -> Quality

        let dummy = Feature {
            handle: 0,
            params: 0,
            render: desc.render,
            output: desc.output,
            flags: desc.flags,
            roughness_mode: desc.roughness_mode,
            preset: desc.preset,
        };
        assert!(dummy.fits([1280, 720], [1920, 1080], true, RoughnessMode::PackedInNormalsW, desc.preset));
        assert!(dummy.fits([960, 540], [1920, 1080], false, RoughnessMode::PackedInNormalsW, desc.preset));
        assert!(!dummy.fits([1440, 810], [1920, 1080], true, RoughnessMode::PackedInNormalsW, desc.preset));
        assert!(!dummy.fits([1280, 720], [2560, 1440], true, RoughnessMode::PackedInNormalsW, desc.preset));
        assert!(!dummy.fits([1280, 720], [1920, 1080], true, RoughnessMode::Unpacked, desc.preset));
        assert!(!dummy.fits([1280, 720], [1920, 1080], true, RoughnessMode::PackedInNormalsW, PRESET_E));
        assert!(!dummy.fits([1280, 720], [1920, 1080], true, RoughnessMode::PackedInNormalsW, PRESET_D));
    }

    #[test]
    fn reactive_and_hit_dist_env_defaults_and_overrides() {
        // Synthetic HDR-luma reactive mask must be OFF by default.
        for off in [None, Some(""), Some("0"), Some("off"), Some("false"), Some("none")] {
            assert!(!parse_reactive_env(off), "{off:?}");
        }
        for on in [Some("hdr"), Some(" HDR "), Some("hdr-luma"), Some("luma"), Some("1"), Some("on"), Some("true")] {
            assert!(parse_reactive_env(on), "{on:?}");
        }
        // SpecularHitDistance must be ON by default.
        for on in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("yes")] {
            assert!(parse_hit_dist_env(on), "{on:?}");
        }
        for off in [Some("0"), Some("off"), Some(" OFF "), Some("false"), Some("no")] {
            assert!(!parse_hit_dist_env(off), "{off:?}");
        }
    }

    #[test]
    fn validate_rh_camera_matrices_and_z_up_normal_mapping() {
        // Z-up RH camera at (10, 20, 5) looking along +Y:
        // right = +X (1,0,0), up = +Z (0,0,1), back = -Y (0,-1,0).
        let w2v_rh: [[f32; 4]; 4] = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [-10.0, -5.0, 20.0, 1.0],
        ];
        assert!(validate_w2v_rh(&w2v_rh));

        // Z-up world normal (0, 0, 1) must transform to view +Y (0, 1, 0).
        let n_world = [0.0f32, 0.0, 1.0, 0.0];
        let mut n_view = [0.0f32; 4];
        for j in 0..4 {
            n_view[j] = (0..4).map(|k| n_world[k] * w2v_rh[k][j]).sum();
        }
        assert!((n_view[0]).abs() < 1e-6 && (n_view[1] - 1.0).abs() < 1e-6 && n_view[2].abs() < 1e-6);

        // Left-handed matrix (negated 3rd column -> det = -1) must be rejected.
        let mut w2v_lh = w2v_rh;
        for row in &mut w2v_lh[..3] {
            row[2] = -row[2];
        }
        assert!(!validate_w2v_rh(&w2v_lh));

        // Non-finite or non-affine matrix must be rejected.
        let mut bad = w2v_rh;
        bad[0][0] = f32::NAN;
        assert!(!validate_w2v_rh(&bad));
        let mut bad_col3 = w2v_rh;
        bad_col3[0][3] = 1.0;
        assert!(!validate_w2v_rh(&bad_col3));

        // Reversed-Z RH projection (near=0.15, far=10000).
        let (near, far) = (0.15_f32, 10000.0_f32);
        let v2c_rev = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.732, 0.0, 0.0],
            [0.0, 0.0, near / (far - near), -1.0],
            [0.0, 0.0, near * far / (far - near), 0.0],
        ];
        assert!(validate_v2c_rh(&v2c_rev, true));
        assert!(!validate_v2c_rh(&v2c_rev, false));

        // Standard-Z RH projection.
        let v2c_std = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.732, 0.0, 0.0],
            [0.0, 0.0, far / (near - far), -1.0],
            [0.0, 0.0, near * far / (near - far), 0.0],
        ];
        assert!(validate_v2c_rh(&v2c_std, false));
        assert!(!validate_v2c_rh(&v2c_std, true));

        // LH projection (m[2][3] == +1.0) must be rejected.
        let mut v2c_lh = v2c_rev;
        v2c_lh[2][3] = 1.0;
        assert!(!validate_v2c_rh(&v2c_lh, true));
    }

    static STATE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn live_preset_toggle_and_frame_reset_bump_state_generation() {
        let _guard = STATE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let gen0 = state_generation();
        let orig_preset = PRESET.load(Ordering::Acquire);
        let orig_wanted = WANTED.load(Ordering::Acquire);

        set_preset(Some(PRESET_E));
        assert_eq!(preset(), PRESET_E);
        let gen1 = state_generation();
        assert!(gen1 > gen0, "switching to Preset E must bump state_generation");

        // Setting the same preset is a no-op (no spurious reset pulse).
        set_preset(Some(PRESET_E));
        assert_eq!(state_generation(), gen1);

        set_preset(Some(PRESET_D));
        assert_eq!(preset(), PRESET_D);
        let gen2 = state_generation();
        assert!(gen2 > gen1);

        // Restoring default (`None`) reverts to DEFAULT_PRESET (F) unless env overrides it.
        set_preset(None);
        let gen3 = state_generation();
        if std::env::var_os("CLANCY_DLSS_RR_PRESET").is_none() {
            assert_eq!(preset(), DEFAULT_PRESET);
            assert!(gen3 > gen2);
        }

        // Live toggle OFF -> ON -> OFF updates state generation and resets eval flags.
        set(true);
        let gen4 = state_generation();
        assert!(gen4 > gen3);
        LAST_HAS_HIT_DISTANCE.store(true, Ordering::Relaxed);
        LAST_HAS_CAMERA.store(true, Ordering::Relaxed);
        set(false);
        let gen5 = state_generation();
        assert!(gen5 > gen4);
        assert!(!active());
        assert!(!LAST_HAS_HIT_DISTANCE.load(Ordering::Relaxed));
        assert!(!LAST_HAS_CAMERA.load(Ordering::Relaxed));
        assert_eq!(evaluated_count(), 0);

        note_frame_reset();
        assert!(state_generation() > gen5);

        // Restore original raw atomics so sibling tests see clean default state.
        PRESET.store(orig_preset, Ordering::Release);
        WANTED.store(orig_wanted, Ordering::Release);
    }

    #[test]
    fn disabled_fast_path_is_off_by_default() {
        let _guard = STATE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if std::env::var_os("CLANCY_DLSS_RR").is_none() {
            assert!(!requested());
            assert!(!active());
            assert!(!capable());
            assert_eq!(prepare(), None);
            assert!(status().is_empty());
        }
    }

    /// Minimal IEEE 754 binary32 -> binary16 encoder for synthetic GPU test buffers.
    fn f32_to_f16(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xFF) as i32;
        let mant = bits & 0x007F_FFFF;
        if exp == 0xFF {
            return sign | 0x7C00 | if mant != 0 { 0x0200 } else { 0 };
        }
        let unbiased = exp - 127 + 15;
        if unbiased >= 31 {
            return sign | 0x7C00;
        }
        if unbiased <= 0 {
            if unbiased < -10 {
                return sign;
            }
            let m = (mant | 0x0080_0000) >> (14 - unbiased);
            return sign | (m as u16);
        }
        sign | ((unbiased as u16) << 10) | ((mant >> 13) as u16)
    }

    /// Minimal IEEE 754 binary16 -> binary32 decoder for GPU readback verification.
    fn f16_to_f32(h: u16) -> f32 {
        let sign = u32::from(h & 0x8000) << 16;
        let exp = u32::from((h >> 10) & 0x1F);
        let mant = u32::from(h & 0x03FF);
        let bits = match exp {
            0 if mant == 0 => sign,
            0 => {
                let mut m = mant;
                let mut e = 127i32 - 14;
                while (m & 0x0400) == 0 {
                    m <<= 1;
                    e -= 1;
                }
                m &= 0x03FF;
                sign | ((e as u32) << 23) | (m << 13)
            }
            31 => sign | 0x7F80_0000 | (mant << 13),
            _ => sign | ((exp + 127 - 15) << 23) | (mant << 13),
        };
        f32::from_bits(bits)
    }

    #[test]
    fn f16_roundtrip_sanity() {
        for v in [0.0f32, 0.04, 0.25, 0.5, 1.0, -1.0, 2.5] {
            let rt = f16_to_f32(f32_to_f16(v));
            assert!((rt - v).abs() < 1e-3, "v={v} rt={rt}");
        }
        assert!(f16_to_f32(0x7E00).is_nan());
        assert!(f16_to_f32(0x7C00).is_infinite());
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
                    // SAFETY: borrows the raw COM pointer into a `ManuallyDrop` barrier
                    // consumed synchronously by `ResourceBarrier`; `resource` stays alive.
                    pResource: unsafe { std::mem::transmute_copy(resource) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: before,
                    StateAfter: after,
                }),
            },
        }
    }

    #[test]
    #[ignore = "hardware smoke test: requires CLANCY_DLSSD_SMOKE_DIR with local nvngx_dlssd.dll"]
    fn ngx_dlssd_hardware_smoke_test() {
        let dir = std::env::var("CLANCY_DLSSD_SMOKE_DIR").expect("set CLANCY_DLSSD_SMOKE_DIR");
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
        let caps = probe_with(&ngx).expect("probe_with");
        eprintln!(
            "NGX DLSS-RR caps: Available={} NeedsUpdatedDriver={} MinDriver={}.{} FeatureInitResult={}",
            caps.available,
            caps.needs_updated_driver,
            caps.min_driver_major,
            caps.min_driver_minor,
            init_result_text(caps.feature_init_result)
        );
        assert!(!caps.needs_updated_driver, "Driver update required!");
        assert!(caps.available, "SuperSamplingDenoising.Available != 1");

        let (rw, rh) = (512u32, 288u32);
        let (ow, oh) = (1024u32, 576u32);

        let qdesc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&qdesc) }.unwrap();
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap();
        let mut fence_val = 0u64;

        let make_tex = |tw: u32,
                        th: u32,
                        fmt: DXGI_FORMAT,
                        flags: D3D12_RESOURCE_FLAGS,
                        init: D3D12_RESOURCE_STATES|
         -> ID3D12Resource {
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
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &rdesc, init, None, &mut res) }
                .unwrap();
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
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &rdesc, init, None, &mut res) }
                .unwrap();
            res.unwrap()
        };

        let aligned_pitch = |tw: u32, bpp: usize| -> usize { (tw as usize * bpp + 255) & !255 };

        let upload_rgba16f = |tw: u32, th: u32, fill: &dyn Fn(u32, u32) -> [f32; 4]| -> ID3D12Resource {
            let pitch = aligned_pitch(tw, 8);
            let buf = make_buf((pitch * th as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            unsafe {
                let mut p = std::ptr::null_mut();
                buf.Map(0, None, Some(&mut p)).unwrap();
                let s = std::slice::from_raw_parts_mut(p as *mut u8, pitch * th as usize);
                s.fill(0);
                for y in 0..th {
                    for x in 0..tw {
                        let c = fill(x, y);
                        let o = y as usize * pitch + x as usize * 8;
                        for (k, ch) in c.iter().enumerate() {
                            s[o + k * 2..o + k * 2 + 2].copy_from_slice(&f32_to_f16(*ch).to_le_bytes());
                        }
                    }
                }
                buf.Unmap(0, None);
            }
            buf
        };

        let upload_r32f = |tw: u32, th: u32, val: f32| -> ID3D12Resource {
            let pitch = aligned_pitch(tw, 4);
            let buf = make_buf((pitch * th as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let bytes = val.to_le_bytes();
            unsafe {
                let mut p = std::ptr::null_mut();
                buf.Map(0, None, Some(&mut p)).unwrap();
                let s = std::slice::from_raw_parts_mut(p as *mut u8, pitch * th as usize);
                s.fill(0);
                for y in 0..th {
                    for x in 0..tw {
                        let o = y as usize * pitch + x as usize * 4;
                        s[o..o + 4].copy_from_slice(&bytes);
                    }
                }
                buf.Unmap(0, None);
            }
            buf
        };

        let upload_rg16f = |tw: u32, th: u32, vx: f32, vy: f32| -> ID3D12Resource {
            let pitch = aligned_pitch(tw, 4);
            let buf = make_buf((pitch * th as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let bx = f32_to_f16(vx).to_le_bytes();
            let by = f32_to_f16(vy).to_le_bytes();
            unsafe {
                let mut p = std::ptr::null_mut();
                buf.Map(0, None, Some(&mut p)).unwrap();
                let s = std::slice::from_raw_parts_mut(p as *mut u8, pitch * th as usize);
                s.fill(0);
                for y in 0..th {
                    for x in 0..tw {
                        let o = y as usize * pitch + x as usize * 4;
                        s[o..o + 2].copy_from_slice(&bx);
                        s[o + 2..o + 4].copy_from_slice(&by);
                    }
                }
                buf.Unmap(0, None);
            }
            buf
        };

        let upload_r16f = |tw: u32, th: u32, val: f32| -> ID3D12Resource {
            let pitch = aligned_pitch(tw, 2);
            let buf = make_buf((pitch * th as usize) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let b = f32_to_f16(val).to_le_bytes();
            unsafe {
                let mut p = std::ptr::null_mut();
                buf.Map(0, None, Some(&mut p)).unwrap();
                let s = std::slice::from_raw_parts_mut(p as *mut u8, pitch * th as usize);
                s.fill(0);
                for y in 0..th {
                    for x in 0..tw {
                        let o = y as usize * pitch + x as usize * 2;
                        s[o..o + 2].copy_from_slice(&b);
                    }
                }
                buf.Unmap(0, None);
            }
            buf
        };

        // Allocate synthetic G-buffer + color + depth + motion vector textures.
        let color = make_tex(rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let output = make_tex(ow, oh, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let depth = make_tex(rw, rh, DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let mvec = make_tex(rw, rh, DXGI_FORMAT_R16G16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let diff_albedo = make_tex(rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let spec_albedo = make_tex(rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let normals = make_tex(rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let roughness = make_tex(rw, rh, DXGI_FORMAT_R16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);

        // Synthetic HDR scene: textured checker + subtle hash noise in color, matching diffuse/specular albedo.
        let up_color = upload_rgba16f(rw, rh, &|x, y| {
            let checker = ((x / 32) ^ (y / 32)) & 1;
            let noise = ((((x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663)) & 0xFF) as f32) / 255.0 - 0.5) * 0.15;
            if checker == 0 {
                [(0.8 + noise).max(0.05), (0.55 + noise).max(0.05), (0.35 + noise).max(0.05), 1.0]
            } else {
                [(0.35 + noise).max(0.05), (0.65 + noise).max(0.05), (0.9 + noise).max(0.05), 1.0]
            }
        });
        let up_diff = upload_rgba16f(rw, rh, &|x, y| {
            if (((x / 32) ^ (y / 32)) & 1) == 0 {
                [0.6, 0.4, 0.25, 1.0]
            } else {
                [0.25, 0.45, 0.65, 1.0]
            }
        });
        let up_spec = upload_rgba16f(rw, rh, &|_x, _y| [0.04, 0.04, 0.04, 1.0]);
        // World-space unit normal (0, 1, 0) with roughness 0.45 packed in W too.
        let up_norm = upload_rgba16f(rw, rh, &|_x, _y| [0.0, 1.0, 0.0, 0.45]);
        let up_rough = upload_r16f(rw, rh, 0.45);
        let up_depth = upload_r32f(rw, rh, 0.1);
        let up_mvec = upload_rg16f(rw, rh, 0.0, 0.0);

        let out_pitch = aligned_pitch(ow, 8);
        let readback = make_buf((out_pitch * oh as usize) as u64, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);

        let copy_tex = |list: &ID3D12GraphicsCommandList,
                        dst: &ID3D12Resource,
                        src: &ID3D12Resource,
                        tw: u32,
                        th: u32,
                        tfmt: DXGI_FORMAT,
                        pitch: usize| {
            let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: borrows the raw COM pointer without AddRef; `dst_loc` is
                // forgotten immediately after `CopyTextureRegion` so `Release` is never called.
                pResource: unsafe { std::mem::transmute_copy(dst) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: borrows the raw COM pointer without AddRef; `src_loc` is
                // forgotten immediately after `CopyTextureRegion` so `Release` is never called.
                pResource: unsafe { std::mem::transmute_copy(src) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: tfmt,
                            Width: tw,
                            Height: th,
                            Depth: 1,
                            RowPitch: pitch as u32,
                        },
                    },
                },
            };
            unsafe { list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None) };
            std::mem::forget(dst_loc);
            std::mem::forget(src_loc);
        };

        // Upload all synthetic input textures once and transition to NON_PIXEL_SHADER_RESOURCE.
        let alloc: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
        let list: ID3D12GraphicsCommandList =
            unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();

        copy_tex(&list, &color, &up_color, rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, aligned_pitch(rw, 8));
        copy_tex(&list, &diff_albedo, &up_diff, rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, aligned_pitch(rw, 8));
        copy_tex(&list, &spec_albedo, &up_spec, rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, aligned_pitch(rw, 8));
        copy_tex(&list, &normals, &up_norm, rw, rh, DXGI_FORMAT_R16G16B16A16_FLOAT, aligned_pitch(rw, 8));
        copy_tex(&list, &roughness, &up_rough, rw, rh, DXGI_FORMAT_R16_FLOAT, aligned_pitch(rw, 2));
        copy_tex(&list, &depth, &up_depth, rw, rh, DXGI_FORMAT_R32_FLOAT, aligned_pitch(rw, 4));
        copy_tex(&list, &mvec, &up_mvec, rw, rh, DXGI_FORMAT_R16G16_FLOAT, aligned_pitch(rw, 4));

        unsafe {
            list.ResourceBarrier(&[
                transition(&color, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                transition(&diff_albedo, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                transition(&spec_albedo, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                transition(&normals, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                transition(&roughness, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                transition(&depth, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                transition(&mvec, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
            ]);
            list.Close().unwrap();
        }
        fence_val += 1;
        unsafe {
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, fence_val).unwrap();
            fence.SetEventOnCompletion(fence_val, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            device.GetDeviceRemovedReason().expect("GPU device removed after upload");
        }

        let aspect = ow as f32 / oh as f32;
        let fy = 1.0 / (0.5_f32).tan();
        let fx = fy / aspect;
        let view: [[f32; 4]; 4] = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let proj: [[f32; 4]; 4] = [
            [fx, 0.0, 0.0, 0.0],
            [0.0, fy, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.1, 0.0],
        ];

        let flags = DLSS_IS_HDR | DLSS_MV_LOW_RES | DLSS_DEPTH_INVERTED | DLSS_AUTO_EXPOSURE;

        // Probe presets D(4), E(5), F(6), and Default(0) empirically on the GPU!
        let cases = [
            ("Preset D (Unpacked)", PRESET_D, RoughnessMode::Unpacked),
            ("Preset E (Unpacked)", PRESET_E, RoughnessMode::Unpacked),
            ("Preset F (Unpacked)", PRESET_F, RoughnessMode::Unpacked),
            ("Preset Default (Unpacked)", PRESET_DEFAULT, RoughnessMode::Unpacked),
            ("Preset D (PackedInNormalsW)", PRESET_D, RoughnessMode::PackedInNormalsW),
        ];

        let mut passed_presets = Vec::new();
        let mut failed_cases = Vec::new();
        for (label, p, rmode) in cases {
            unsafe {
                alloc.Reset().unwrap();
                list.Reset(&alloc, None).unwrap();
            }

            let cdesc = CreateDesc {
                render: [rw, rh],
                output: [ow, oh],
                flags,
                denoise_mode: DenoiseMode::DlUnified,
                roughness_mode: rmode,
                depth_type: DepthType::Hardware,
                preset: p,
                perf_quality: None,
            };

            let feature = match Feature::create_with(&ngx, &list, &cdesc) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("[{label}] CreateFeature FAILED: {e}");
                    failed_cases.push(format!("{label}: CreateFeature: {e}"));
                    unsafe { list.Close().unwrap() };
                    continue;
                }
            };

            // Evaluate 2 frames: frame 0 with reset=true, frame 1 with reset=false.
            let jitters = [[-0.25_f32, -0.25_f32], [0.25_f32, 0.125_f32]];
            let mut eval_ok = true;
            for (frame_idx, jitter) in jitters.into_iter().enumerate() {
                let inputs = EvalInputs {
                    color: &color,
                    output: &output,
                    depth: &depth,
                    motion_vectors: &mvec,
                    exposure: None,
                    diffuse_albedo: &diff_albedo,
                    specular_albedo: &spec_albedo,
                    normals: &normals,
                    roughness: (rmode == RoughnessMode::Unpacked).then_some(&roughness),
                    specular_hit_distance: None,
                    diffuse_hit_distance: None,
                    specular_mvec: None,
                    reactive_mask: None,
                    world_to_view: Some(view),
                    view_to_clip: Some(proj),
                    render: [rw, rh],
                    jitter,
                    mv_scale: [1.0, 1.0],
                    pre_exposure: 1.0,
                    exposure_scale: 1.0,
                    frame_time_ms: 16.667,
                    reset: frame_idx == 0,
                };
                if let Err(rc) = feature.evaluate_with(&ngx, &list, &inputs) {
                    let msg = result_text(rc);
                    eprintln!("[{label}] EvaluateFeature frame {frame_idx} FAILED: {msg}");
                    failed_cases.push(format!("{label}: EvaluateFeature frame {frame_idx}: {msg}"));
                    eval_ok = false;
                    break;
                }
            }

            if !eval_ok {
                unsafe { list.Close().unwrap() };
                feature.release_with(&ngx);
                continue;
            }

            // Copy final Output to readback buffer and restore UAV state.
            unsafe {
                list.ResourceBarrier(&[transition(
                    &output,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
            }
            let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: borrows the raw COM pointer without AddRef; `src_loc` is
                // forgotten immediately after `CopyTextureRegion` so `Release` is never called.
                pResource: unsafe { std::mem::transmute_copy(&output) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: borrows the raw COM pointer without AddRef; `dst_loc` is
                // forgotten immediately after `CopyTextureRegion` so `Release` is never called.
                pResource: unsafe { std::mem::transmute_copy(&readback) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                            Width: ow,
                            Height: oh,
                            Depth: 1,
                            RowPitch: out_pitch as u32,
                        },
                    },
                },
            };
            unsafe {
                list.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None);
                list.ResourceBarrier(&[transition(
                    &output,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
                list.Close().unwrap();
            }
            std::mem::forget(src_loc);
            std::mem::forget(dst_loc);

            fence_val += 1;
            unsafe {
                queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                queue.Signal(&fence, fence_val).unwrap();
                fence.SetEventOnCompletion(fence_val, event).unwrap();
                WaitForSingleObject(event, INFINITE);
                device.GetDeviceRemovedReason().expect("GPU device removed during DLSS-RR eval");
            }

            // Inspect readback pixels: check non-zero, finite, non-NaN.
            let mut nan_count = 0usize;
            let mut inf_count = 0usize;
            let mut nonzero_pixels = 0usize;
            let mut sum_rgb = [0.0_f64; 3];
            let mut max_rgb = 0.0_f32;
            let total_pixels = (ow * oh) as usize;

            unsafe {
                let mut p = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut p)).unwrap();
                let slice = std::slice::from_raw_parts(p as *const u8, out_pitch * oh as usize);
                for y in 0..oh as usize {
                    for x in 0..ow as usize {
                        let o = y * out_pitch + x * 8;
                        let r = f16_to_f32(u16::from_le_bytes([slice[o], slice[o + 1]]));
                        let g = f16_to_f32(u16::from_le_bytes([slice[o + 2], slice[o + 3]]));
                        let b = f16_to_f32(u16::from_le_bytes([slice[o + 4], slice[o + 5]]));
                        for ch in [r, g, b] {
                            if ch.is_nan() {
                                nan_count += 1;
                            } else if ch.is_infinite() {
                                inf_count += 1;
                            } else if ch > max_rgb {
                                max_rgb = ch;
                            }
                        }
                        if r.is_finite() && g.is_finite() && b.is_finite() {
                            sum_rgb[0] += f64::from(r);
                            sum_rgb[1] += f64::from(g);
                            sum_rgb[2] += f64::from(b);
                            if r.abs() > 1e-3 || g.abs() > 1e-3 || b.abs() > 1e-3 {
                                nonzero_pixels += 1;
                            }
                        }
                    }
                }
                readback.Unmap(0, None);
            }

            let mean = [
                sum_rgb[0] / total_pixels as f64,
                sum_rgb[1] / total_pixels as f64,
                sum_rgb[2] / total_pixels as f64,
            ];
            let nonzero_pct = (nonzero_pixels as f64 / total_pixels as f64) * 100.0;
            eprintln!(
                "[{label}] OK! 2 frames evaluated: mean_rgb=({:.3}, {:.3}, {:.3}) max={:.3} nonzero={:.1}% nan={nan_count} inf={inf_count}",
                mean[0], mean[1], mean[2], max_rgb, nonzero_pct
            );

            assert_eq!(nan_count, 0, "{label}: NaN values in DLSS-RR output!");
            assert_eq!(inf_count, 0, "{label}: Inf values in DLSS-RR output!");
            assert!(
                nonzero_pct > 50.0 && (mean[0] + mean[1] + mean[2]) / 3.0 > 0.05,
                "{label}: output appears empty/black (mean={mean:?}, nonzero={nonzero_pct:.1}%)"
            );
            passed_presets.push(label);

            feature.release_with(&ngx);
        }

        unsafe {
            let _ = CloseHandle(event);
        }

        eprintln!("=== DLSS-RR HARDWARE SMOKE TEST PASSED: {passed_presets:?} ===");
        assert!(
            failed_cases.is_empty(),
            "DLSS-RR cases failed: {failed_cases:#?}"
        );
        assert_eq!(
            passed_presets.len(),
            cases.len(),
            "Not all DLSS-RR cases passed: {passed_presets:?}"
        );
    }
}
