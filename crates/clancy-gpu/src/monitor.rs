//! The monitor the game is shown on (`CLANCY_MONITOR`): by default the primary one, as
//! Windows gives a new window; with a PC of two monitors or more, another, by its device name
//! (`\\.\DISPLAY2`, as the launcher's picker passes it) or its number in Windows' list of
//! monitors (`2`). The title's window is made in its work area (`clancy_hle` `lifecycle`),
//! borderless and full screen follow the window there, and the size reported to the title
//! (`CLANCY_DISPLAY_SIZE=host`, [`crate::dxgi`]) is its own.

use std::sync::OnceLock;

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW,
};
use windows::core::{BOOL, PCWSTR};

/// One monitor: its device name, its place on the desktop and its work area (without the
/// taskbar), in the desktop's coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub device: String,
    pub area: RECT,
    pub work: RECT,
}

/// The monitor `CLANCY_MONITOR` names, or `None`: unset, `primary`, `0` or a monitor that
/// is not there (said once; the primary is used).
pub fn chosen() -> Option<&'static Monitor> {
    static CHOSEN: OnceLock<Option<Monitor>> = OnceLock::new();
    CHOSEN
        .get_or_init(|| {
            let asked = std::env::var("CLANCY_MONITOR").ok()?;
            let asked = asked.trim();
            if asked.is_empty() || asked.eq_ignore_ascii_case("primary") || asked == "0" {
                return None;
            }
            let all = monitors();
            let found = pick(&all, asked).cloned();
            match &found {
                Some(m) => tracing::info!(asked, device = %m.device, width = m.area.right - m.area.left, height = m.area.bottom - m.area.top, "monitor: the game is shown on it (CLANCY_MONITOR)"),
                None => tracing::warn!(asked, there = ?all.iter().map(|m| m.device.as_str()).collect::<Vec<_>>(), "monitor: CLANCY_MONITOR names no monitor here; the primary is used"),
            }
            found
        })
        .as_ref()
}

/// The monitor of `asked` among `all`: by device name (any case), else by its number
/// (1 the first of Windows' list).
fn pick<'a>(all: &'a [Monitor], asked: &str) -> Option<&'a Monitor> {
    all.iter().find(|m| m.device.eq_ignore_ascii_case(asked)).or_else(|| {
        let n: usize = asked.parse().ok()?;
        all.get(n.checked_sub(1)?)
    })
}

/// The chosen monitor's current mode in pixels (not scaled by the desktop's DPI setting).
pub fn chosen_mode() -> Option<(u32, u32)> {
    let m = chosen()?;
    let name: Vec<u16> = m.device.encode_utf16().chain(Some(0)).collect();
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: a terminated device name and a mode structure of the size it says.
    unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }
        .as_bool()
        .then_some((mode.dmPelsWidth, mode.dmPelsHeight))
        .filter(|&(w, h)| w >= 640 && h >= 360)
}

/// The refresh rate of the monitor named `device` (`\\.\DISPLAY1`) in its current mode, in
/// hertz; `None` where Windows does not say (0 and 1 mean the hardware's default).
pub fn refresh_hz(device: &str) -> Option<u32> {
    let name: Vec<u16> = device.encode_utf16().chain(Some(0)).collect();
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: a terminated device name and a mode structure of the size it says.
    unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }
        .as_bool()
        .then_some(mode.dmDisplayFrequency)
        .filter(|&hz| hz > 1)
}

/// Every monitor of the desktop, in Windows' order.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: a monitor Windows hands us, an extended structure of the size it says;
        // `out` is the vector `monitors` passes, alive through the enumeration.
        unsafe {
            if GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()).as_bool() {
                let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
                (*(out.0 as *mut Vec<Monitor>)).push(Monitor {
                    device: String::from_utf16_lossy(&info.szDevice[..len]),
                    area: info.monitorInfo.rcMonitor,
                    work: info.monitorInfo.rcWork,
                });
            }
        }
        BOOL(1)
    }
    let mut all: Vec<Monitor> = Vec::new();
    // SAFETY: the whole desktop, a callback that only reads what it is given, and our vector.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut all as isize)) };
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(device: &str, left: i32) -> Monitor {
        let area = RECT { left, top: 0, right: left + 1920, bottom: 1080 };
        Monitor { device: device.into(), area, work: area }
    }

    #[test]
    fn a_monitor_is_found_by_its_device_name_or_its_number() {
        let all = [m(r"\\.\DISPLAY1", 0), m(r"\\.\DISPLAY2", 1920)];
        assert_eq!(pick(&all, r"\\.\display2").map(|m| m.area.left), Some(1920));
        assert_eq!(pick(&all, "1").map(|m| m.area.left), Some(0));
        assert_eq!(pick(&all, "2").map(|m| m.area.left), Some(1920));
        assert_eq!(pick(&all, "3"), None);
        assert_eq!(pick(&all, "0"), None);
        assert_eq!(pick(&all, r"\\.\DISPLAY9"), None);
    }
}
