//! The PC as the launcher reads it: the graphics card the layer runs on and its memory, an NVIDIA
//! card anywhere in it, the screen and its refresh rate, the RAM and the page files; the
//! suggestion of options for it, and the warning when Windows cannot give a run enough memory.

use crate::paths::{Layer, wide};
use crate::texts::{Lang, fmt, text};

/// The sizes `clancy.exe` takes (`clancy-game`'s resolution option): 16:9, then wide and 16:10.
pub const RES_SIZES: [&str; 12] =
    ["3840x2160", "2560x1440", "1920x1080", "1664x936", "1600x900", "1280x720", "5120x2160", "3840x1600", "3440x1440", "2560x1080", "5120x1440", "3840x1080"];

/// The most pixels of the output a card under 10 GB is suggested for a screen taller than 1080
/// lines: 2560x1080's.
const ULTRAWIDE_PIXELS: u64 = 2560 * 1080;

#[derive(Clone, Debug)]
pub struct Hardware {
    pub gpu: String,
    /// The processor's name as the registry has it, and the threads Windows gives a program
    /// (0: unknown).
    pub cpu: String,
    pub threads: u32,
    pub vram_gb: f64,
    pub screen_w: u32,
    pub screen_h: u32,
    pub hz: u32,
    pub ram_gb: f64,
    /// The card's driver as the registry has it: its version and its date (year, month, day).
    pub driver: Option<Driver>,
    /// Resizable BAR as `clancy.exe adapter` finds it (the card's memory the processor maps),
    /// or `None` where it did not say (an older `clancy.exe`, no card).
    pub rebar: Option<bool>,
    /// The card's own BAR large (on in the BIOS), as Vulkan says it (1.7.5): it can be on while
    /// this Windows gives the layer no way to map it. `None`: unknown.
    pub bar: Option<bool>,
    /// The card has no Resizable BAR at all (an NVIDIA card before the RTX 30, 1.7.6): no BIOS
    /// setting turns it on.
    pub bar_none: bool,
    /// The card lacks what the game's pipelines need (mesh shaders, barycentrics), as
    /// `clancy.exe adapter` says (1.8.7): a GeForce GTX 10 or older, a Radeon RX 5000 or older.
    pub unsupported: bool,
    /// An NVIDIA GeForce GTX ([`is_nvidia_gtx`], by the card's real name): not supported (the
    /// owner's decision, 18/12/2026), whatever it reports; [`Self::unsupported`] is set too.
    pub gtx: bool,
    /// Which of the checks said no, with what the card answered and its driver (1.9.8).
    pub refusal: Refusal,
    /// The layer uses opacity micromaps on this card (1.9), as `clancy.exe adapter` says: ray
    /// tracing tier 1.2 and micromap hardware. `None`: it did not say.
    pub omm: Option<bool>,
    /// The name the layer read (through a `dxgi.dll` beside it, OptiScaler's) is no card Windows
    /// lists: `gpu` is then Windows' own name for the card (1.9). OptiScaler can make an AMD or
    /// Intel card pass for an NVIDIA RTX 4090, and the suggestion went by that.
    pub spoofed: Option<String>,
    /// Windows' HDR on the main monitor (Settings > Display > Use HDR), 1.9: the game's HDR10
    /// output needs it. `None`: unknown.
    pub hdr: Option<bool>,
}

/// What `clancy.exe adapter` says of why it refuses a card (`missing=`, `sm=`, `driver=`, 1.9.8);
/// empty from an older `clancy.exe`, which said only `caps=missing`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refusal {
    /// The checks that said no: `barycentrics`, `mesh_tier` (no mesh shaders) and `shader_model`
    /// (below 6.6, with mesh shaders there).
    pub missing: Vec<String>,
    /// The highest shader model the card offers ("6.5").
    pub shader_model: Option<String>,
    /// The driver's version as DXGI gives it ("31.0.101.5186").
    pub driver: Option<String>,
}

impl Hardware {
    /// The text key of the message for an unsupported card: a GTX's own, else the one that names
    /// what the card lacks ([`Self::refusal_detail`]).
    pub fn unsupported_key(&self) -> &'static str {
        if self.gtx { "m_gpu_gtx" } else { "m_gpu_unsupported" }
    }

    /// What the message for a refused card says the card lacks, and its driver: `mesh shader
    /// tier, shader model 6.6 (the card offers 6.5); driver 31.0.101.5186 (11/2025)`. The
    /// technical words stay as they are in every language.
    pub fn refusal_detail(&self) -> String {
        let r = &self.refusal;
        let mut lacks: Vec<String> = r
            .missing
            .iter()
            .map(|m| match m.as_str() {
                "barycentrics" => "barycentrics".to_owned(),
                "mesh_tier" => "mesh shader tier".to_owned(),
                "shader_model" => match &r.shader_model {
                    Some(model) => format!("shader model 6.6 (the card offers {model})"),
                    None => "shader model 6.6".to_owned(),
                },
                other => other.to_owned(),
            })
            .collect();
        if lacks.is_empty() {
            // An older clancy.exe: it said no, not which.
            lacks.push("barycentrics, mesh shader tier or shader model 6.6".to_owned());
        }
        let mut out = lacks.join(", ");
        // The registry's version and month where it has them, else the one DXGI gave.
        let driver = match (&self.driver, &r.driver) {
            (Some(d), _) if !d.version.is_empty() => Some(format!("{} ({})", d.version, d.month_year())),
            (_, Some(v)) => Some(v.clone()),
            _ => None,
        };
        if let Some(driver) = driver {
            out.push_str(&format!("; driver {driver}"));
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Driver {
    pub version: String,
    pub date: (u32, u32, u32),
    /// The maker's driver page.
    pub page: &'static str,
}

/// A driver older than this many days is called out of date: the game is recent, and its
/// players' crash reports with old drivers (device removals, black textures) go away with a
/// current one.
pub const DRIVER_OLD_DAYS: i64 = 180;

/// `DriverDate` as the registry writes it (`M-D-YYYY`).
fn driver_date(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().split('-').map(|p| p.parse::<u32>().ok());
    let (m, d, y) = (parts.next()??, parts.next()??, parts.next()??);
    ((1..=12).contains(&m) && (1..=31).contains(&d) && y >= 2000).then_some((y, m, d))
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_of(y: u32, m: u32, d: u32) -> i64 {
    let (y, m, d) = (i64::from(y) - i64::from(m <= 2), i64::from(m), i64::from(d));
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

impl Driver {
    /// The driver's age in days today.
    pub fn age_days(&self) -> i64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64 / 86_400);
        now - days_of(self.date.0, self.date.1, self.date.2)
    }

    /// The date as month/year.
    pub fn month_year(&self) -> String {
        format!("{:02}/{}", self.date.1, self.date.0)
    }
}

/// The driver of the display adapter named `gpu` (else of the one with the most memory).
fn driver_of(gpu: &str) -> Option<Driver> {
    let want = gpu.to_ascii_uppercase();
    let keys: Vec<String> = (0..32).map(|i| format!(r"{DISPLAY_CLASS}\{i:04}")).filter(|k| reg_text(k, "DriverDesc").is_some()).collect();
    let mem = |k: &String| reg_u64(k, "HardwareInformation.qwMemorySize").or_else(|| reg_u64(k, "HardwareInformation.MemorySize")).unwrap_or(0);
    let key = keys
        .iter()
        .find(|k| reg_text(k, "DriverDesc").is_some_and(|n| !want.is_empty() && n.to_ascii_uppercase() == want))
        .or_else(|| keys.iter().max_by_key(|k| mem(k)))?;
    let name = format!("{} {}", reg_text(key, "DriverDesc").unwrap_or_default(), reg_text(key, "ProviderName").unwrap_or_default()).to_ascii_uppercase();
    let page = if name.contains("NVIDIA") {
        "https://www.nvidia.com/Download/index.aspx"
    } else if name.contains("AMD") || name.contains("RADEON") || name.contains("ADVANCED MICRO") {
        "https://www.amd.com/en/support/download/drivers.html"
    } else if name.contains("INTEL") {
        "https://www.intel.com/content/www/us/en/download/785597/intel-arc-iris-xe-graphics-windows.html"
    } else {
        return None;
    };
    Some(Driver { version: reg_text(key, "DriverVersion").unwrap_or_default(), date: driver_date(&reg_text(key, "DriverDate")?)?, page })
}

/// A registry value's text, or `None`.
fn reg_text(key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegGetValueW};
    let (k, n) = (wide(key), wide(name));
    let mut buf = vec![0u16; 8192];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: terminated names; a buffer of `size` bytes.
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    } == 0;
    ok.then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

/// A REG_MULTI_SZ value's lines, or `None`.
pub(crate) fn reg_multi(key: &str, name: &str) -> Option<Vec<String>> {
    reg_text(key, name).map(|t| t.split('\0').filter(|l| !l.is_empty()).map(str::to_owned).collect())
}

fn reg_u64(key: &str, name: &str) -> Option<u64> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW};
    let (k, n) = (wide(key), wide(name));
    let mut buf = [0u8; 8];
    let mut size = 8u32;
    // SAFETY: terminated names; eight bytes.
    let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) } == 0;
    ok.then(|| match size {
        4 => u64::from(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]])),
        8 => u64::from_le_bytes(buf),
        _ => 0,
    })
}

/// Why Windows holds this PC below its full speed now, if it does: a key of the launcher's
/// texts (`power_r_*`). Battery saver on, a laptop on its battery, the Power saver plan, Windows
/// 11's power mode at Best power efficiency, or a laptop's Balanced (Windows 11's Balanced mode
/// lowers a laptop's processor and card limits; a desktop's hardly).
pub fn power_limit() -> Option<&'static str> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes";
    let mut st = SYSTEM_POWER_STATUS::default();
    // SAFETY: a sized structure.
    let ok = unsafe { GetSystemPowerStatus(&mut st) } != 0;
    // ACLineStatus: 0 on battery, 1 plugged in, 255 unknown; BatteryFlag 128: no battery, 255: unknown.
    let on_ac = !ok || st.ACLineStatus != 0;
    let battery = ok && st.BatteryFlag != 128 && st.BatteryFlag != 255;
    let plan = reg_text(KEY, "ActivePowerScheme").unwrap_or_default();
    let overlay = reg_text(KEY, if on_ac { "ActiveOverlayAcPowerScheme" } else { "ActiveOverlayDcPowerScheme" }).unwrap_or_default();
    power_reason(ok && st.SystemStatusFlag == 1, battery, on_ac, &plan, &overlay)
}

/// [`power_limit`]'s choice, from what it read: battery saver, a battery, an on-AC power, the
/// plan's GUID and the power mode's (Windows 11's overlay; none or zeros: Balanced).
fn power_reason(saver: bool, battery: bool, on_ac: bool, plan: &str, overlay: &str) -> Option<&'static str> {
    const SAVER_PLAN: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";
    const BALANCED_PLAN: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
    const EFFICIENCY: &str = "961cc777-2547-4f9d-8174-7d86181b8a7a";
    const BEST: &str = "ded574b5-45a0-4f42-8737-46345c09c238";
    let is = |v: &str, guid: &str| v.trim().trim_matches(['{', '}']).eq_ignore_ascii_case(guid);
    if saver {
        Some("power_r_saver")
    } else if battery && !on_ac {
        Some("power_r_battery")
    } else if is(plan, SAVER_PLAN) {
        Some("power_r_plan")
    } else if is(overlay, EFFICIENCY) {
        Some("power_r_efficiency")
    } else if battery && is(plan, BALANCED_PLAN) && !is(overlay, BEST) {
        Some("power_r_balanced")
    } else {
        None
    }
}

const DISPLAY_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// The graphics cards the registry lists, with their driver's version, for a log.
pub fn card_names() -> Vec<String> {
    (0..32)
        .filter_map(|i| {
            let key = format!(r"{DISPLAY_CLASS}\{i:04}");
            let name = reg_text(&key, "DriverDesc")?;
            Some(match reg_text(&key, "DriverVersion") {
                Some(v) => format!("{name} (driver {v})"),
                None => name,
            })
        })
        .collect()
}

/// The display adapters the registry lists: (name, provider, memory bytes).
fn adapters() -> Vec<(String, String, u64)> {
    (0..32)
        .filter_map(|i| {
            let key = format!(r"{DISPLAY_CLASS}\{i:04}");
            let name = reg_text(&key, "DriverDesc")?;
            let provider = reg_text(&key, "ProviderName").unwrap_or_default();
            let mem = reg_u64(&key, "HardwareInformation.qwMemorySize").or_else(|| reg_u64(&key, "HardwareInformation.MemorySize")).unwrap_or(0);
            Some((name, provider, mem))
        })
        .collect()
}

/// Whether Windows shows animations (Settings, Accessibility, Visual effects, "Animation
/// effects"): turned off, the launcher moves nothing by itself. On where it cannot be read.
pub fn animations_on() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut on: windows_sys::core::BOOL = 1;
    // SAFETY: a BOOL's room for the answer, as SPI_GETCLIENTAREAANIMATION wants.
    let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    read == 0 || on != 0
}

/// Whether a card is AMD's RDNA 4 by its name: a Radeon RX 9000 (RX 9060, RX 9070...) or a Radeon
/// AI PRO R9000 (R9700...). FSR Ray Regeneration runs on these only.
pub fn rdna4(gpu: &str) -> bool {
    let g = gpu.to_ascii_uppercase();
    let four_digits_after = |mark: &str| {
        g.match_indices(mark).any(|(at, _)| {
            let rest = &g[at + mark.len()..];
            rest.len() >= 3 && rest.as_bytes()[..3].iter().all(u8::is_ascii_digit) && rest.as_bytes().get(3).is_none_or(|b| !b.is_ascii_digit())
        })
    };
    (g.contains("AMD") || g.contains("RADEON")) && (four_digits_after("RX 9") || four_digits_after("PRO R9"))
}

/// Whether a card is AMD's, by its name.
pub fn amd(gpu: &str) -> bool {
    let g = gpu.to_ascii_uppercase();
    g.contains("AMD") || g.contains("RADEON")
}

/// An NVIDIA card in this PC (`CLANCY_LAUNCHER_NVIDIA=1` says yes, for testing).
pub fn has_nvidia() -> bool {
    std::env::var("CLANCY_LAUNCHER_NVIDIA").is_ok_and(|v| v.trim() == "1")
        || adapters().iter().any(|(n, p, _)| n.to_ascii_uppercase().contains("NVIDIA") || p.to_ascii_uppercase().contains("NVIDIA"))
}

/// Whether Intel's multi-frame generation (XeSS 3x and 4x) can run here: Intel offers it on its
/// own cards only (an AMD or NVIDIA card gets 2x from the same library). An Intel Arc card, or
/// only Intel graphics (a Core Ultra's); an Intel chip's graphics beside another maker's card do
/// not count, the game runs on the other card.
pub fn has_intel_mfg() -> bool {
    let list = adapters();
    let intel = |n: &str, p: &str| n.to_ascii_uppercase().contains("INTEL") || p.to_ascii_uppercase().contains("INTEL");
    list.iter().any(|(n, _, _)| n.to_ascii_uppercase().contains("ARC"))
        || (!list.is_empty() && list.iter().all(|(n, p, _)| intel(n, p)))
}

