//! Intel's D3D12 extensions, for one thing: the driver's emulation of 64-bit
//! atomics on typed resources, on an Arc A-series card (Alchemist), which has
//! none of its own (`CLANCY_ARC_ATOMIC64`, [`typed_atomic64_for`]).
//!
//! On such a card the runtime refuses every pipeline whose program uses one,
//! and the draws of those pipelines are left out: an A750 (driver
//! `32.0.101.9175`) was reported to refuse 109 of the 153 mesh pipelines of
//! see-through things (glass, hair, blood, see-through clothes), for their
//! pixel programs' 64-bit unsigned maximum on a typed view, and none with the
//! emulation asked for. The emulation is right for the unsigned maximum only,
//! the one 64-bit operation those programs use. Not on the B-series
//! (Battlemage) by default, whose driver makes those pipelines without it: a
//! B580 lost its device in a list that drew three of them.
//!
//! The library (`igdext64.dll`) is the one Intel's driver installs beside its
//! own D3D12 driver: it is taken from the folder of that driver once it is
//! loaded in the process, and from nowhere else (no search path, nothing
//! shipped or downloaded). Its interface (`igdext.h`, Intel's D3D12 extensions
//! SDK, MIT) is declared here as far as this module uses it.
//!
//! The setting reaches only the devices made after it in the process, so it
//! is made on a device of its own on the host card, let go before the host
//! device is made ([`before_host_device`]). No translation, the shader
//! cache's key or a pipeline's name changes.

use std::ffi::{CStr, c_void};
use std::path::PathBuf;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS9, D3D12_FEATURE_DATA_D3D12_OPTIONS9, D3D12CreateDevice, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::{DXGI_ADAPTER_DESC1, IDXGIAdapter1};
use windows::core::{HRESULT, Interface};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};

const INTEL: u32 = 0x8086;

/// Whether an Intel card of `device` is a discrete A-series card (Alchemist,
/// `0x56xx`). Not the integrated Arc of the same architecture (`0x7dxx`), on
/// which the emulation was never tried, nor Battlemage (`0xe2xx`).
fn a_series(device: u32) -> bool {
    device & 0xff00 == 0x5600
}

/// Whether the emulation is asked for (`CLANCY_ARC_ATOMIC64`) on a card of
/// `vendor` and `device` under native Windows (`native`): only on an Intel
/// card under Windows; there `0` (`off`) never, `1` (`on`) on any Intel card,
/// unset on an A-series card only.
fn typed_atomic64_for(env: Option<&str>, vendor: u32, device: u32, native: bool) -> bool {
    if vendor != INTEL || !native {
        return false;
    }
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => false,
        Some("1" | "on" | "true" | "yes") => true,
        Some("") | None => a_series(device),
        Some(v) => {
            tracing::warn!("CLANCY_ARC_ATOMIC64: {v:?} is not a switch word; its default holds");
            a_series(device)
        }
    }
}

#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct ExtensionVersion {
    hw_feature_level: u32,
    api_version: u32,
    revision: u32,
}

#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
#[derive(Clone, Copy)]
struct DeviceInfo {
    gpu_max_freq: u32,
    gpu_min_freq: u32,
    gt_generation: u32,
    eu_count: u32,
    package_tdp: u32,
    max_fill_rate: u32,
    gt_generation_name: [u16; 64],
}

#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
#[derive(Clone, Copy)]
struct DeviceInfo1 {
    base: DeviceInfo,
    gmd_id: u32,
    xe_cores_count: u32,
}

/// `INTC_EXTENSION_INFO` (with `DeviceInfo`) or `INTC_EXTENSION_INFO1` (with `DeviceInfo1`).
#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
struct ExtensionInfo<D> {
    requested_extension_version: ExtensionVersion,
    intel_device_info: D,
    device_driver_desc: *const u16,
    device_driver_version: *const u16,
    device_driver_build_number: u32,
}

#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AppInfoVersion {
    major: u32,
    minor: u32,
    patch: u32,
    reserved: u32,
}

#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
struct ExtensionAppInfo1 {
    application_name: *const u16,
    application_version: AppInfoVersion,
    engine_name: *const u16,
    engine_version: AppInfoVersion,
}

/// `INTC_D3D12_FEATURE`.
#[allow(dead_code, reason = "the library's structure: fields it reads or fills")]
#[repr(C)]
struct Feature {
    emulated_typed_64bit_atomics: i32,
}

/// `INTCExtensionContext`, opaque.
#[repr(C)]
struct Context {
    _opaque: [u8; 0],
}

const _: () = assert!(size_of::<ExtensionVersion>() == 12);
const _: () = assert!(size_of::<DeviceInfo>() == 152);
const _: () = assert!(size_of::<DeviceInfo1>() == 160);
const _: () = assert!(size_of::<ExtensionInfo<DeviceInfo>>() == 192);
const _: () = assert!(size_of::<ExtensionInfo<DeviceInfo1>>() == 200);
const _: () = assert!(size_of::<ExtensionAppInfo1>() == 48);