/// The RAM in bytes, and the commit limit (RAM and page files) in bytes.
pub fn memory() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a sized structure.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return (0, 0);
    }
    (m.ullTotalPhys, m.ullTotalPageFile)
}

/// The primary screen's size in pixels and its refresh rate.
fn screen() -> (u32, u32, u32) {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: the primary display's current mode, a sized structure.
    if unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } == 0 {
        return (1920, 1080, 60);
    }
    (mode.dmPelsWidth.max(1), mode.dmPelsHeight.max(1), if mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 60 })
}

/// The series of an RTX card by its name (`RTX 4070` 4, `RTX 5080 Laptop GPU` 5), or `None`.
pub fn rtx_series(gpu: &str) -> Option<u32> {
    let g = gpu.to_ascii_uppercase();
    g.split("RTX").skip(1).find_map(|rest| {
        let digits: String = rest.trim_start().chars().take_while(char::is_ascii_digit).collect();
        (digits.len() == 4).then(|| digits[..1].parse().ok()).flatten()
    })
}

/// The size of the monitor the game is shown on (`monitor`: `primary` or a device name, as
/// [`displays`] lists them) as an output size the game takes (`<w>x<h>`, even sides, from
/// 1280x720 to 7680x4320: the layer's own bounds), or `None`: the launcher's "the monitor's own".
pub fn monitor_resolution(monitor: &str) -> Option<String> {
    monitor_resolution_of(&displays(), monitor)
}

/// [`monitor_resolution`] over the monitors already listed (`all`, as [`displays`] gave them).
pub fn monitor_resolution_of(all: &[Display], monitor: &str) -> Option<String> {
    let (w, h) = all
        .iter()
        .find(|d| if monitor == "primary" { d.primary } else { d.device.eq_ignore_ascii_case(monitor) })
        .map_or_else(|| { let (w, h, _) = screen(); (w, h) }, |d| (d.width, d.height));
    fits_output(w, h).then(|| format!("{w}x{h}"))
}

/// A monitor of the desktop: Windows' device name (`\\.\DISPLAY2`, what `CLANCY_MONITOR` takes),
/// the monitor's own name, its current mode, and whether it is the primary.
#[derive(Clone, Debug)]
pub struct Display {
    pub device: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    pub primary: bool,
}

/// Whether Windows' HDR is on for the monitor `device` shows on (`\\.\DISPLAY1`...): its
/// advanced colour enabled, as the display configuration says. `None` where it does not say.
pub fn windows_hdr(device: &str) -> Option<bool> {
    use windows_sys::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: two counts written by the call.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) } != 0 {
        return None;
    }
    let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    // SAFETY: arrays of the sizes the counts give; the topology is not asked for.
    if unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), std::ptr::null_mut()) } != 0 {
        return None;
    }
    path.truncate(paths as usize);
    for p in &path {
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        name.header.adapterId = p.sourceInfo.adapterId;
        name.header.id = p.sourceInfo.id;
        // SAFETY: a packet of the size its header says.
        if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
            continue;
        }
        let len = name.viewGdiDeviceName.iter().position(|&c| c == 0).unwrap_or(32);
        if !String::from_utf16_lossy(&name.viewGdiDeviceName[..len]).eq_ignore_ascii_case(device) {
            continue;
        }
        let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
        color.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
        color.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
        color.header.adapterId = p.targetInfo.adapterId;
        color.header.id = p.targetInfo.id;
        // SAFETY: as above; the union is read as its plain bits.
        if unsafe { DisplayConfigGetDeviceInfo(&mut color.header) } != 0 {
            return None;
        }
        // Bit 0: the monitor can; bit 1: Windows has it on.
        return Some(unsafe { color.Anonymous.value } & 2 != 0);
    }
    None
}

/// The monitors of the desktop, in Windows' order.
pub fn displays() -> Vec<Display> {
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
        ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
    };
    fn text(w: &[u16]) -> String {
        String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())]).trim().to_owned()
    }
    let mut out = Vec::new();
    for i in 0..16 {
        let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..unsafe { std::mem::zeroed() } };
        // SAFETY: the i-th display adapter output, a structure of the size it says.
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), i, &mut dd, 0) } == 0 {
            break;
        }
        if dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
            continue;
        }
        let mut mon = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..unsafe { std::mem::zeroed() } };
        // SAFETY: the output's own (terminated) name, its first monitor.
        let named = unsafe { EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut mon, 0) } != 0;
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: the output's own (terminated) name, a sized mode structure.
        if unsafe { EnumDisplaySettingsW(dd.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) } == 0 {
            continue;
        }
        out.push(Display {
            device: text(&dd.DeviceName),
            name: if named { text(&mon.DeviceString) } else { String::new() },
            width: mode.dmPelsWidth,
            height: mode.dmPelsHeight,
            hz: mode.dmDisplayFrequency,
            primary: dd.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
        });
    }
    out
}

/// Whether the layer takes `w` x `h` as an output size (`CLANCY_RESOLUTION`).
pub fn fits_output(w: u32, h: u32) -> bool {
    (1280..=7680).contains(&w) && (720..=4320).contains(&h) && w.is_multiple_of(2) && h.is_multiple_of(2)
}

/// `clancy.exe adapter`'s card: name, memory in GB, Resizable BAR in use, the card's own BAR,
/// whether the card has none at all, whether it cannot run the game, opacity micromaps, and why it
/// is refused.
type AdapterLine = (String, f64, Option<bool>, Option<bool>, bool, bool, Option<bool>, Refusal);

/// What `clancy.exe adapter` says: the card the layer runs on (`name\tMiB\t0xVVVV`).
fn layer_adapter(layer: &Layer) -> Option<AdapterLine> {
    use std::os::windows::process::CommandExt;
    let out = crate::paths::question_output(std::process::Command::new(&layer.exe).arg("adapter").creation_flags(0x0800_0000)).ok()?;
    adapter_line(&String::from_utf8_lossy(&out.stdout))
}

/// `clancy.exe adapter`'s line (`name\tMiB\t0xVVVV[\trebar=on|off[\tbar=on|off|none|unknown]]`):
/// the card, its memory in GB, Resizable BAR in use where the line says it (1.7.4 and later),
/// the card's own BAR (1.7.5), whether the card has none at all (`none`, 1.7.6: off), and
/// whether it lacks what the game needs (`caps=missing`, 1.8.7) and whether the layer uses
/// opacity micromaps on it (`omm=on|off`, 1.9).
fn adapter_line(text: &str) -> Option<AdapterLine> {
    let line = text.lines().rev().find(|l| l.contains('\t'))?;
    let mut parts = line.split('\t');
    let name = parts.next()?.trim().to_owned();
    let mib = parts.next()?.trim().parse::<f64>().ok()?;
    let rest: Vec<&str> = parts.skip(1).map(str::trim).collect();
    let rebar = rest.iter().find_map(|p| p.strip_prefix("rebar=")).map(|v| v == "on");
    let said = rest.iter().find_map(|p| p.strip_prefix("bar="));
    let bar = said.and_then(|v| match v {
        "on" => Some(true),
        "off" | "none" => Some(false),
        _ => None,
    });
    let unsupported = rest.contains(&"caps=missing");
    let omm = rest.iter().find_map(|p| p.strip_prefix("omm=")).map(|v| v == "on");
    // Why a card is refused (1.9.8): the checks that said no, the shader model it offers, its driver.
    let value = |key: &str| rest.iter().find_map(|p| p.strip_prefix(key)).map(str::trim).filter(|v| !v.is_empty());
    let refusal = Refusal {
        missing: value("missing=").map(|v| v.split(',').map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()).collect()).unwrap_or_default(),
        shader_model: value("sm=").map(str::to_owned),
        driver: value("driver=").map(str::to_owned),
    };
    Some((name, mib / 1024.0, rebar, bar, said == Some("none"), unsupported, omm, refusal))
}

pub fn hardware(layer: Option<&Layer>) -> Hardware {
    let (mut gpu, mut vram_gb, rebar, bar, bar_none, unsupported, omm, refusal) =
        layer.and_then(layer_adapter).unwrap_or_else(|| ("?".to_owned(), 0.0, None, None, false, false, None, Refusal::default()));
    let listed = adapters();
    if vram_gb <= 0.0
        && let Some((name, _, mem)) = listed.iter().max_by_key(|a| a.2).cloned()
        && mem > 0
    {
        gpu = name;
        vram_gb = mem as f64 / f64::from(1u32 << 30);
    }
    let spoofed = real_card(&gpu, &listed).map(|real| std::mem::replace(&mut gpu, real));
    let gtx = is_nvidia_gtx(&gpu);
    let unsupported = unsupported || gtx;
    let (w, h, hz) = screen();
    let (ram, _) = memory();
    let driver = driver_of(&gpu);
    let cpu = reg_text(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").map(|n| n.trim().to_owned()).unwrap_or_default();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get() as u32);
    let hdr = displays().into_iter().find(|d| d.primary).and_then(|d| windows_hdr(&d.device));
    Hardware { gpu, cpu, threads, vram_gb, screen_w: w, screen_h: h, hz, ram_gb: ram as f64 / f64::from(1u32 << 30), driver, rebar, bar, bar_none, unsupported, gtx, refusal, omm, spoofed, hdr }
}

/// Whether `gpu` (the card's real name) is an NVIDIA GeForce GTX: no DLSS, and Clancy supports
/// NVIDIA's RTX cards only (18/12/2026).
pub fn is_nvidia_gtx(gpu: &str) -> bool {
    let g = gpu.to_ascii_uppercase();
    (g.contains("NVIDIA") || g.contains("GEFORCE")) && g.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "GTX")
}

/// Whether the Graphics page offers "Sharper distant textures": on an AMD card with 11 GB
/// (11,264 MB) or more, the layer's own gate (`clancy_hle`'s settings), and wherever the card is
/// not known (no answer yet, no name, no memory read), where the note says what it needs.
pub fn offers_amd_texture_distance(hw: Option<&Hardware>) -> bool {
    let Some(hw) = hw else { return true };
    let name = hw.gpu.trim();
    if name.is_empty() || name == "?" || hw.vram_gb <= 0.0 {
        return true;
    }
    maker(name) == Some("AMD") && hw.vram_gb >= 11.0
}

/// The maker a card's name says: NVIDIA, AMD or Intel; `None` for another.
fn maker(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_uppercase();
    if n.contains("NVIDIA") || n.contains("GEFORCE") || n.contains("QUADRO") {
        Some("NVIDIA")
    } else if n.contains("AMD") || n.contains("RADEON") {
        Some("AMD")
    } else if n.contains("INTEL") || n.contains(" ARC") {
        Some("Intel")
    } else {
        None
    }
}

/// Windows' own name for the card when the layer's `name` is no card the registry lists and
/// its maker is not among them (a name another program put in place: OptiScaler's spoofing);
/// the listed card with the most memory, Microsoft's software adapter aside.
fn real_card(name: &str, listed: &[(String, String, u64)]) -> Option<String> {
    let cards: Vec<&(String, String, u64)> = listed.iter().filter(|(n, _, _)| !n.to_ascii_uppercase().contains("MICROSOFT BASIC")).collect();
    if cards.is_empty() || cards.iter().any(|(n, _, _)| n.trim().eq_ignore_ascii_case(name.trim())) {
        return None;
    }
    let said = maker(name)?;
    if cards.iter().any(|(n, _, _)| maker(n) == Some(said)) {
        return None;
    }
    cards.iter().max_by_key(|c| c.2).map(|c| c.0.trim().to_owned())
}

/// The crowd and traffic suggested for the processor of `hw` (the game's own `crowd_density`
/// and `traffic_density`): a weak processor holds the frame with many people and cars, so 50 %
/// up to 4 threads, 75 % up to 8, 100 % beyond; an old Xeon E5 (many threads, each slow) at
/// most 75 %. `None` where the processor is unknown.
pub fn population_for(hw: &Hardware) -> Option<&'static str> {
    let by_threads = match hw.threads {
        0 => return None,
        1..=4 => "50%",
        5..=8 => "75%",
        _ => "100%",
    };
    let name = hw.cpu.to_ascii_uppercase();
    let old_server = name.contains("XEON") && name.contains("E5-");
    Some(if old_server && by_threads == "100%" { "75%" } else { by_threads })
}

/// A processor's registry name without its marks and clock: "Intel(R) Core(TM) i5-13600KF"
/// becomes "Intel Core i5-13600KF", "AMD Ryzen 5 5600 6-Core Processor" "AMD Ryzen 5 5600".
pub fn cpu_short(name: &str) -> String {
    let mut s = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    if let Some(i) = s.find(" @ ") {
        s.truncate(i);
    }
    let words: Vec<&str> = s
        .split_whitespace()
        .filter(|w| !w.eq_ignore_ascii_case("CPU") && !w.eq_ignore_ascii_case("Processor") && !w.to_ascii_lowercase().ends_with("-core"))
        .collect();
    if words.is_empty() { "?".to_owned() } else { words.join(" ") }
}

/// How much a graphics card can draw, from its name (1.9): the suggestion went by the card's
/// memory alone, and an RTX 3060 of 12 GB was given native 1080p like a strong card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// A processor's own graphics, a GTX 16, an RX 6400 / 6500: the least.
    Low,
    /// An RTX 2060, 3050, 3060, 4050, 4060, 5050, an RX 6600, 7600, an Arc A or B.
    Entry,
    /// An RTX 2070 / 2080, 3060 Ti, 3070, 4060 Ti, 5060, an RX 6700, 6750, 6800, 7700, 9060.
    Mid,
    /// An RTX 3080 / 3090, 4070 and up, 5070 and up, an RX 6800 XT and up, 7800, 7900, 9070.
    High,
}