type GetSupportedVersions =
    unsafe extern "system" fn(device: *mut c_void, versions: *mut ExtensionVersion, count: *mut u32) -> HRESULT;
type CreateContext<D> = unsafe extern "system" fn(
    device: *mut c_void,
    context: *mut *mut Context,
    info: *mut ExtensionInfo<D>,
    app: *const ExtensionAppInfo1,
) -> HRESULT;
type DestroyContext = unsafe extern "system" fn(context: *mut *mut Context) -> HRESULT;
type SetFeatureSupport = unsafe extern "system" fn(context: *mut Context, feature: *const Feature) -> HRESULT;

/// The Intel D3D12 drivers whose folder holds `igdext64.dll`.
const DRIVERS: [&str; 3] = ["igd12umd64.dll", "igd12um64xel.dll", "igd12um64xe.dll"];

/// `igdext64.dll` in the folder of the Intel D3D12 driver loaded in the process.
fn library_path() -> Option<PathBuf> {
    DRIVERS.iter().find_map(|name| {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name; no reference is taken.
        let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        // SAFETY: a live module and a buffer of the given length.
        let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return None;
        }
        let dll = PathBuf::from(String::from_utf16_lossy(&buf[..len])).parent()?.join("igdext64.dll");
        dll.is_file().then_some(dll)
    })
}

/// `symbol` of `module` as a function of type `T`.
///
/// # Safety
/// `module` is loaded and `T` is the function pointer type of `symbol`.
unsafe fn function<T: Copy>(module: HMODULE, symbol: &CStr) -> Option<T> {
    // SAFETY: as the caller says.
    let raw = unsafe { GetProcAddress(module, symbol.as_ptr().cast()) }?;
    // SAFETY: a function pointer of the same size.
    Some(unsafe { std::mem::transmute_copy::<_, T>(&raw) })
}

/// Asks Intel's driver, on a device of its own on `adapter` (described by
/// `desc`, the card's own ids), to emulate 64-bit atomics on typed resources
/// for the devices made after, when [`typed_atomic64_for`] says so and the
/// card has none of its own. Called just before the host device is made on
/// that adapter; says once what it did.
pub(crate) fn before_host_device(adapter: &IDXGIAdapter1, desc: Option<&DXGI_ADAPTER_DESC1>) {
    let Some(desc) = desc else { return };
    let env = std::env::var("CLANCY_ARC_ATOMIC64").ok();
    if !typed_atomic64_for(env.as_deref(), desc.VendorId, desc.DeviceId, !crate::host::on_wine()) {
        return;
    }
    match ask(adapter) {
        Ok(what) => tracing::info!(device = format_args!("{:#06x}", desc.DeviceId), "64-bit atomics on typed resources: {what} (CLANCY_ARC_ATOMIC64)"),
        Err(why) => tracing::warn!(
            device = format_args!("{:#06x}", desc.DeviceId),
            "64-bit atomics on typed resources: Intel's emulation not asked for: {why}; pipelines that use them are \
             refused (CLANCY_ARC_ATOMIC64)"
        ),
    }
}