/// The [`Tier`] of a card named `gpu`; a laptop's card one lower (its power is capped). An
/// unknown name: [`Tier::Mid`].
pub fn gpu_tier(gpu: &str) -> Tier {
    let g = gpu.to_ascii_uppercase();
    let number = |after: &str| -> Option<u32> {
        g.split(after).skip(1).find_map(|rest| {
            let digits: String = rest.trim_start().chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
    };
    let ti = g.contains(" TI") || g.contains("-TI");
    let xt = g.contains(" XT") || g.contains(" XTX");
    let tier = if let Some(n) = number("RTX") {
        match (n / 1000, n % 1000) {
            (2, m) if m < 70 => Tier::Entry,
            (2, _) => Tier::Mid,
            (3, m) if m <= 50 => Tier::Entry,
            (3, 60) if !ti => Tier::Entry,
            (3, m) if m < 80 => Tier::Mid,
            (4 | 5, m) if m <= 50 => Tier::Entry,
            (4, 60) if !ti => Tier::Entry,
            (4 | 5, m) if m < 70 => Tier::Mid,
            (2..=9, _) => Tier::High,
            _ => Tier::Mid,
        }
    } else if g.contains("GTX") {
        Tier::Low
    } else if let Some(n) = number("RX") {
        match n {
            ..=6500 => Tier::Low,
            6600..=6699 => Tier::Entry,
            6700..=6799 => Tier::Mid,
            6800 if !xt => Tier::Mid,
            6800..=6999 => Tier::High,
            7600..=7699 => Tier::Entry,
            7700..=7799 => Tier::Mid,
            7800..=7999 => Tier::High,
            9060..=9069 => Tier::Mid,
            9070..=9099 => Tier::High,
            _ => Tier::Mid,
        }
    } else if g.contains("ARC") {
        Tier::Entry
    } else if g.contains("INTEL") || (g.contains("RADEON") && (g.contains("GRAPHICS") || g.contains("780M") || g.contains("890M"))) {
        // A processor's own graphics (Intel UHD / Iris / Arc-less, Radeon 680M / 780M).
        Tier::Low
    } else {
        Tier::Mid
    };
    if g.contains("LAPTOP") || g.contains("MOBILE") || g.contains(" MAX-Q") {
        match tier {
            Tier::High => Tier::Mid,
            Tier::Mid => Tier::Entry,
            _ => Tier::Low,
        }
    } else {
        tier
    }
}

/// The game's own options the suggestion sets for `hw` (in its `settings.ini`): the crowd and
/// traffic by the processor. No effect of the game's own look is turned off ([`LOOK_EFFECTS`]: the
/// owner's, 2.0; motion blur was, from 7). On cards under 10 GB (2.0)
/// every option of [`above_default_keys`] at `default`, the title's own. No distance is shortened on
/// any card (2.0): detail, grass or textures drawn nearer is seen coming in as the player moves, and
/// the suggestion never trades that for speed.
pub fn recommendation_game(hw: &Hardware) -> Vec<(&'static str, String)> {
    let mut out = population_for(hw).map_or_else(Vec::new, |part| vec![("crowd_density", part.to_owned()), ("traffic_density", part.to_owned())]);
    // Why: the only pair of logs measured, the game's preset 3 with the global illumination,
    // reflections and ray-traced shadows high (and XeFG on), took 803 MB of the alias pool against
    // 624 MB at the default, at the same resolution: 179 MB more. A single pair, and it cannot be
    // put on one option: the catalogue itself says no reader of the preset's number was found.
    // What was measured in more than one log is the native 1080p (985 MB) against Quality (660 MB)
    // and HDR (77 to 107 MB more), both set above. So the options the PS5 Pro profile and the
    // experimental ultra quality set at the top of their scales are given back to the title's own
    // as a group ([`above_default_keys`] says which, and why no other).
    if under_10_gb(hw) {
        out.extend(above_default_keys().iter().map(|&k| (k, "default".to_owned())));
    }
    // RTX 20 and 30 (9, 2.0): Ray Reconstruction, with DLSS INT8 ([`int8_suggested`]).
    if int8_suggested(hw) {
        out.push(("dlss_rr", "on".to_owned()));
    }
    keep_the_look(&mut out);
    out
}

/// Drops from `game` any effect of the game's own look turned off ([`LOOK_EFFECTS`]): what the
/// launcher sets by itself never takes one away.
fn keep_the_look(game: &mut Vec<(&'static str, String)>) {
    game.retain(|(k, v)| !(LOOK_EFFECTS.contains(k) && v.eq_ignore_ascii_case("off")));
}

/// The key of the suggestion's one line for the game's options put back to the title's own (as
/// [`PS5_PRO_KEY`] stands for the PS5 Pro profile's); its value is the options, comma apart.
pub const BACK_TO_DEFAULT_KEY: &str = "game_options_default";

/// The game's options the suggestion puts back to `default` on cards under 10 GB (2.0): each that
/// the PS5 Pro profile ([`PS5_PRO`]) or the experimental ultra quality (`play::ULTRA_KEYS`, at
/// `ultra`) writes at the top of its scale ([`at_top`]), but those of [`NOT_A_LOOK`]. The rule: the
/// catalogue (`clancy-game`'s settings) gives none of these a number of its own, they are fields of
/// the title's whose default is the title's value, which it does not say. `default` never goes
/// below that value, and never above the value an option has now, because only a value at the top
/// of its scale is given back: a `medium` (or a 2 of 0 to 8) may be below the title's own, and is
/// left as it is.
pub fn above_default_keys() -> &'static [&'static str] {
    static KEYS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let mut keys: Vec<&'static str> = PS5_PRO.iter().filter(|(k, v)| at_top(k, v) && !NOT_A_LOOK.contains(k)).map(|(k, _)| *k).collect();
        for &k in crate::play::ULTRA_KEYS {
            if !keys.contains(&k) && !NOT_A_LOOK.contains(&k) {
                keys.push(k);
            }
        }
        keys
    })
    .as_slice()
}

/// Options of those profiles that are not a picture's level but the frame's pace or the game's
/// own features: the frame rate it asks for (the launcher's Frame rate rules it), async compute
/// and variable rate shading (they spare the card's time), the damage models (play, not looks).
/// The suggestion leaves them as they are.
const NOT_A_LOOK: &[&str] = &["desired_fps", "async_compute_enabled", "vrs_enabled", "damage_models_enabled"];

/// Whether `key` is one of [`above_default_keys`].
pub fn back_to_default(key: &str) -> bool {
    above_default_keys().contains(&key)
}

/// Whether `value` is at the top of `key`'s scale, where the title's own value cannot be above it:
/// `ultra`, `high`, `very_high` or `veryhigh`, and `on` (any case), or, of a number, the largest
/// the catalogue offers (`clancy-game`'s settings: the preset and the sun's screen-space shadows
/// 0 to 3, the high-detail vehicles 0 to 8; the decoration textures' shift is a shift down, so its
/// top is 0, the largest picture). A number of an option not named here has no known top: false.
fn at_top(key: &str, value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    match key {
        "graphics_quality_preset" | "directional_screen_space_shadow_quality" => v == "3",
        "vehicle_hd_count" => v == "8",
        "decoration_texture_shift" => v == "0",
        _ => matches!(v.as_str(), "ultra" | "high" | "very_high" | "veryhigh" | "on"),
    }
}

/// Whether `now`, the value a game option has in `settings.ini`, may be above the title's own
/// value, and so is worth giving back to it: only a value at the top of its scale ([`at_top`]).
/// `default` or nothing (the title's own), a `medium`, `low` or `off`, and the numbers between
/// the least and the most are not: they may be below the title's own, which `default` would raise.
pub fn may_exceed_default(key: &str, now: &str) -> bool {
    at_top(key, now)
}

/// `entries` of a suggestion with its [`BACK_TO_DEFAULT_KEY`] line made the options it stands for,
/// each at `default`.
pub fn expand_back_to_default(entries: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
    entries
        .into_iter()
        .flat_map(|(k, v)| {
            if k == BACK_TO_DEFAULT_KEY {
                v.split(',').filter_map(|name| above_default_keys().iter().copied().find(|key| *key == name)).map(|key| (key, "default".to_owned())).collect::<Vec<_>>()
            } else {
                vec![(k, v)]
            }
        })
        .collect()
}

/// The version of [`recommendation`] for cards of 10 GB and more, and for a card not known: a
/// launcher that finds an older one in its settings (`reco_version`) offers the suggestion once
/// again. 2 (1.6.4): the console, the streaming
/// budget back to automatic, frame generation off and two levels down of texture detail on
/// 6 GB cards, texture upgrades a frame on large cards. 3 (1.7.1): native upscaling (DLAA,
/// FSR's anti-aliasing alone) suggested only up to 1080p: it had been on every card of 12 GB
/// and more up to 1440p, where the card bound the frame (2560x1440 on an RX 7800 XT: 30 fps,
/// the card 98 % busy), so players took the layer for slow; a part of the output below 1440p
/// no smaller than ultra quality's, to stay sharp. 4 (1.8.5): the crowd and traffic by the
/// processor ([`recommendation_game`]). 5 (1.9): the DLSS version on RTX 20 and 30 cards, HDR
/// as Windows has it on the main monitor, the Light distances on cards under 7 GB. 6 (1.9):
/// by the card's [`Tier`] as well as its memory, and more sparing: native size never
/// suggested, a smaller part of the output on the weaker cards, 30 FPS but on the strongest,
/// the Light distances on the two lowest tiers, more texture upgrades only on the strongest.
/// 7 (1.9.6): the upscaler's sharpening at 0.5 and motion blur off on every card; on cards of
/// 12 GB and more the anisotropic filtering at 16x, and on AMD's of them the sharper distant
/// textures ([`wants_sharper_textures`]). See [`RECO_VERSION_UNDER_10`] for 8. In 2.0 the Light
/// distances were taken out on every card with no new version: nothing more is offered by it.
pub const RECO_VERSION: &str = "7";

/// The version of [`recommendation`] for cards under 10 GB ([`under_10_gb`]). 8 (2.0): a 1080p
/// output even on a larger screen, the upscaler never native (Balanced, where it was Quality or
/// better), frame generation, HDR and the experimental ultra quality off whatever Windows has, and
/// the game's options that the PS5 Pro profile or ultra quality raise back to the title's own
/// ([`above_default_keys`]). Nothing changed for the other cards, so they keep [`RECO_VERSION`].
pub const RECO_VERSION_UNDER_10: &str = "8";

/// The version of the suggestion for `hw`'s class of card: the one a launcher keeps in
/// `reco_version` once it has been offered. A card not known (no memory read) is of the class
/// that nothing changed for.
pub fn reco_version(hw: &Hardware) -> &'static str {
    if int8_suggested(hw) {
        RECO_VERSION_INT8
    } else if under_10_gb(hw) {
        RECO_VERSION_UNDER_10
    } else {
        RECO_VERSION
    }
}

/// The version of [`recommendation`] for the cards DLSS INT8 is suggested on ([`int8_suggested`]).
/// 9 (2.0): DLSS INT8 with Ray Reconstruction on RTX 20 and 30 cards; nothing changed for the
/// others, so they keep theirs.
pub const RECO_VERSION_INT8: &str = "9";

/// Whether the suggestion turns DLSS INT8 on, with the game's Ray Reconstruction (2.0, the owner's):
/// an RTX 20 or 30 card, the ones its package is for, with a driver not known to be older than it
/// wants. Never on an RTX 40 or 50, an AMD, Intel or GTX card. Still experimental: the suggestion
/// says so, and that the gain (Ray Reconstruction from about 31 to 34 FPS on those cards) was
/// measured by other players.
pub fn int8_suggested(hw: &Hardware) -> bool {
    crate::dlssint8::offer(&hw.gpu) == crate::dlssint8::Offer::Here && !crate::dlssint8::driver_too_old(hw)
}

/// Whether a launcher that kept `seen` in `reco_version` has the suggestion for `hw` already: its
/// version or a newer one (a PC whose card is read as another class later does not get the older
/// one again).
pub fn reco_seen(seen: &str, hw: &Hardware) -> bool {
    match (seen.parse::<u32>(), reco_version(hw).parse::<u32>()) {
        (Ok(seen), Ok(now)) => seen >= now,
        _ => false,
    }
}

/// Whether the card has the memory for the Graphics page's two switches that cost some of
/// its time (about 3 to 5% each on an RX 7800 XT at 1440p): 12 GB or more (as Windows counts
/// 12 GB, 11.5 GB and over). The High profile and the suggestion turn them on there: the
/// anisotropic filtering at 16x on every card, the sharper distant textures on AMD's alone
/// (where the layer gives them, [`offers_amd_texture_distance`]).
fn wants_sharper_textures(hw: &Hardware) -> bool {
    hw.vram_gb >= 11.5
}

/// The switches [`wants_sharper_textures`] turns on for `hw`, as settings.
fn sharper_textures(hw: &Hardware) -> Vec<(&'static str, String)> {
    if !wants_sharper_textures(hw) {
        return Vec::new();
    }
    let mut out = vec![("anisotropy", "on".to_owned())];
    if maker(hw.gpu.trim()) == Some("AMD") {
        out.push(("amd_texture_distance", "on".to_owned()));
    }
    out
}

/// Whether the card has under 10 GB of memory (10,240 MB; `vram_gb` is in GiB, so 10.0): the
/// cut the layer's own `share_min` for the alias pool makes, and where the suggestion asks the
/// least of the card ([`recommendation`]). A card whose memory is not known (0) is not under it.
pub fn under_10_gb(hw: &Hardware) -> bool {
    hw.vram_gb > 0.0 && hw.vram_gb < 10.0
}

/// Whether the card has too little memory to hold every known pipeline from the start
/// (Advanced > Make every known pipeline): over a gigabyte of it, on 8 GB cards what puts the
/// game past the card's budget.
pub fn holds_few_pipelines(hw: &Hardware) -> bool {
    under_10_gb(hw)
}

/// The upscaler at Performance, in the family `upscaler` is of (`dlss quality` gives `dlss
/// performance`, so an RTX card is never given FSR nor another card DLSS), when the Graphics
/// page should warn that frame generation (`frame_generation` anything but off) can take a card
/// under 10 GB past its memory: its context and surfaces sit outside the pools (an estimate of
/// 100 to 250 MB, not measured on its own), and a smaller render size is what is left to spare
/// memory with. `None` where there is nothing to warn of: the card has 10 GB or more or is not
/// known, frame generation is off, or the upscaler is at Performance or lower already (or is the
/// game's own).
pub fn spare_upscaler(hw: &Hardware, frame_generation: &str, upscaler: &str) -> Option<String> {
    if !under_10_gb(hw) || matches!(frame_generation, "off" | "") {
        return None;
    }
    let (family, mode) = upscaler.split_once(' ')?;
    if !matches!(family, "dlss" | "fsr" | "xess") || !matches!(mode, "native" | "ultra quality" | "quality" | "balanced") {
        return None;
    }
    Some(format!("{family} performance"))
}

/// What the Graphics page says of frame generation on a card under 10 GB (where the frame
/// generation row is on at all: [`fg_warning`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FgWarning {
    /// The upscaler is above Performance: the warning and a button for this value
    /// ([`spare_upscaler`]).
    Spare(String),
    /// Performance or lower already: the warning alone, nothing to offer.
    Plain,
}

/// The warning for frame generation on, with `upscaler` chosen, on `hw`: always on a card under
/// 10 GB, with a button where the upscaler is above Performance; `None` on a card of 10 GB or more
/// or not known, or with frame generation off.
pub fn fg_warning(hw: &Hardware, frame_generation: &str, upscaler: &str) -> Option<FgWarning> {
    if !under_10_gb(hw) || matches!(frame_generation, "off" | "") {
        return None;
    }
    Some(spare_upscaler(hw, frame_generation, upscaler).map_or(FgWarning::Plain, FgWarning::Spare))
}

/// The effects of the game's own look, as F10's catalogue names them: no suggestion,
/// profile or automatic set-up of the launcher turns one off (the owner's, 2.0: the original picture, as the game makes it). The player may.
pub const LOOK_EFFECTS: &[&str] = &["motion_blur", "vignette", "film_grain", "lens_flares", "depth_of_field", "heat_haze"];

/// The suggestion for `hw`: resolution, upscaler, frame rate, texture detail, console,
/// streaming budget, texture upgrades a frame and, on cards under 10 GB, frame generation (off)
/// and HDR (off), with a 1080p output and no native upscaling (2.0).
///
/// From players' reports (1.5-1.6, and larp's): on 6 and 8 GB cards textures load late or
/// blurry and the title stops at a starved streaming pool (+0x2279daa) unless its memory is
/// spared: textures one (8 GB) or two (6 GB) levels down, frame generation off (its targets
/// take the card's memory), and the title as Series S, whose own streaming budget (3977 MB)
/// is the smaller (Series X: 6236 MB). The streaming budget itself is best automatic, sized
/// by the card since 1.6.4 (`clancy_gpu` `pager`): a value pinned in the launcher stays the
/// same on every card. On cards of 12 GB and more the budget is not what holds textures
/// back: the title upgrades at most 5 a frame, and more fill a new scene sooner.
/// The Graphics page's profiles: a set of choices for the whole picture at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// What costs least: for a PC that struggles.
    Light,
    /// The console's own look, as the card's memory allows.
    Balanced,
    /// A sharper picture and farther detail, for a strong PC.
    High,
    /// The look of the console's PS5 Pro version: its graphics options
    /// ([`PS5_PRO`]), the upscaler at quality.
    Ps5Pro,
}