/// [`before_host_device`]'s work: what was done, or why not.
fn ask(adapter: &IDXGIAdapter1) -> Result<String, String> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a plain device creation; the device is let go at the end of this call.
    unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_12_0, &mut device) }.map_err(|e| format!("no device ({e})"))?;
    let device = device.ok_or("no device")?;
    let mut native = D3D12_FEATURE_DATA_D3D12_OPTIONS9::default();
    // SAFETY: writes `native`, of the given size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS9, (&raw mut native).cast(), size_of_val(&native) as u32)
    };
    if asked.is_ok() && native.AtomicInt64OnTypedResourceSupported.as_bool() {
        return Ok("the card has its own, nothing asked".to_owned());
    }
    let path = library_path().ok_or("no igdext64.dll beside the Intel D3D12 driver")?;
    let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).chain([0]).collect();
    // SAFETY: a full, NUL-terminated path to the Intel driver's own library; kept loaded for the run.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module.is_null() {
        return Err(format!("{} does not load", path.display()));
    }
    // SAFETY: a loaded module; each type is the function's in `igdext.h`.
    let (versions, create2, create1, destroy, set) = unsafe {
        (
            function::<GetSupportedVersions>(module, c"_INTC_D3D12_GetSupportedVersions"),
            function::<CreateContext<DeviceInfo1>>(module, c"_INTC_D3D12_CreateDeviceExtensionContext2"),
            function::<CreateContext<DeviceInfo>>(module, c"_INTC_D3D12_CreateDeviceExtensionContext1"),
            function::<DestroyContext>(module, c"_INTC_DestroyDeviceExtensionContext"),
            function::<SetFeatureSupport>(module, c"_INTC_D3D12_SetFeatureSupport"),
        )
    };
    let missing = |what: &str| format!("{} has no {what}", path.display());
    let versions = versions.ok_or_else(|| missing("GetSupportedVersions"))?;
    let destroy = destroy.ok_or_else(|| missing("DestroyDeviceExtensionContext"))?;
    let set = set.ok_or_else(|| missing("SetFeatureSupport"))?;
    let raw = device.as_raw();
    let mut count = 0u32;
    // SAFETY: the count first, then the list into room for it (`igdext.h`).
    unsafe { versions(raw, std::ptr::null_mut(), &mut count) }.ok().map_err(|e| format!("no versions ({e})"))?;
    let mut list = vec![ExtensionVersion::default(); count as usize];
    // SAFETY: as above.
    unsafe { versions(raw, list.as_mut_ptr(), &mut count) }.ok().map_err(|e| format!("no versions ({e})"))?;
    list.truncate(count as usize);
    let version = list
        .iter()
        .copied()
        .max_by_key(|v| (v.hw_feature_level, v.api_version, v.revision))
        .ok_or("no extension version")?;
    let app_name: Vec<u16> = "Clancy".encode_utf16().chain([0]).collect();
    let app = ExtensionAppInfo1 {
        application_name: app_name.as_ptr(),
        application_version: AppInfoVersion::default(),
        engine_name: app_name.as_ptr(),
        engine_version: AppInfoVersion::default(),
    };
    let mut context: *mut Context = std::ptr::null_mut();
    if let Some(create) = create2 {
        // SAFETY: zeroes are a valid start for these plain structures.
        let mut info: ExtensionInfo<DeviceInfo1> = unsafe { std::mem::zeroed() };
        info.requested_extension_version = version;
        // SAFETY: a live device, the structures' sizes the library's.
        if unsafe { create(raw, &mut context, &mut info, &app) }.is_err() {
            context = std::ptr::null_mut();
        }
    }
    if context.is_null()
        && let Some(create) = create1
    {
        // SAFETY: as above.
        let mut info: ExtensionInfo<DeviceInfo> = unsafe { std::mem::zeroed() };
        info.requested_extension_version = version;
        // SAFETY: as above.
        if unsafe { create(raw, &mut context, &mut info, &app) }.is_err() {
            context = std::ptr::null_mut();
        }
    }
    if context.is_null() {
        return Err(format!("no extension context ({}.{}.{})", version.hw_feature_level, version.api_version, version.revision));
    }
    // SAFETY: a live context and a feature structure.
    let result = unsafe { set(context, &Feature { emulated_typed_64bit_atomics: 1 }) };
    // SAFETY: the context made above, not used after.
    let _ = unsafe { destroy(&mut context) };
    drop(device);
    result.ok().map_err(|e| format!("SetFeatureSupport refused ({e})"))?;
    Ok(format!(
        "Intel's emulation asked for ({}, extensions {}.{}.{})",
        path.display(),
        version.hw_feature_level,
        version.api_version,
        version.revision
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A750: u32 = 0x56a1;
    const A770: u32 = 0x56a0;
    const A580: u32 = 0x56a2;
    const B580: u32 = 0xe20b;
    const B570: u32 = 0xe20c;
    const METEOR_LAKE: u32 = 0x7d55;

    #[test]
    fn on_by_default_on_an_a_series_card_only() {
        for device in [A750, A770, A580] {
            assert!(typed_atomic64_for(None, INTEL, device, true), "{device:#x}");
            assert!(typed_atomic64_for(Some(" "), INTEL, device, true), "{device:#x}");
        }
        for device in [B580, B570, METEOR_LAKE] {
            assert!(!typed_atomic64_for(None, INTEL, device, true), "{device:#x}");
        }
    }

    #[test]
    fn never_under_wine_nor_on_another_vendor() {
        assert!(!typed_atomic64_for(None, INTEL, A750, false));
        assert!(!typed_atomic64_for(Some("1"), INTEL, A750, false));
        assert!(!typed_atomic64_for(Some("1"), 0x1002, 0x73bf, true));
        assert!(!typed_atomic64_for(Some("1"), 0x10de, 0x2786, true));
    }

    #[test]
    fn a_set_switch_wins_on_an_intel_card() {
        assert!(!typed_atomic64_for(Some("0"), INTEL, A750, true));
        assert!(!typed_atomic64_for(Some(" Off "), INTEL, A750, true));
        assert!(typed_atomic64_for(Some("1"), INTEL, B580, true));
        assert!(typed_atomic64_for(Some("on"), INTEL, METEOR_LAKE, true));
        assert!(typed_atomic64_for(Some("x"), INTEL, A750, true), "a word it does not know: the default");
        assert!(!typed_atomic64_for(Some("x"), INTEL, B580, true));
    }
}