/// The game's own options of the PS5 Pro profile: the PS5 Pro version's look
/// as a community preset of the title's options gives it (credited in
/// NOTICE). Only the options it sets; the others stay as they are.
pub const PS5_PRO: &[(&str, &str)] = &[
    ("bvh_quality", "ultra"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "high"),
    ("mirror_quality", "high"),
    ("directional_shadow_quality", "medium"),
    ("local_shadow_quality", "low"),
    ("shadow_soft_shadows", "low"),
    ("directional_screen_space_shadow_quality", "2"),
    ("desired_fps", "30"),
    ("graphics_quality_preset", "3"),
    ("lighting_quality", "high"),
    ("particle_quality", "high"),
    ("subsurface_scatter_quality", "high"),
    ("tessellation", "high"),
    ("texture_quality", "high"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "high"),
    ("async_compute_enabled", "on"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "high"),
    ("decoration_texture_shift", "0"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "high"),
    ("hair_gpu_memory_budget", "high"),
    ("hair_simulation_quality", "high"),
    ("texture_streaming_quality", "medium"),
    ("people_texture_limit", "high"),
    ("people_props_texture_limit", "high"),
    ("pom_quality", "high"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "high"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("tree_tessellation_enabled", "on"),
    ("vehicle_texture_limit", "ultra"),
    ("vehicle_hd_count", "2"),
    ("volumetrics_lighting_quality", "medium"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_texture_limit", "medium"),
    ("map_msaa", "on"),
    ("vrs_enabled", "on"),
    ("timecycle_quality", "medium"),
];

/// The key a profile's change of every [`PS5_PRO`] option goes by, as one
/// line of its dialog; written as the options themselves.
pub const PS5_PRO_KEY: &str = "ps5_pro_options";

/// The launcher's choices of `profile` for `hw`, then the game's own options (its
/// `settings.ini`, live while it runs). The recommendation for this PC is the fourth way.
/// Settings as keys and values.
pub type Choices = Vec<(&'static str, String)>;

/// The upscaler in `mode` by the card's maker, for what the launcher picks by itself (a profile,
/// the suggestion, a first start): DLSS on an NVIDIA RTX card; the game's own on another NVIDIA
/// card (a GTX has no DLSS, and FSR is never offered on an NVIDIA card); FSR on any other.
pub fn card_upscaler(gpu: &str, mode: &str) -> String {
    let g = gpu.to_ascii_uppercase();
    if !g.contains("NVIDIA") {
        format!("fsr {mode}")
    } else if g.contains("RTX") {
        format!("dlss {mode}")
    } else {
        "game taa".to_owned()
    }
}

pub fn profile(hw: &Hardware, profile: Profile) -> (Choices, Choices) {
    let v = hw.vram_gb;
    let known = v > 0.0;
    let (upscaler, rate, texture, console, ultra_off) = match profile {
        Profile::Light => ("performance", "default", if known && v < 7.0 { "2 levels down" } else { "1 level down" }, "series-s", true),
        Profile::Balanced => (
            "quality",
            "default",
            if known && v < 7.0 {
                "2 levels down"
            } else if known && v < 9.0 {
                "1 level down"
            } else {
                "full"
            },
            if known && v < 9.0 { "series-s" } else { "series-x" },
            true,
        ),
        Profile::High => (
            // Native size only up to a 1080 screen, and never under 10 GB (2.0): the 1080p native
            // takes 985 MB of the alias pool against 660 MB at Quality, on a card of 8 GB whose
            // budget is 6,340 to 7,150 MB after Windows' share.
            if !under_10_gb(hw) && hw.screen_h > 0 && hw.screen_h <= 1080 { "native" } else { "quality" },
            "default",
            if known && v < 9.0 { "1 level down" } else { "full" },
            "series-x",
            false,
        ),
        Profile::Ps5Pro => ("quality", "default", if known && v < 9.0 { "1 level down" } else { "full" }, "series-x", false),
    };
    let mut ours = vec![
        ("upscaler", card_upscaler(&hw.gpu, upscaler)),
        ("frame_rate", rate.to_owned()),
        ("texture_detail", texture.to_owned()),
        ("frame_generation", "off".to_owned()),
        ("console", console.to_owned()),
    ];
    if ultra_off {
        ours.push(("quality_ultra", "off".to_owned()));
    }
    if profile == Profile::High {
        ours.extend(sharper_textures(hw));
    }
    // The distances (detail, grass, textures) are the player's alone (2.0): nearer is seen coming in
    // as the player moves, and no profile sets them, up or down.
    let people = if profile == Profile::Light { "50%" } else { "100%" };
    let mut game = vec![("crowd_density", people.to_owned()), ("traffic_density", people.to_owned())];
    if profile == Profile::Ps5Pro {
        game.push((PS5_PRO_KEY, String::new()));
    }
    keep_the_look(&mut game);
    (ours, game)
}

pub fn recommendation(hw: &Hardware) -> Vec<(&'static str, String)> {
    // 2.0: a card under 10 GB. On a real 8 GB card the budget after Windows' share is 6,340 to
    // 7,150 MB, and the game alone takes 6,150 to 6,306 MB at its peak at 1440p, so every 100 MB
    // counts: 1080p output, the upscaler never native, frame generation, HDR and the ultra quality
    // off, and the game's raised options back to the title's own (what each takes is said where it
    // is set).
    let few = under_10_gb(hw);
    let screen = format!("{}x{}", hw.screen_w, hw.screen_h);
    let sizes: Vec<(&str, u32, u32)> = RES_SIZES
        .iter()
        .map(|s| {
            let (w, h) = s.split_once('x').unwrap_or(("0", "0"));
            (*s, w.parse().unwrap_or(0), h.parse().unwrap_or(0))
        })
        .collect();
    let res = if few && hw.screen_h > 1080 {
        // A screen taller than 1080 is given 1080 lines: 1440p takes 70 to 115 MB more of the
        // alias pool than 1080p at the same render size, and the upscaler's context and the swap
        // chain, outside the pool, grow with the output as well. The largest listed size of up to
        // 1080 lines in the screen's own shape and of no more pixels than 2560x1080 (that on a
        // 3440x1440 ultrawide; a 32:9's 3840x1080 is half as many again), else 1920x1080.
        let aspect = f64::from(hw.screen_w) / f64::from(hw.screen_h);
        sizes
            .iter()
            .filter(|s| s.2 > 0 && s.2 <= 1080 && u64::from(s.1) * u64::from(s.2) <= ULTRAWIDE_PIXELS && (f64::from(s.1) / f64::from(s.2) - aspect).abs() < 0.05)
            .max_by_key(|s| u64::from(s.1) * u64::from(s.2))
            .map_or_else(|| "1920x1080".to_owned(), |s| s.0.to_owned())
    } else if RES_SIZES.contains(&screen.as_str()) {
        screen
    } else if fits_output(hw.screen_w, hw.screen_h) {
        // A screen of a size not in the list (2560x1600, 5120x2160...): its own size.
        "monitor".to_owned()
    } else {
        let aspect = f64::from(hw.screen_w) / f64::from(hw.screen_h.max(1));
        let fit: Vec<_> = sizes.iter().filter(|s| s.1 <= hw.screen_w && s.2 <= hw.screen_h).collect();
        let largest = |want: f64| {
            fit.iter()
                .filter(|s| (f64::from(s.1) / f64::from(s.2) - want).abs() < 0.05)
                .max_by_key(|s| u64::from(s.1) * u64::from(s.2))
                .map(|s| s.0.to_owned())
        };
        largest(aspect).or_else(|| largest(16.0 / 9.0)).unwrap_or_else(|| "1280x720".to_owned())
    };
    // `monitor` (the screen's own size) has its height in the screen, not in its text.
    let h: u32 = if res == "monitor" { hw.screen_h } else { res.split_once('x').and_then(|(_, h)| h.parse().ok()).unwrap_or(1080) };
    let v = hw.vram_gb;
    // 1.9: by the card's tier, the part of the output drawn, never the native size (DLAA,
    // FSR's anti-aliasing alone: players took the layer for slow). From players' reports of
    // 1.8: the suggestion asked too much of the weaker cards, which went by their memory alone.
    let tier = gpu_tier(&hw.gpu);
    let mut upscaler = match (h, tier) {
        (..=720, Tier::Low) => "fsr quality",
        (..=720, _) => "fsr ultra quality",
        (..=1080, Tier::Low) => "fsr performance",
        (..=1080, Tier::Entry) => "fsr balanced",
        (..=1080, Tier::Mid) => "fsr quality",
        (..=1080, Tier::High) => "fsr ultra quality",
        (..=1440, Tier::Low | Tier::Entry) => "fsr performance",
        (..=1440, Tier::Mid) => "fsr balanced",
        (..=1440, Tier::High) => "fsr quality",
        (_, Tier::Low | Tier::Entry) => "fsr ultra performance",
        (_, Tier::Mid) => "fsr performance",
        (_, Tier::High) => "fsr balanced",
    }
    .to_owned();
    // Less memory than the tier's usual: a step smaller still (a part of a 6 GB card's memory
    // the larger targets would take).
    if v > 0.0 && v < 7.0 && upscaler == "fsr quality" {
        upscaler = "fsr balanced".to_owned();
    }
    // 2.0, under 10 GB: never native (1080p native takes 985 MB of the alias pool, Quality 660 MB
    // and Balanced 624 MB), and Balanced where the table gives Quality or better; Quality stays
    // the player's to pick. From Balanced down the table's own value is kept (the weak tiers'
    // Performance too). Over 1080 lines, which `few` never gets from the output above, this would
    // still hold Quality (about 815 MB at 1440p) and native out: Performance or Balanced only.
    if few && matches!(upscaler.as_str(), "fsr native" | "fsr ultra quality" | "fsr quality") {
        upscaler = "fsr balanced".to_owned();
    }
    // The table's mode by the card's maker ([`card_upscaler`]): never FSR on an NVIDIA card.
    let upscaler_is_dlss = card_upscaler(&hw.gpu, "").starts_with("dlss");
    if let Some(mode) = upscaler.strip_prefix("fsr ") {
        upscaler = card_upscaler(&hw.gpu, mode);
    }
    // The game's own cap, 30 since 2.0 (the owner's): it holds it evenly on most cards (it draws 26
    // to 40 in the city on them; a cap it cannot reach leaves the frames uneven). Raising it is the
    // player's.
    let rate = "default";
    let small = v > 0.0 && v < 9.0;
    let texture = if v > 0.0 && v < 7.0 {
        "2 levels down"
    } else if small {
        "1 level down"
    } else {
        "full"
    };
    let console = if small { "series-s" } else { "series-x" };
    let upgrades = if v >= 11.5 && tier == Tier::High { "20" } else { "default" };
    let mut out = vec![
        ("resolution", res),
        ("upscaler", upscaler),
        ("frame_rate", rate.to_owned()),
        ("texture_detail", texture.to_owned()),
        ("console", console.to_owned()),
        ("stream_budget", "default".to_owned()),
        ("texture_upgrades", upgrades.to_owned()),
    ];
    // Frame generation off under 10 GB (2.0; under 9 GB until 1.9): it leaves the alias pool as it
    // is, but its context and surfaces sit outside the pools, an estimated 100 to 250 MB.
    if few {
        out.push(("frame_generation", "off".to_owned()));
    }
    // The upscaler's sharpening at 0.5 on every card: its default since 2.0 (0.2 before, when this
    // was a little stronger). Kept as a number: changed to `default`, the suggestion would be offered
    // again to everyone who took it, for no change on the screen.
    out.push(("sharpening", "0.5".to_owned()));
    // RTX 20 and 30 (9, 2.0): DLSS INT8, with the game's Ray Reconstruction ([`recommendation_game`]).
    if int8_suggested(hw) {
        out.push((crate::dlssint8::KEY, "on".to_owned()));
    }
    out.extend(sharper_textures(hw));
    if holds_few_pipelines(hw) {
        out.push(("pipelines_all", "off".to_owned()));
    }
    // The newest DLSS (its transformer model) costs RTX 20 and 30 cards more of the frame than
    // on RTX 40 and 50, whose tensor cores run it faster: 3.7.20's older model there.
    if upscaler_is_dlss {
        let older = matches!(rtx_series(&hw.gpu), Some(2 | 3));
        out.push(("dlss_version", if older { "3.7.20" } else { "newest" }.to_owned()));
    }
    // The game's HDR10 shows right only with Windows' HDR on for its monitor. Under 10 GB (2.0) it
    // is off even then: the HDR10 swap chain (format 24 against 28) took 77 to 107 MB more of the
    // alias pool in the logs measured.
    if few {
        out.push(("hdr", "off".to_owned()));
    } else if let Some(on) = hw.hdr {
        out.push(("hdr", if on { "on" } else { "off" }.to_owned()));
    }
    // The experimental ultra quality (every option of `play::ULTRA_KEYS` at ultra) off under 10 GB:
    // its options are given back to the title's own by [`recommendation_game`].
    if few {
        out.push(("quality_ultra", "off".to_owned()));
    }
    out
}

/// A number as .NET's `N0` gives it in `lang`: rounded, thousands by `,` (English) or `.`.
pub fn n0(value: f64, lang: Lang) -> String {
    let sep = lang.thousands();
    crate::paths::thousands(value.max(0.0).round() as u64, sep)
}

pub(crate) fn free_and_total(drive: &str) -> Option<(f64, f64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root = wide(&format!("{drive}\\"));
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: a terminated root path; two outputs.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } != 0;
    ok.then(|| (free as f64 / f64::from(1u32 << 30), total as f64 / f64::from(1u32 << 30)))
}

/// Below this (RAM and page files, GB) PLAY does not start the game (1.7.3: the page file
/// required, the 40 GB a run needs; 32 GB until 1.7.2, a warning between).
pub const BLOCK_GB: f64 = 40.0;

/// The page file to set on a PC with `ram_gb` of RAM, as Windows' Custom size takes it (MB,
/// plain digits): its initial size what makes 40 GB with the RAM (at least 4 GB), its
/// maximum 8 GB more for room.
pub fn page_file_mb(ram_gb: f64) -> (u64, u64) {
    let initial = ((40.0 - ram_gb).ceil().max(4.0) as u64) * 1024;
    (initial, initial + 8 * 1024)
}

/// Whether a PC that can commit `reach_gb` (RAM and page files) is kept from PLAY.
pub fn blocks(reach_gb: f64) -> bool {
    reach_gb < BLOCK_GB
}

/// The warning when Windows can commit less than a run needs (RAM and page files, 40 GB), and
/// whether PLAY is refused ([`blocks`]), or `None`. A file of a fixed size counts at its maximum; one Windows manages grows only as far
/// as the drive's free space and Windows' own cap for it (three times the RAM, at least 4 GB, at
/// most an eighth of the drive). Mixed or unreadable: not judged.
pub fn memory_check(lang: Lang) -> Option<(String, bool, f64)> {
    const NEED_GB: f64 = 40.0;
    let (ram, limit) = memory();
    if ram == 0 {
        return None;
    }
    let ram_gb = ram as f64 / f64::from(1u32 << 30);
    let files = reg_text(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management", "PagingFiles")?;
    let mut fixed_gb = 0.0;
    let mut managed: Vec<String> = Vec::new();
    for entry in files.split('\0') {
        let p: Vec<&str> = entry.split_whitespace().collect();
        let Some(first) = p.first() else { continue };
        let (min, max) = (p.get(1).and_then(|v| v.parse::<i64>().ok()), p.get(2).and_then(|v| v.parse::<i64>().ok()));
        let is_managed = first.starts_with('?') || p.len() < 3 || (min == Some(0) && max == Some(0));
        if is_managed {
            let drive = if first.starts_with('?') {
                std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned())
            } else {
                first.chars().take(2).collect()
            }
            .to_ascii_uppercase();
            if !managed.contains(&drive) {
                managed.push(drive);
            }
        } else {
            fixed_gb += max.unwrap_or(0) as f64 / 1024.0;
        }
    }
    let t = |k| text(lang, k);
    if !managed.is_empty() {
        if fixed_gb > 0.0 {
            return None;
        }
        let now_gb = (limit.saturating_sub(ram)) as f64 / f64::from(1u32 << 30);
        let (mut free, mut cap) = (0.0, 0.0);
        for d in &managed {
            let (f, total) = free_and_total(d)?;
            free += f;
            cap += (3.0 * ram_gb).max(4.0).min(total / 8.0);
        }
        let reach = ram_gb + (now_gb + free).min(cap);
        if reach >= NEED_GB {
            return None;
        }
        let by_disk = now_gb + free < cap && ram_gb + cap >= NEED_GB;
        let fix = if by_disk {
            fmt(t("m_memory_disk"), &[&n0((NEED_GB - reach).ceil(), lang), &managed.join(", ")])
        } else {
            {
                let (initial, max) = page_file_mb(ram_gb);
                fmt(t("m_memory_fixed"), &[&initial.to_string(), &max.to_string()])
            }
        };
        let now = fmt(t("m_memory_now"), &[&n0((now_gb + free).min(cap), lang)]);
        let block = blocks(reach);
        let template = t(if block { "m_memory_block" } else { "m_memory" });
        return Some((fmt(template, &[&n0(reach, lang), &n0(ram_gb, lang), &now, &fix]), block, reach));
    }
    let reach = ram_gb + fixed_gb;
    if reach >= NEED_GB {
        return None;
    }
    let now = fmt(t("m_memory_now"), &[&n0(fixed_gb, lang)]);
    let (initial, max) = page_file_mb(ram_gb);
    let fix = fmt(t("m_memory_fixed"), &[&initial.to_string(), &max.to_string()]);
    let block = blocks(reach);
    let template = t(if block { "m_memory_block" } else { "m_memory" });
    Some((fmt(template, &[&n0(reach, lang), &n0(ram_gb, lang), &now, &fix]), block, reach))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_limits_are_said_from_saver_battery_plan_and_mode() {
        const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
        const BEST: &str = "{ded574b5-45a0-4f42-8737-46345c09c238}";
        // A desktop on Balanced: nothing to say.
        assert_eq!(power_reason(false, false, true, BALANCED, ""), None);
        assert_eq!(power_reason(true, true, true, BALANCED, BEST), Some("power_r_saver"));
        assert_eq!(power_reason(false, true, false, BALANCED, BEST), Some("power_r_battery"));
        assert_eq!(power_reason(false, false, true, "a1841308-3541-4fab-bc81-f71556f20b4a", ""), Some("power_r_plan"));
        assert_eq!(power_reason(false, false, true, BALANCED, "961CC777-2547-4F9D-8174-7D86181B8A7A"), Some("power_r_efficiency"));
        // A laptop plugged in: Balanced said, Best performance not.
        assert_eq!(power_reason(false, true, true, BALANCED, "00000000-0000-0000-0000-000000000000"), Some("power_r_balanced"));
        assert_eq!(power_reason(false, true, true, BALANCED, BEST), None);
        // The High performance plan on a laptop: nothing.
        assert_eq!(power_reason(false, true, true, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", ""), None);
    }

    #[test]
    fn crowd_and_traffic_follow_the_processor() {
        let with = |cpu: &str, threads: u32| Hardware { cpu: cpu.into(), threads, ..hw("AMD Radeon RX 6600", 8.0, 1920, 1080, 60) };
        assert_eq!(population_for(&with("Intel(R) Core(TM) i5-4590 CPU @ 3.30GHz", 4)), Some("50%"));
        assert_eq!(population_for(&with("Intel(R) Core(TM) i3-10100F CPU @ 3.60GHz", 8)), Some("75%"));
        assert_eq!(population_for(&with("AMD Ryzen 5 5600 6-Core Processor", 12)), Some("100%"));
        assert_eq!(population_for(&with("Intel(R) Xeon(R) CPU E5-2670 v3 @ 2.30GHz", 24)), Some("75%"));
        assert_eq!(population_for(&with("", 0)), None);
        assert_eq!(cpu_short("13th Gen Intel(R) Core(TM) i5-13600KF"), "13th Gen Intel Core i5-13600KF");
        assert_eq!(cpu_short("AMD Ryzen 5 5600 6-Core Processor             "), "AMD Ryzen 5 5600");
        assert_eq!(cpu_short("Intel(R) Xeon(R) CPU E5-2670 v3 @ 2.30GHz"), "Intel Xeon E5-2670 v3");
        // The crowd and the traffic, and on an 8 GB card the options that the PS5 Pro and ultra quality
        // raise at `default` (2.0); no distance, and no effect of the look (motion blur stays).
        assert_eq!(recommendation_game(&with("AMD Ryzen 5 5600 6-Core Processor", 12)).len(), 2 + above_default_keys().len());
    }

    #[test]
    fn sharper_distant_textures_are_offered_on_amd_cards_of_11_gb_or_more_or_an_unknown_card() {
        assert!(offers_amd_texture_distance(Some(&hw("AMD Radeon RX 7800 XT", 15.98, 2560, 1440, 144))));
        assert!(offers_amd_texture_distance(Some(&hw("AMD Radeon RX 6700 XT", 11.98, 2560, 1440, 144))));
        assert!(offers_amd_texture_distance(Some(&hw("AMD Radeon RX 9070", 11.0, 2560, 1440, 144))));
        assert!(!offers_amd_texture_distance(Some(&hw("AMD Radeon RX 7600", 7.98, 1920, 1080, 60))));
        assert!(!offers_amd_texture_distance(Some(&hw("AMD Radeon RX 6700", 9.98, 1920, 1080, 60))));
        assert!(!offers_amd_texture_distance(Some(&hw("NVIDIA GeForce RTX 4080", 15.99, 2560, 1440, 144))));
        assert!(!offers_amd_texture_distance(Some(&hw("Intel(R) Arc(TM) B580", 11.87, 1920, 1080, 60))));
        // Not known: shown, its note says what it needs.
        assert!(offers_amd_texture_distance(None));
        assert!(offers_amd_texture_distance(Some(&hw("?", 0.0, 1920, 1080, 60))));
        assert!(offers_amd_texture_distance(Some(&hw("AMD Radeon RX 7900 XTX", 0.0, 1920, 1080, 60))));
    }

    #[test]
    fn profiles_follow_the_card() {
        let get = |list: &[(&str, String)], k: &str| list.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        let amd = hw("AMD Radeon RX 6600", 8.0, 1920, 1080, 60);
        let (ours, game) = profile(&amd, Profile::Light);
        assert_eq!(get(&ours, "upscaler").unwrap(), "fsr performance");
        assert_eq!(get(&ours, "console").unwrap(), "series-s");
        assert_eq!(get(&game, "crowd_density").unwrap(), "50%");
        let (ours, _) = profile(&amd, Profile::Balanced);
        assert_eq!(get(&ours, "texture_detail").unwrap(), "1 level down");
        let rtx = hw("NVIDIA GeForce RTX 4070", 12.0, 2560, 1440, 165);
        let (ours, game) = profile(&rtx, Profile::High);
        assert_eq!(get(&ours, "upscaler").unwrap(), "dlss quality");
        assert_eq!(get(&ours, "texture_detail").unwrap(), "full");
        assert_eq!(get(&ours, "quality_ultra"), None);
        // No profile sets a distance.
        for p in [Profile::Light, Profile::Balanced, Profile::High, Profile::Ps5Pro] {
            let (_, game) = profile(&rtx, p);
            assert!(["object_detail_distance", "grass_lod", "texture_distance_all"].iter().all(|k| get(&game, k).is_none()), "{p:?}");
        }
        assert_eq!(get(&game, "crowd_density").unwrap(), "100%");
        let (ours, _) = profile(&hw("NVIDIA GeForce RTX 3050", 6.0, 1920, 1080, 60), Profile::Light);
        assert_eq!(get(&ours, "upscaler").unwrap(), "dlss performance");
        assert_eq!(get(&ours, "texture_detail").unwrap(), "2 levels down");
    }

    /// Anisotropic filtering 16x and the sharper distant textures: turned on by the High
    /// profile and the suggestion on cards of 12 GB and more only, the textures on AMD's alone;
    /// the other profiles leave both as they are.
    #[test]
    fn the_texture_switches_follow_the_card_memory_and_maker() {
        let get = |list: &[(&str, String)], k: &str| list.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        let on = Some("on".to_owned());
        let amd_16 = hw("AMD Radeon RX 7800 XT", 15.98, 2560, 1440, 144);
        let amd_12 = hw("AMD Radeon RX 6700 XT", 11.98, 2560, 1440, 144);
        let amd_8 = hw("AMD Radeon RX 7600", 7.98, 1920, 1080, 60);
        let rtx_12 = hw("NVIDIA GeForce RTX 4070", 11.99, 2560, 1440, 165);
        let rtx_8 = hw("NVIDIA GeForce RTX 4060", 7.99, 1920, 1080, 60);
        for card in [&amd_16, &amd_12] {
            let (ours, _) = profile(card, Profile::High);
            assert_eq!((get(&ours, "anisotropy"), get(&ours, "amd_texture_distance")), (on.clone(), on.clone()), "{}", card.gpu);
            let reco = recommendation(card);
            assert_eq!((get(&reco, "anisotropy"), get(&reco, "amd_texture_distance")), (on.clone(), on.clone()), "{}", card.gpu);
        }
        let (ours, _) = profile(&rtx_12, Profile::High);
        assert_eq!((get(&ours, "anisotropy"), get(&ours, "amd_texture_distance")), (on.clone(), None));
        let reco = recommendation(&rtx_12);
        assert_eq!((get(&reco, "anisotropy"), get(&reco, "amd_texture_distance")), (on.clone(), None));
        for card in [&amd_8, &rtx_8] {
            let (ours, _) = profile(card, Profile::High);
            assert_eq!((get(&ours, "anisotropy"), get(&ours, "amd_texture_distance")), (None, None), "{}", card.gpu);
            let reco = recommendation(card);
            assert_eq!((get(&reco, "anisotropy"), get(&reco, "amd_texture_distance")), (None, None), "{}", card.gpu);
        }
        for card in [&amd_16, &amd_8, &rtx_12, &rtx_8] {
            for which in [Profile::Light, Profile::Balanced, Profile::Ps5Pro] {
                let (ours, _) = profile(card, which);
                assert_eq!((get(&ours, "anisotropy"), get(&ours, "amd_texture_distance")), (None, None), "{} {which:?}", card.gpu);
            }
        }
    }

    /// The suggestion's sharpening at 0.5 on every card, and no effect of the game's look turned off.
    #[test]
    fn the_suggestion_sharpens_and_leaves_motion_blur_as_the_game_has_it_on_every_card() {
        let get = |list: &[(&str, String)], k: &str| list.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        for card in [
            hw("AMD Radeon RX 7800 XT", 15.98, 2560, 1440, 144),
            hw("AMD Radeon RX 7600", 7.98, 1920, 1080, 60),
            hw("NVIDIA GeForce RTX 4070", 11.99, 2560, 1440, 165),
            hw("NVIDIA GeForce RTX 3050", 5.99, 1920, 1080, 60),
            hw("?", 0.0, 1920, 1080, 60),
        ] {
            assert_eq!(get(&recommendation(&card), "sharpening").as_deref(), Some("0.5"), "{}", card.gpu);
            assert_eq!(get(&recommendation_game(&card), "motion_blur"), None, "{}", card.gpu);
            for which in [Profile::Light, Profile::Balanced, Profile::High, Profile::Ps5Pro] {
                assert_eq!(get(&profile(&card, which).0, "sharpening"), None);
            }
        }
    }

    /// The owner's (2.0): no suggestion, no profile (nor the PS5 Pro preset it writes) turns an effect
    /// of the game's own look off, on any card.
    #[test]
    fn no_suggestion_nor_profile_turns_an_effect_of_the_look_off() {
        let off = |list: &[(&str, String)]| list.iter().filter(|(k, v)| LOOK_EFFECTS.contains(k) && v == "off").count();
        for card in [
            hw("AMD Radeon RX 7800 XT", 15.98, 2560, 1440, 144),
            hw("AMD Radeon RX 7600", 7.98, 1920, 1080, 60),
            hw("NVIDIA GeForce RTX 4070", 11.99, 2560, 1440, 165),
            hw("NVIDIA GeForce RTX 3050", 5.99, 1920, 1080, 60),
            hw("Intel(R) Arc(TM) B580 Graphics", 11.6, 2560, 1440, 144),
            hw("?", 0.0, 1920, 1080, 60),
        ] {
            assert_eq!(off(&recommendation(&card)) + off(&recommendation_game(&card)), 0, "{}", card.gpu);
            for which in [Profile::Light, Profile::Balanced, Profile::High, Profile::Ps5Pro] {
                let (ours, game) = profile(&card, which);
                assert_eq!(off(&ours) + off(&game), 0, "{} {which:?}", card.gpu);
            }
        }
        assert!(PS5_PRO.iter().all(|(k, v)| !(LOOK_EFFECTS.contains(k) && *v == "off")));
    }

    /// DLSS INT8 with Ray Reconstruction is suggested on RTX 20 and 30 cards only (its driver not known
    /// to be too old), and those cards see the suggestion again (9); no other card's version moves.
    #[test]
    fn dlss_int8_with_ray_reconstruction_is_suggested_on_rtx_20_and_30_only() {
        let get = |r: &[(&str, String)], k: &str| r.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        for gpu in ["NVIDIA GeForce RTX 3070", "NVIDIA GeForce RTX 2060 SUPER", "NVIDIA GeForce RTX 3060 Laptop GPU", "NVIDIA GeForce RTX 3080 Ti"] {
            let card = hw(gpu, 8.0, 2560, 1440, 144);
            assert!(int8_suggested(&card), "{gpu}");
            assert_eq!(get(&recommendation(&card), "dlss_int8").as_deref(), Some("on"), "{gpu}");
            assert_eq!(get(&recommendation_game(&card), "dlss_rr").as_deref(), Some("on"), "{gpu}");
            assert_eq!(reco_version(&card), "9", "{gpu}");
            assert!(!reco_seen("8", &card) && !reco_seen("7", &card) && reco_seen("9", &card), "{gpu}");
        }
        for (gpu, before) in [
            ("NVIDIA GeForce RTX 4070", "7"),
            ("NVIDIA GeForce RTX 4060", "8"),
            ("NVIDIA GeForce RTX 5080", "7"),
            ("NVIDIA GeForce RTX 3050 A Laptop GPU", "8"),
            ("NVIDIA GeForce GTX 1660 SUPER", "8"),
            ("AMD Radeon RX 7800 XT", "7"),
            ("Intel(R) Arc(TM) B580 Graphics", "7"),
        ] {
            let vram = if before == "8" { 8.0 } else { 16.0 };
            let card = hw(gpu, vram, 2560, 1440, 144);
            assert!(!int8_suggested(&card), "{gpu}");
            assert_eq!(get(&recommendation(&card), "dlss_int8"), None, "{gpu}");
            assert_eq!(get(&recommendation_game(&card), "dlss_rr"), None, "{gpu}");
            assert_eq!(reco_version(&card), before, "{gpu}");
        }
        // A driver read and older than the package wants: not suggested.
        let mut old = hw("NVIDIA GeForce RTX 3070", 8.0, 2560, 1440, 144);
        old.driver = Some(Driver { version: "31.0.15.5222".into(), date: (2024, 3, 1), page: "https://www.nvidia.com/drivers" });
        assert!(crate::dlssint8::driver_too_old(&old) && !int8_suggested(&old));
    }

    #[test]
    fn the_ps5_pro_profile_takes_the_preset_at_the_games_own_cap() {
        let get = |list: &[(&str, String)], k: &str| list.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        let (ours, game) = profile(&hw("AMD Radeon RX 7800 XT", 16.0, 2560, 1440, 144), Profile::Ps5Pro);
        assert_eq!(get(&ours, "upscaler").unwrap(), "fsr quality");
        // The game's own cap, 30 since 2.0 (the owner's), in every profile.
        assert_eq!(get(&ours, "frame_rate").unwrap(), "default");
        assert_eq!(get(&ours, "console").unwrap(), "series-x");
        assert_eq!(get(&ours, "texture_detail").unwrap(), "full");
        assert_eq!(get(&ours, "quality_ultra"), None);
        assert!(get(&game, PS5_PRO_KEY).is_some());
        let (ours, _) = profile(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60), Profile::Ps5Pro);
        assert_eq!(get(&ours, "upscaler").unwrap(), "dlss quality");
        assert_eq!(get(&ours, "texture_detail").unwrap(), "1 level down");
        // Each option once.
        let mut keys: Vec<&str> = PS5_PRO.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), PS5_PRO.len());
    }

    /// Nothing the launcher picks by itself gives FSR to an NVIDIA card: the suggestion and every
    /// profile on a GTX 1660 and a GTX 1080 take the game's own, on an RTX 3060 DLSS.
    #[test]
    fn no_choice_of_the_launchers_gives_fsr_to_an_nvidia_card() {
        for (gpu, want) in [("NVIDIA GeForce GTX 1660 SUPER", "game taa"), ("NVIDIA GeForce GTX 1080", "game taa"), ("NVIDIA GeForce RTX 3060", "dlss ")] {
            for (vram, h) in [(6.0, 1080), (8.0, 1440), (12.0, 2160)] {
                let pc = hw(gpu, vram, h * 16 / 9, h, 60);
                let up = |c: &Choices| c.iter().find(|(k, _)| *k == "upscaler").map(|(_, v)| v.clone()).unwrap();
                let reco = up(&recommendation(&pc));
                assert!(reco.starts_with(want), "{gpu} {vram} GB {h}p: {reco}");
                for p in [Profile::Light, Profile::Balanced, Profile::High, Profile::Ps5Pro] {
                    let (ours, _) = profile(&pc, p);
                    assert!(up(&ours).starts_with(want), "{gpu} {p:?}: {}", up(&ours));
                }
            }
        }
        assert_eq!(card_upscaler("AMD Radeon RX 7800 XT", "quality"), "fsr quality");
        assert_eq!(card_upscaler("Intel(R) Arc(TM) B580 Graphics", "balanced"), "fsr balanced");
        assert_eq!(card_upscaler("NVIDIA RTX A5000", "quality"), "dlss quality");
        assert_eq!(card_upscaler("NVIDIA Quadro P4000", "quality"), "game taa");
    }

    fn hw(gpu: &str, vram: f64, w: u32, h: u32, hz: u32) -> Hardware {
        Hardware { gpu: gpu.into(), cpu: String::new(), threads: 0, vram_gb: vram, screen_w: w, screen_h: h, hz, ram_gb: 32.0, driver: None, rebar: None, bar: None, bar_none: false, unsupported: false, gtx: false, refusal: Refusal::default(), omm: None, spoofed: None, hdr: None }
    }

    #[test]
    fn rtx_50_cards_are_known_by_name() {
        assert_eq!(rtx_series("NVIDIA GeForce RTX 5070 Ti"), Some(5));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 5090 Laptop GPU"), Some(5));
        assert_ne!(rtx_series("NVIDIA GeForce RTX 4090"), Some(5));
        assert_ne!(rtx_series("NVIDIA GeForce RTX 3060"), Some(5));
        assert_ne!(rtx_series("NVIDIA RTX A5000"), Some(5));
        assert_ne!(rtx_series("AMD Radeon RX 7800 XT"), Some(5));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 4070 SUPER"), Some(4));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 3060"), Some(3));
        assert_eq!(rtx_series("NVIDIA RTX A5000"), None);
    }

    #[test]
    fn play_is_kept_from_a_pc_under_40_gb_and_the_page_file_to_set() {
        assert!(blocks(24.0));
        assert!(blocks(39.9));
        assert!(!blocks(40.0));
        // 16 GB of RAM: 24 GB more, up to 32; 32 GB: 8 up to 16; 64 GB: the 4 GB least.
        assert_eq!(page_file_mb(16.0), (24576, 32768));
        assert_eq!(page_file_mb(31.9), (9216, 17408));
        assert_eq!(page_file_mb(64.0), (4096, 12288));
    }

    #[test]
    fn the_adapter_line_says_resizable_bar_where_it_can() {
        let (name, gb, rebar, bar, none, _, _, _) = adapter_line("D3D12 runtime: ...\nNVIDIA GeForce RTX 3060 Ti\t8192\t0x10de\trebar=off\n").unwrap();
        assert_eq!((name.as_str(), gb, rebar, bar, none), ("NVIDIA GeForce RTX 3060 Ti", 8.0, Some(false), None, false));
        // A card with none at all: off, and said so.
        let line = adapter_line("NVIDIA GeForce RTX 2060 SUPER\t8192\t0x10de\trebar=off\tbar=none").unwrap();
        assert_eq!((line.3, line.4), (Some(false), true));
        assert_eq!(adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002\trebar=on").unwrap().2, Some(true));
        // On in the BIOS, but no upload heaps on this Windows: in use no, the card's yes.
        let line = adapter_line("NVIDIA GeForce RTX 4070\t12282\t0x10de\trebar=off\tbar=on").unwrap();
        assert_eq!((line.2, line.3), (Some(false), Some(true)));
        assert_eq!(adapter_line("X\t8192\t0x1002\trebar=off\tbar=unknown").unwrap().3, None);
        // An older clancy.exe says nothing of it.
        assert_eq!(adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002").unwrap().2, None);
        // 1.8.7: whether the card has what the game's pipelines need.
        assert!(adapter_line("NVIDIA GeForce GTX 1080\t8059\t0x10de\trebar=off\tbar=none\tcaps=missing").unwrap().5);
        assert!(!adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002\trebar=on\tbar=on\tcaps=ok").unwrap().5);
        assert!(!adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002\trebar=on").unwrap().5);
        assert_eq!(adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002\trebar=on\tbar=on\tcaps=ok\tomm=off").unwrap().6, Some(false));
        assert_eq!(adapter_line("NVIDIA GeForce RTX 4070\t12282\t0x10de\trebar=on\tbar=on\tcaps=ok\tomm=on").unwrap().6, Some(true));
        assert_eq!(adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002\trebar=on").unwrap().6, None);
    }

    #[test]
    fn a_refused_card_is_said_with_the_check_that_failed_and_its_driver() {
        // 1.9.8: which checks said no, the shader model the card offers, the driver.
        let line = "Intel(R) Arc(TM) A750 Graphics\t8096\t0x8086\trebar=on\tbar=on\tcaps=missing\tomm=off\tmissing=shader_model\tsm=6.5\tmesh_tier=10\tdriver=30.0.101.1191";
        let (name, _, _, _, _, unsupported, _, refusal) = adapter_line(line).unwrap();
        assert_eq!(name, "Intel(R) Arc(TM) A750 Graphics");
        assert!(unsupported);
        assert_eq!(refusal, Refusal { missing: vec!["shader_model".into()], shader_model: Some("6.5".into()), driver: Some("30.0.101.1191".into()) });
        let mut hw = hw("Intel(R) Arc(TM) A750 Graphics", 8.0, 1920, 1080, 60);
        hw.refusal = refusal;
        assert_eq!(hw.refusal_detail(), "shader model 6.6 (the card offers 6.5); driver 30.0.101.1191");
        // The registry's version and month win where it has them.
        hw.driver = Some(Driver { version: "31.0.101.5186".into(), date: (2024, 11, 7), page: "" });
        assert_eq!(hw.refusal_detail(), "shader model 6.6 (the card offers 6.5); driver 31.0.101.5186 (11/2024)");
        // Two checks, and a card with no mesh shaders at all.
        hw.refusal = adapter_line("X\t4096\t0x10de\tcaps=missing\tmissing=barycentrics,mesh_tier\tsm=6.4").unwrap().7;
        assert_eq!(hw.refusal_detail(), "barycentrics, mesh shader tier; driver 31.0.101.5186 (11/2024)");
        // An older clancy.exe says only that it is missing: said so, with no driver where none is known.
        let (.., refusal) = adapter_line("NVIDIA GeForce GTX 1080\t8059\t0x10de\trebar=off\tbar=none\tcaps=missing").unwrap();
        assert_eq!(refusal, Refusal::default());
        hw.refusal = refusal;
        hw.driver = None;
        assert_eq!(hw.refusal_detail(), "barycentrics, mesh shader tier or shader model 6.6");
        // A card that passes says nothing of the kind.
        let (.., refusal) = adapter_line("AMD Radeon RX 7800 XT\t16368\t0x1002\trebar=on\tbar=on\tcaps=ok\tomm=off\tsm=6.8\tmesh_tier=10\tdriver=32.0.21001.9005").unwrap();
        assert_eq!(refusal.missing, Vec::<String>::new());
        assert_eq!(refusal.shader_model.as_deref(), Some("6.8"));
    }

    #[test]
    fn a_card_name_no_card_of_windows_has_is_replaced_by_windows_own() {
        let card = |n: &str, mem: u64| (n.to_owned(), String::new(), mem << 30);
        let amd = [card("AMD Radeon RX 7600", 8), card("Microsoft Basic Render Driver", 0)];
        // OptiScaler's spoofing: an RTX 4090 on a PC with only an AMD card.
        assert_eq!(real_card("NVIDIA GeForce RTX 4090", &amd).as_deref(), Some("AMD Radeon RX 7600"));
        // The real name, or one of a maker Windows lists: kept.
        assert_eq!(real_card("AMD Radeon RX 7600", &amd), None);
        assert_eq!(real_card("AMD Radeon RX 7600 XT", &amd), None);
        let both = [card("AMD Radeon(TM) Graphics", 1), card("NVIDIA GeForce RTX 4060 Laptop GPU", 8)];
        assert_eq!(real_card("NVIDIA GeForce RTX 4060 Laptop GPU", &both), None);
        // Nothing listed, or a name of no known maker: kept.
        assert_eq!(real_card("NVIDIA GeForce RTX 4090", &[]), None);
        assert_eq!(real_card("Some card", &amd), None);
    }

    #[test]
    fn driver_dates_and_ages() {
        assert_eq!(driver_date("11-26-2025"), Some((2025, 11, 26)));
        assert_eq!(driver_date("2-3-2026 "), Some((2026, 2, 3)));
        assert_eq!(driver_date("13-1-2026"), None);
        assert_eq!(driver_date("x"), None);
        assert_eq!(days_of(1970, 1, 1), 0);
        assert_eq!(days_of(2000, 3, 1), 11_017);
        assert_eq!(days_of(2026, 12, 10) - days_of(2026, 6, 13), 180);
    }

    #[test]
    fn an_nvidia_gtx_is_not_supported_and_an_rtx_or_another_maker_is() {
        for gtx in ["NVIDIA GeForce GTX 1660 SUPER", "NVIDIA GeForce GTX 1650", "NVIDIA GeForce GTX 1080 Ti", "GeForce GTX 1060 6GB"] {
            assert!(is_nvidia_gtx(gtx), "{gtx}");
        }
        for other in ["NVIDIA GeForce RTX 3060", "NVIDIA GeForce RTX 4090 Laptop GPU", "AMD Radeon RX 6600", "Intel(R) Arc(TM) B580 Graphics", "NVIDIA RTX A2000", "?"] {
            assert!(!is_nvidia_gtx(other), "{other}");
        }
    }

    #[test]
    fn an_rx_9000_is_told_by_its_name() {
        for yes in ["AMD Radeon RX 9070 XT", "AMD Radeon RX 9070", "AMD Radeon RX 9060 XT", "AMD Radeon AI PRO R9700"] {
            assert!(rdna4(yes), "{yes}");
        }
        for no in ["AMD Radeon RX 7900 XTX", "AMD Radeon RX 6950 XT", "AMD Radeon RX 590", "AMD Radeon R9 290X", "NVIDIA GeForce RTX 5090", "Intel(R) Arc(TM) B580 Graphics", "AMD Radeon(TM) 890M"] {
            assert!(!rdna4(no), "{no}");
        }
        assert!(amd("AMD Radeon RX 7800 XT") && amd("AMD Radeon(TM) Graphics") && !amd("NVIDIA GeForce RTX 4070"));
    }

    #[test]
    fn cards_are_ranked_by_name() {
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 3060"), Tier::Entry);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 3060 Ti"), Tier::Mid);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 4060"), Tier::Entry);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 4060 Ti"), Tier::Mid);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 4070 SUPER"), Tier::High);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 4070 Laptop GPU"), Tier::Mid);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 2060"), Tier::Entry);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 2080 Ti"), Tier::Mid);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 3080"), Tier::High);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 5060"), Tier::Mid);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 5050"), Tier::Entry);
        assert_eq!(gpu_tier("NVIDIA GeForce RTX 5090"), Tier::High);
        assert_eq!(gpu_tier("NVIDIA GeForce GTX 1660 SUPER"), Tier::Low);
        assert_eq!(gpu_tier("AMD Radeon RX 6600"), Tier::Entry);
        assert_eq!(gpu_tier("AMD Radeon RX 6750 XT"), Tier::Mid);
        assert_eq!(gpu_tier("AMD Radeon RX 6800"), Tier::Mid);
        assert_eq!(gpu_tier("AMD Radeon RX 6800 XT"), Tier::High);
        assert_eq!(gpu_tier("AMD Radeon RX 7600"), Tier::Entry);
        assert_eq!(gpu_tier("AMD Radeon RX 7800 XT"), Tier::High);
        assert_eq!(gpu_tier("AMD Radeon RX 9060 XT"), Tier::Mid);
        assert_eq!(gpu_tier("AMD Radeon RX 9070 XT"), Tier::High);
        assert_eq!(gpu_tier("AMD Radeon RX 6500 XT"), Tier::Low);
        assert_eq!(gpu_tier("AMD Radeon 780M Graphics"), Tier::Low);
        assert_eq!(gpu_tier("Intel(R) Arc(TM) B580 Graphics"), Tier::Entry);
        assert_eq!(gpu_tier("Intel(R) UHD Graphics 770"), Tier::Low);
        assert_eq!(gpu_tier("Some Card"), Tier::Mid);
    }

    #[test]
    fn the_suggestion_follows_the_card_and_the_screen() {
        let r = recommendation(&hw("AMD Radeon RX 7800 XT", 16.0, 2560, 1440, 165));
        assert_eq!(r.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["2560x1440", "fsr quality", "default", "full", "series-x", "default", "20", "0.5", "on", "on"]);
        let r = recommendation(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60));
        assert_eq!(r.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["1920x1080", "dlss balanced", "default", "1 level down", "series-s", "default", "default", "off", "0.5", "off", "newest", "off", "off"]);
        // 1.9: DLSS 3.7.20 on RTX 20 and 30 cards, HDR as Windows has it on the main monitor.
        let pick = |r: &[(&str, String)], k: &str| r.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        assert_eq!(pick(&recommendation(&hw("NVIDIA GeForce RTX 3070", 8.0, 1920, 1080, 60)), "dlss_version").as_deref(), Some("3.7.20"));
        assert_eq!(pick(&recommendation(&hw("NVIDIA GeForce RTX 2060", 6.0, 1920, 1080, 60)), "dlss_version").as_deref(), Some("3.7.20"));
        assert_eq!(pick(&recommendation(&hw("AMD Radeon RX 7800 XT", 16.0, 2560, 1440, 165)), "dlss_version"), None);
        // Every pipeline held from the start: turned off where the card has little memory, else
        // as the player has it.
        assert_eq!(pick(&recommendation(&hw("AMD Radeon RX 7600", 8.0, 1920, 1080, 60)), "pipelines_all").as_deref(), Some("off"));
        assert_eq!(pick(&recommendation(&hw("AMD Radeon RX 7800 XT", 16.0, 2560, 1440, 165)), "pipelines_all"), None);
        let mut on = hw("AMD Radeon RX 7800 XT", 16.0, 2560, 1440, 165);
        on.hdr = Some(true);
        assert_eq!(pick(&recommendation(&on), "hdr").as_deref(), Some("on"));
        on.hdr = Some(false);
        assert_eq!(pick(&recommendation(&on), "hdr").as_deref(), Some("off"));
        // No distance shortened, on any card (2.0): it is seen as pop-in.
        for (gpu, vram) in [("NVIDIA GeForce RTX 2060", 6.0), ("NVIDIA GeForce RTX 3060", 12.0), ("Intel(R) UHD Graphics 770", 1.0), ("NVIDIA GeForce RTX 4070", 12.0)] {
            let game = recommendation_game(&hw(gpu, vram, 1920, 1080, 60));
            for key in ["object_detail_distance", "grass_lod", "texture_distance_all"] {
                assert_eq!(pick(&game, key), None, "{gpu}: {key}");
            }
        }
        // Never the native size; the part drawn by the card's tier.
        let up = |g: &str, v: f64, w: u32, h: u32| recommendation(&hw(g, v, w, h, 60))[1].1.clone();
        assert_eq!(up("NVIDIA GeForce RTX 3060", 12.0, 1920, 1080), "dlss balanced");
        // Under 10 GB (2.0): Balanced where the table gave Quality or better, and a 1080p output
        // on a 1440p screen (so an RTX 4060's Performance of 1.9 is Balanced now).
        assert_eq!(up("NVIDIA GeForce RTX 3070", 8.0, 1920, 1080), "dlss balanced");
        assert_eq!(up("NVIDIA GeForce RTX 3070", 12.0, 1920, 1080), "dlss quality");
        assert_eq!(up("NVIDIA GeForce RTX 4070 SUPER", 12.0, 2560, 1440), "dlss quality");
        assert_eq!(up("NVIDIA GeForce RTX 4060", 8.0, 2560, 1440), "dlss balanced");
        assert_eq!(up("NVIDIA GeForce RTX 4060", 12.0, 2560, 1440), "dlss performance");
        assert_eq!(up("NVIDIA GeForce RTX 4090", 24.0, 3840, 2160), "dlss balanced");
        assert_eq!(up("AMD Radeon RX 6600", 8.0, 1280, 720), "fsr balanced");
        assert_eq!(up("AMD Radeon RX 6600", 12.0, 1280, 720), "fsr ultra quality");
        // Never FSR on an NVIDIA card: the game's own on a GTX.
        assert_eq!(up("NVIDIA GeForce GTX 1660", 6.0, 1920, 1080), "game taa");
        // The game's own cap (30, 2.0) on every card and screen: raising it is the player's.
        let rate = |g: &str, v: f64, hz: u32| recommendation(&hw(g, v, 1920, 1080, hz))[2].1.clone();
        assert_eq!(rate("NVIDIA GeForce RTX 3060", 12.0, 144), "default");
        assert_eq!(rate("NVIDIA GeForce RTX 4080", 16.0, 144), "default");
        assert_eq!(rate("NVIDIA GeForce RTX 4080", 16.0, 50), "default");
        for p in [Profile::Light, Profile::Balanced, Profile::High, Profile::Ps5Pro] {
            let (ours, _) = profile(&hw("NVIDIA GeForce RTX 4080", 16.0, 2560, 1440, 144), p);
            assert_eq!(pick(&ours, "frame_rate").as_deref(), Some("default"), "{p:?}");
        }
        // A 2560x1600 screen gets its own size, and the upscaler of a 1600-line output.
        let r = recommendation(&hw("NVIDIA GeForce RTX 4080", 16.0, 2560, 1600, 60));
        assert_eq!((r[0].1.as_str(), r[1].1.as_str()), ("monitor", "dlss balanced"));
        // 1366x768 is in no list: its own size (1.7.2), a 768-line output.
        let r = recommendation(&hw("Intel Arc", 6.0, 1366, 768, 50));
        assert_eq!(r.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["monitor", "fsr balanced", "default", "2 levels down", "series-s", "default", "default", "off", "0.5", "off", "off", "off"]);
        // 2560x1600 (16:10) with an unknown card of 12 GB: the middle tier, Series X, the card's
        // own texture detail, the title's texture upgrades, frame generation left as chosen; the
        // sharpening, and the two texture switches of an AMD card of 12 GB.
        let r = recommendation(&hw("AMD", 12.0, 2560, 1600, 60));
        assert_eq!(r[0].1, "monitor");
        assert_eq!(r[1].1, "fsr performance");
        assert_eq!(r.iter().map(|x| x.1.as_str()).skip(3).collect::<Vec<_>>(), ["full", "series-x", "default", "default", "0.5", "on", "on"]);
    }

    /// 2.0: under 10 GB the suggestion asks a 1080p output, never the native size, Balanced where
    /// it gave Quality or better, no frame generation, no HDR and the game's own graphics preset.
    #[test]
    fn a_card_under_10_gb_is_suggested_a_picture_that_fits_its_memory() {
        let pick = |r: &[(&str, String)], k: &str| r.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        let res = |g: &str, v: f64, w: u32, h: u32| pick(&recommendation(&hw(g, v, w, h, 60)), "resolution").unwrap();
        // A screen of more than 1080 lines is given 1080: 16:9 as 1920x1080, an ultrawide in its own
        // shape where a listed size has it, else 1920x1080.
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 2560, 1440), "1920x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 3840, 2160), "1920x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 3440, 1440), "2560x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 3840, 1600), "2560x1080");
        // A 32:9's own 3840x1080 is of more pixels than 2560x1080: 1920x1080.
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 5120, 1440), "1920x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 5120, 2160), "2560x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 2560, 1600), "1920x1080");
        // Up to 1080 lines the screen stays as it is.
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 1920, 1080), "1920x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 2560, 1080), "2560x1080");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 1280, 720), "1280x720");
        assert_eq!(res("AMD Radeon RX 7600", 8.0, 1366, 768), "monitor");
        // 10 GB or more, or a card whose memory is not known: the screen's own, as before.
        assert_eq!(res("AMD Radeon RX 6750 XT", 10.0, 2560, 1440), "2560x1440");
        assert_eq!(res("AMD Radeon RX 6750 XT", 9.99, 2560, 1440), "1920x1080");
        assert_eq!(res("AMD Radeon RX 7600", 0.0, 3440, 1440), "3440x1440");
        // Never native, never past Balanced, whatever the tier and the screen; DLSS on an NVIDIA RTX
        // card only, FSR on every other.
        let screens = [(1280, 720), (1920, 1080), (2560, 1080), (2560, 1440), (3440, 1440), (3840, 2160)];
        for (gpu, vram, dlss) in [
            ("AMD Radeon RX 7600", 8.0, false),
            ("AMD Radeon RX 7800 XT", 9.5, false),
            ("Intel(R) Arc(TM) B580 Graphics", 9.0, false),
            ("NVIDIA GeForce RTX 3070", 8.0, true),
            ("NVIDIA GeForce RTX 3060 Ti", 8.0, true),
            ("NVIDIA GeForce RTX 4090", 9.5, true),
        ] {
            for (w, h) in screens {
                let up = pick(&recommendation(&hw(gpu, vram, w, h, 60)), "upscaler").unwrap();
                let (family, mode) = up.split_once(' ').unwrap();
                assert_eq!(family == "dlss", dlss, "{gpu} {w}x{h}: {up}");
                assert!(matches!(mode, "balanced" | "performance" | "ultra performance"), "{gpu} {w}x{h}: {up}");
            }
        }
        // Balanced is the default of the middle and the upper tiers, in both families.
        let up = |g: &str, w: u32, h: u32| pick(&recommendation(&hw(g, 8.0, w, h, 60)), "upscaler").unwrap();
        assert_eq!(up("AMD Radeon RX 7600", 2560, 1440), "fsr balanced");
        assert_eq!(up("NVIDIA GeForce RTX 3070", 1920, 1080), "dlss balanced");
        assert_eq!(up("NVIDIA GeForce RTX 4080", 3840, 2160), "dlss balanced");
        // The weak tiers keep Performance, on the screen they were given or a larger one.
        for (w, h) in [(1920, 1080), (2560, 1440), (3440, 1440)] {
            assert_eq!(up("AMD Radeon RX 6500 XT", w, h), "fsr performance", "{w}x{h}");
            assert_eq!(up("NVIDIA GeForce RTX 3050", w, h), "dlss balanced", "{w}x{h}");
        }
        // Frame generation and HDR off, with Windows' HDR on, off or not known.
        for hdr in [None, Some(false), Some(true)] {
            for gpu in ["NVIDIA GeForce RTX 4060", "AMD Radeon RX 7600"] {
                let mut card = hw(gpu, 8.0, 2560, 1440, 60);
                card.hdr = hdr;
                let r = recommendation(&card);
                assert_eq!(pick(&r, "frame_generation").as_deref(), Some("off"), "{gpu} {hdr:?}");
                assert_eq!(pick(&r, "hdr").as_deref(), Some("off"), "{gpu} {hdr:?}");
            }
        }
        // 9 to 10 GB: the texture detail and the console of the larger cards, the rest of the smaller.
        let r = recommendation(&hw("NVIDIA GeForce RTX 3070", 9.5, 2560, 1440, 60));
        // An RTX 30: DLSS INT8 on too (9, 2.0).
        assert_eq!(r.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["1920x1080", "dlss balanced", "default", "full", "series-x", "default", "default", "off", "0.5", "on", "off", "3.7.20", "off", "off"]);
        // The game's graphics preset at the title's own, under 10 GB only.
        let preset = |v: f64| pick(&recommendation_game(&hw("NVIDIA GeForce RTX 4070", v, 1920, 1080, 60)), "graphics_quality_preset");
        assert_eq!(preset(8.0).as_deref(), Some("default"));
        assert_eq!(preset(9.99).as_deref(), Some("default"));
        assert_eq!(preset(10.0), None);
        assert_eq!(preset(12.0), None);
        assert_eq!(preset(0.0), None);
        // The experimental ultra quality off, with every other.
        assert_eq!(pick(&recommendation(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60)), "quality_ultra").as_deref(), Some("off"));
        assert_eq!(pick(&recommendation(&hw("NVIDIA GeForce RTX 4070", 12.0, 1920, 1080, 60)), "quality_ultra"), None);
    }

    /// 2.0: a screen taller than 1080 lines is given a listed size of up to 1080 lines and 2560x1080's
    /// pixels, or 1920x1080, whatever the shape (portrait, 32:9, odd sizes); a screen up to 1080
    /// lines is as it was: a listed size, or its own (`monitor`).
    #[test]
    fn the_output_suggested_under_10_gb_is_always_a_listed_size_or_the_monitors_own_up_to_1080_lines() {
        let pick = |r: &[(&str, String)], k: &str| r.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        let widths = [0, 480, 640, 1024, 1080, 1280, 1366, 1440, 1600, 1680, 1920, 2160, 2560, 3440, 3840, 5120, 7680];
        let heights = [0, 480, 720, 768, 900, 1080, 1200, 1440, 1600, 1920, 2160, 2560, 3840, 4320];
        for gpu in ["AMD Radeon RX 7600", "NVIDIA GeForce RTX 3070", "AMD Radeon RX 6500 XT"] {
            for w in widths {
                for h in heights {
                    let r = pick(&recommendation(&hw(gpu, 8.0, w, h, 60)), "resolution").unwrap();
                    let listed = RES_SIZES.contains(&r.as_str());
                    assert!(listed || (r == "monitor" && h <= 1080), "{gpu} {w}x{h}: {r}");
                    if h > 1080 {
                        let (rw, rh) = r.split_once('x').map(|(a, b)| (a.parse::<u64>().unwrap(), b.parse::<u64>().unwrap())).expect(&r);
                        assert!(rh <= 1080 && rw * rh <= 2560 * 1080, "{gpu} {w}x{h}: {r}");
                    }
                    // 10 GB and more: the screen's own, or a listed size that fits it, as before.
                    let big = pick(&recommendation(&hw(gpu, 12.0, w, h, 60)), "resolution").unwrap();
                    assert!(RES_SIZES.contains(&big.as_str()) || big == "monitor", "{gpu} {w}x{h}: {big}");
                }
            }
        }
        // The shapes the review named.
        let res = |w: u32, h: u32| pick(&recommendation(&hw("AMD Radeon RX 7600", 8.0, w, h, 60)), "resolution").unwrap();
        assert_eq!(res(7680, 1080), "monitor");
        assert_eq!(res(1080, 1920), "1920x1080");
        assert_eq!(res(2160, 3840), "1920x1080");
        assert_eq!(res(3440, 1440), "2560x1080");
        assert_eq!(res(5120, 1440), "1920x1080");
        assert_eq!(res(7680, 4320), "1920x1080");
    }

    /// 2.0: each game option the PS5 Pro profile or ultra quality writes at the top of its scale is
    /// in the group put back to `default` on a card under 10 GB; the ones below the top (a `medium`,
    /// a 2 of 0 to 8), the lowest levels, and the options neither writes, are not.
    #[test]
    fn the_options_the_ps5_pro_and_ultra_raise_go_back_to_default_under_10_gb() {
        let keys = above_default_keys();
        // Once each.
        let mut sorted = keys.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len());
        // What the PS5 Pro profile raises: the global illumination, reflections, mirrors, ray-traced
        // shadows and the game's preset, among the rest; the texture shift at 0 is the largest picture.
        for key in ["global_illumination_quality", "reflection_quality", "mirror_quality", "rt_dynamic_shadows", "rt_lod_light_shadows", "bvh_quality", "graphics_quality_preset", "decoration_texture_shift", "water_quality", "texture_quality"] {
            assert!(keys.contains(&key), "{key}");
            assert!(back_to_default(key), "{key}");
        }
        // The PS5 Pro's 2 high-detail vehicles and sun screen-space shadows 2 are below the top of
        // their scales and nothing else raises them: not in it.
        for key in ["vehicle_hd_count", "directional_screen_space_shadow_quality"] {
            assert!(!keys.contains(&key) && !back_to_default(key), "{key}");
        }
        // What only ultra quality raises.
        for key in crate::play::ULTRA_KEYS {
            assert!(keys.contains(key), "{key}");
        }
        assert!(keys.contains(&"tree_quality") && keys.contains(&"water_tessellation_quality"));
        // Every option of the PS5 Pro profile is in it that it writes at the top of its scale, or
        // that ultra quality writes (at ultra): not a `medium`, a `low`, an `off`, a 2.
        for (key, value) in PS5_PRO {
            let wanted = (at_top(key, value) || crate::play::ULTRA_KEYS.contains(key)) && !NOT_A_LOOK.contains(key);
            assert_eq!(keys.contains(key), wanted, "{key} = {value}");
        }
        // The frame's pace and the game's own features are left as they are.
        for key in NOT_A_LOOK {
            assert!(!back_to_default(key), "{key}");
        }
        assert!(!back_to_default("motion_blur"));
        assert!(!back_to_default("crowd_density") && !back_to_default("object_detail_distance"));
        // Only the top of a scale may be above the title's own: `default` would raise a `medium`, a
        // 2 of 0 to 8 or the preset 1, which may be below it, and what a file without the key means
        // is the title's own already.
        for (key, value) in [
            ("vehicle_hd_count", "2"),
            ("vehicle_hd_count", "0"),
            ("directional_shadow_quality", "medium"),
            ("global_illumination_quality", "medium"),
            ("directional_screen_space_shadow_quality", "2"),
            ("graphics_quality_preset", "1"),
            ("graphics_quality_preset", "2"),
            ("graphics_quality_preset", "0"),
            ("rt_directional_shadows", "low"),
            ("map_msaa", "off"),
            ("decoration_texture_shift", "3"),
            ("decoration_texture_shift", "1"),
            ("global_illumination_quality", "default"),
            ("global_illumination_quality", ""),
            ("global_illumination_quality", " Default "),
            // A number of an option whose top is not known.
            ("some_unknown_option", "3"),
        ] {
            assert!(!may_exceed_default(key, value), "{key} = {value}");
        }
        for (key, value) in [
            ("reflection_quality", "high"),
            ("global_illumination_quality", "high"),
            ("global_illumination_quality", "HIGH"),
            ("water_quality", "ultra"),
            ("some_quality", "very_high"),
            ("some_quality", "veryhigh"),
            ("graphics_quality_preset", "3"),
            ("directional_screen_space_shadow_quality", "3"),
            ("vehicle_hd_count", "8"),
            ("map_msaa", "on"),
            ("map_msaa", " On "),
            ("decoration_texture_shift", "0"),
        ] {
            assert!(may_exceed_default(key, value), "{key} = {value}");
        }
        // A card under 10 GB is given each at `default` (never a lower level), a card of 10 GB and more none.
        let small = recommendation_game(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60));
        for key in keys {
            assert_eq!(small.iter().find(|x| x.0 == *key).map(|x| x.1.as_str()), Some("default"), "{key}");
        }
        for card in [hw("NVIDIA GeForce RTX 4070", 12.0, 1920, 1080, 60), hw("NVIDIA GeForce RTX 3080", 10.0, 1920, 1080, 60), hw("?", 0.0, 1920, 1080, 60)] {
            let list = recommendation_game(&card);
            assert!(list.iter().all(|x| !back_to_default(x.0)), "{}", card.gpu);
        }
        // The one line of the dialog stands for the options it lists, each at `default`.
        let one = vec![("motion_blur", "off".to_owned()), (BACK_TO_DEFAULT_KEY, "global_illumination_quality,tree_quality,no_such_key".to_owned())];
        assert_eq!(
            expand_back_to_default(one),
            vec![("motion_blur", "off".to_owned()), ("global_illumination_quality", "default".to_owned()), ("tree_quality", "default".to_owned())]
        );
    }

    /// 2.0: a card under 10 GB has its own version of the suggestion; a launcher that saw 7 has
    /// the other cards' (a PC not read yet too), one that saw 8 has both.
    #[test]
    fn the_suggestion_has_a_version_by_the_class_of_the_card() {
        assert_eq!(reco_version(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60)), "8");
        assert_eq!(reco_version(&hw("NVIDIA GeForce RTX 4060", 9.99, 1920, 1080, 60)), "8");
        assert_eq!(reco_version(&hw("NVIDIA GeForce RTX 4070", 12.0, 1920, 1080, 60)), "7");
        assert_eq!(reco_version(&hw("AMD Radeon RX 6750 XT", 10.0, 1920, 1080, 60)), "7");
        assert_eq!(reco_version(&hw("?", 0.0, 1920, 1080, 60)), "7");
        let small = hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60);
        let big = hw("NVIDIA GeForce RTX 4070", 12.0, 1920, 1080, 60);
        // Seen 7: the 8 GB card is offered 8, the 12 GB card is not offered anything.
        assert!(!reco_seen("7", &small) && reco_seen("7", &big));
        assert!(reco_seen("8", &small) && reco_seen("8", &big));
        assert!(!reco_seen("6", &big) && !reco_seen("", &big) && !reco_seen("", &small) && !reco_seen("x", &small));
    }

    /// 10 GB and more: the suggestion is what 1.9 gave (an RTX 4070 of 12 GB on a 1440p screen with
    /// Windows' HDR on), with no frame generation and the game's options as they were.
    #[test]
    fn a_card_of_10_gb_or_more_is_suggested_what_it_was() {
        let pick = |r: &[(&str, String)], k: &str| r.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        let mut card = hw("NVIDIA GeForce RTX 4070", 12.0, 2560, 1440, 165);
        card.hdr = Some(true);
        let r = recommendation(&card);
        let keys: Vec<&str> = r.iter().map(|x| x.0).collect();
        assert_eq!(keys, ["resolution", "upscaler", "frame_rate", "texture_detail", "console", "stream_budget", "texture_upgrades", "sharpening", "anisotropy", "dlss_version", "hdr"]);
        assert_eq!(r.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["2560x1440", "dlss quality", "default", "full", "series-x", "default", "20", "0.5", "on", "newest", "on"]);
        assert_eq!(pick(&r, "frame_generation"), None);
        let game = recommendation_game(&card);
        assert!(game.is_empty(), "{game:?}");
        // Windows' HDR as it is on the monitor, off or not known.
        card.hdr = Some(false);
        assert_eq!(pick(&recommendation(&card), "hdr").as_deref(), Some("off"));
        card.hdr = None;
        assert_eq!(pick(&recommendation(&card), "hdr"), None);
    }

    /// 2.0: no profile is native under 10 GB (the High one was, up to a 1080 screen); the others
    /// and the cards of 10 GB and more are as they were.
    #[test]
    fn no_profile_is_native_on_a_card_under_10_gb() {
        let get = |list: &[(&str, String)], k: &str| list.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        for card in [hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60), hw("AMD Radeon RX 7600", 8.0, 1920, 1080, 60), hw("AMD Radeon RX 7600", 8.0, 2560, 1440, 60), hw("AMD Radeon RX 7600", 8.0, 1280, 720, 60)] {
            for which in [Profile::Light, Profile::Balanced, Profile::High, Profile::Ps5Pro] {
                let upscaler = get(&profile(&card, which).0, "upscaler").unwrap();
                assert!(!upscaler.ends_with(" native"), "{} {which:?}: {upscaler}", card.gpu);
            }
        }
        // The High profile up to 1080 lines: Quality, in the card's own family.
        assert_eq!(get(&profile(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60), Profile::High).0, "upscaler").unwrap(), "dlss quality");
        assert_eq!(get(&profile(&hw("AMD Radeon RX 7600", 9.99, 1920, 1080, 60), Profile::High).0, "upscaler").unwrap(), "fsr quality");
        // The other profiles as they were.
        assert_eq!(get(&profile(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60), Profile::Balanced).0, "upscaler").unwrap(), "dlss quality");
        assert_eq!(get(&profile(&hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60), Profile::Light).0, "upscaler").unwrap(), "dlss performance");
        // 10 GB and more, or a card not known: native on a 1080 screen, as before.
        assert_eq!(get(&profile(&hw("NVIDIA GeForce RTX 4070", 12.0, 1920, 1080, 60), Profile::High).0, "upscaler").unwrap(), "dlss native");
        assert_eq!(get(&profile(&hw("AMD Radeon RX 6750 XT", 10.0, 1920, 1080, 60), Profile::High).0, "upscaler").unwrap(), "fsr native");
        assert_eq!(get(&profile(&hw("AMD Radeon RX 7600", 0.0, 1920, 1080, 60), Profile::High).0, "upscaler").unwrap(), "fsr native");
    }

    /// 2.0: the Graphics page warns of frame generation on a card under 10 GB only with it on and
    /// the upscaler above Performance, and offers Performance in the upscaler's own family.
    #[test]
    fn frame_generation_on_a_card_under_10_gb_is_offered_the_upscaler_at_performance() {
        let rtx = hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60);
        let amd = hw("AMD Radeon RX 7600", 9.9, 1920, 1080, 60);
        assert_eq!(spare_upscaler(&rtx, "dlss 2x", "dlss quality").as_deref(), Some("dlss performance"));
        assert_eq!(spare_upscaler(&rtx, "xess 2x", "dlss balanced").as_deref(), Some("dlss performance"));
        assert_eq!(spare_upscaler(&amd, "mvfg 2x", "fsr native").as_deref(), Some("fsr performance"));
        assert_eq!(spare_upscaler(&amd, "fsr 2x", "fsr ultra quality").as_deref(), Some("fsr performance"));
        // Frame generation off: nothing to say.
        assert_eq!(spare_upscaler(&rtx, "off", "dlss quality"), None);
        // Performance or lower already, or the game's own anti-aliasing: nothing to say.
        assert_eq!(spare_upscaler(&rtx, "dlss 2x", "dlss performance"), None);
        assert_eq!(spare_upscaler(&amd, "fsr 2x", "fsr ultra performance"), None);
        assert_eq!(spare_upscaler(&amd, "fsr 2x", "game taa"), None);
        // 10 GB and more, or a card not known: nothing to say.
        assert_eq!(spare_upscaler(&hw("NVIDIA GeForce RTX 3080", 10.0, 1920, 1080, 60), "dlss 2x", "dlss quality"), None);
        assert_eq!(spare_upscaler(&hw("NVIDIA GeForce RTX 4070", 12.0, 1920, 1080, 60), "dlss 2x", "dlss quality"), None);
        assert_eq!(spare_upscaler(&hw("?", 0.0, 1920, 1080, 60), "fsr 2x", "fsr quality"), None);
    }

    /// 2.0: frame generation on a card under 10 GB is always warned of: with a button above
    /// Performance, the warning alone at Performance or lower; nothing with it off, or on a card of
    /// 10 GB or more or not known.
    #[test]
    fn frame_generation_on_a_card_under_10_gb_is_always_warned_of() {
        let rtx = hw("NVIDIA GeForce RTX 4060", 8.0, 1920, 1080, 60);
        let amd = hw("AMD Radeon RX 7600", 9.9, 1920, 1080, 60);
        assert_eq!(fg_warning(&rtx, "dlss 2x", "dlss quality"), Some(FgWarning::Spare("dlss performance".to_owned())));
        assert_eq!(fg_warning(&amd, "mvfg 2x", "fsr native"), Some(FgWarning::Spare("fsr performance".to_owned())));
        assert_eq!(fg_warning(&rtx, "dlss 2x", "dlss performance"), Some(FgWarning::Plain));
        assert_eq!(fg_warning(&amd, "fsr 2x", "fsr ultra performance"), Some(FgWarning::Plain));
        assert_eq!(fg_warning(&amd, "fsr 2x", "game taa"), Some(FgWarning::Plain));
        assert_eq!(fg_warning(&rtx, "off", "dlss quality"), None);
        assert_eq!(fg_warning(&rtx, "off", "dlss performance"), None);
        assert_eq!(fg_warning(&hw("NVIDIA GeForce RTX 3080", 10.0, 1920, 1080, 60), "dlss 2x", "dlss quality"), None);
        assert_eq!(fg_warning(&hw("?", 0.0, 1920, 1080, 60), "fsr 2x", "fsr quality"), None);
    }

    #[test]
    fn numbers_as_n0() {
        assert_eq!(n0(31.6, Lang::En), "32");
        assert_eq!(n0(12288.0, Lang::En), "12,288");
        assert_eq!(n0(12288.0, Lang::Pt), "12.288");
    }
}
