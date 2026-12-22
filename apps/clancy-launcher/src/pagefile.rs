//! The page file set with one click, where PLAY is refused for too little virtual memory (RAM and
//! page files under 40 GB): a fixed size on the system drive (or another fixed, internal drive with
//! room). The value is made here, in the launcher's own process, from what the registry has now; it is
//! written by Windows' own `reg.exe` (by its full path in System32, started there) run as
//! Administrator, never by the launcher itself nor a script; and read back to be sure. The other
//! drives' page files are kept; where the page file goes to another drive, the system drive keeps one
//! of 1 to 2 GB (for Windows' memory dumps). Windows takes the change at the next restart, which the
//! launcher says (until it happens) and never does.
//!
//! Where it is written: `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management`,
//! `PagingFiles` (REG_MULTI_SZ, one `X:\pagefile.sys <initial MB> <maximum MB>` a drive), the value
//! Windows' own Virtual Memory dialog writes. A drive Windows managed for the whole PC (`?:\pagefile.sys`)
//! becomes this fixed size, as "Custom size" in that dialog does.

use std::path::{Path, PathBuf};

/// The registry key of the page files (under HKLM).
pub const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";

/// Free space kept on the drive beyond the page file's maximum (GB).
const ROOM_GB: f64 = 10.0;
/// The system drive's page file where the new one goes elsewhere (MB): for Windows' memory dumps.
const SYSTEM_MIN_MB: u64 = 1024;
const SYSTEM_MAX_MB: u64 = 2048;
/// `reg.exe`'s separator between the lines: a character no path has.
const SEPARATOR: char = '|';
/// The file (in the launcher's folder) that says a page file was set and Windows not restarted since.
const RESTART_FILE: &str = "pagefile-restart.txt";

/// A page file to set: its drive (`C:`), its initial and its maximum size (MB).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub drive: String,
    pub min_mb: u64,
    pub max_mb: u64,
}

impl Plan {
    /// Its line of `PagingFiles`.
    pub fn entry(&self) -> String {
        format!("{}\\pagefile.sys {} {}", self.drive, self.min_mb, self.max_mb)
    }
}

/// The page file for a PC with `ram_gb` of RAM ([`crate::system::page_file_mb`]: what makes 40 GB,
/// 8 GB more at most), on the system drive where it has room for its maximum and 10 GB more, else on
/// the drive with the most room that has it; `None` where none has. `drives` are the fixed, internal
/// drives only ([`fixed_drives`]).
pub fn plan(ram_gb: f64, system_drive: &str, drives: &[(String, f64)]) -> Option<Plan> {
    let (min_mb, max_mb) = crate::system::page_file_mb(ram_gb);
    let need = room_needed(ram_gb);
    let fits = |(_, free): &&(String, f64)| *free >= need;
    let drive = drives
        .iter()
        .filter(fits)
        .find(|(d, _)| d.eq_ignore_ascii_case(system_drive))
        .or_else(|| drives.iter().filter(fits).max_by(|a, b| a.1.total_cmp(&b.1)))?;
    Some(Plan { drive: drive.0.to_ascii_uppercase(), min_mb, max_mb })
}

/// The free space a page file for `ram_gb` of RAM needs on its drive (GB).
pub fn room_needed(ram_gb: f64) -> f64 {
    crate::system::page_file_mb(ram_gb).1 as f64 / 1024.0 + ROOM_GB
}

/// Whether `plan`'s drive still has the room it needs, looked at again just before writing.
pub fn still_fits(plan: &Plan, ram_gb: f64, drives: &[(String, f64)]) -> bool {
    drives.iter().any(|(d, free)| d.eq_ignore_ascii_case(&plan.drive) && *free >= room_needed(ram_gb))
}

/// A line's drive (`C:`), upper case.
fn drive_of(entry: &str) -> String {
    entry.chars().take(2).collect::<String>().to_ascii_uppercase()
}

/// A line that gives its drive a page file of 1 GB at least: Windows' own size (no sizes, or `0 0`), or
/// an initial size of 1 GB or more.
fn big_enough(entry: &str) -> bool {
    let p: Vec<&str> = entry.split_whitespace().collect();
    let (min, max) = (p.get(1).and_then(|v| v.parse::<u64>().ok()), p.get(2).and_then(|v| v.parse::<u64>().ok()));
    p.len() < 3 || (min == Some(0) && max == Some(0)) || min.is_some_and(|m| m >= SYSTEM_MIN_MB)
}

/// `PagingFiles` with `plan`: the other drives' lines kept, this drive's and Windows' whole-PC one
/// (`?:\…`) replaced by its line. Where `plan` is not on the system drive, the system drive keeps its
/// line if it gives 1 GB at least, else gets one of 1 to 2 GB.
pub fn new_entries(existing: &[String], plan: &Plan, system_drive: &str) -> Vec<String> {
    let system = system_drive.to_ascii_uppercase();
    let mut out: Vec<String> = existing
        .iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty() && !e.starts_with('?') && drive_of(e) != plan.drive)
        .collect();
    if plan.drive != system && !out.iter().any(|e| drive_of(e) == system && big_enough(e)) {
        out.retain(|e| drive_of(e) != system);
        out.push(format!("{system}\\pagefile.sys {SYSTEM_MIN_MB} {SYSTEM_MAX_MB}"));
    }
    out.push(plan.entry());
    out
}

/// Whether the system drive gets (or keeps) a small page file: the new one is on another drive.
pub fn keeps_system(plan: &Plan, system_drive: &str) -> bool {
    !plan.drive.eq_ignore_ascii_case(system_drive)
}

/// One argument for `reg.exe`'s command line (Windows' rules): in quotes, the backslashes before the
/// closing quote doubled. `None` for one with a quote or a control character.
fn quoted(arg: &str) -> Option<String> {
    if arg.chars().any(|c| c == '"' || c.is_control()) {
        return None;
    }
    let tail = arg.len() - arg.trim_end_matches('\\').len();
    Some(format!("\"{arg}{}\"", "\\".repeat(tail)))
}

/// `reg.exe`'s arguments that write `entries` as `PagingFiles` (`|` between them: no path has one).
/// `None` where a line cannot be written so (a `|`, a quote, a control character, an empty line).
pub fn reg_args(entries: &[String]) -> Option<String> {
    if entries.is_empty() || entries.iter().any(|e| e.trim().is_empty() || e.contains(SEPARATOR)) {
        return None;
    }
    let data = quoted(&entries.join(&SEPARATOR.to_string()))?;
    let key = quoted(&format!(r"HKLM\{KEY}"))?;
    Some(format!("add {key} /v PagingFiles /t REG_MULTI_SZ /s {SEPARATOR} /d {data} /f"))
}

/// The drive Windows is on (`C:`), from Windows (its System32 folder), not from the environment.
pub fn system_drive() -> String {
    reg_exe().map(|p| p.display().to_string().chars().take(2).collect::<String>().to_ascii_uppercase()).unwrap_or_else(|| "C:".to_owned())
}

/// Windows' `reg.exe`, by its full path (`System32`, from Windows, not from the environment).
pub fn reg_exe() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    // SAFETY: the buffer and its length.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])).join("reg.exe"))
}

/// What a drive's bus allows: not a removable medium, and not on USB, FireWire, an SD or MMC card, a
/// virtual disk, nor a disk over the network (iSCSI, Fibre Channel, NVMe over Fabrics).
pub fn internal_bus(removable: bool, bus: u32) -> bool {
    // STORAGE_BUS_TYPE: 1394, Fibre, USB, iSCSI, SD, MMC, Virtual, FileBackedVirtual, NVMeoF.
    const OUTSIDE: [u32; 9] = [0x4, 0x6, 0x7, 0x9, 0xC, 0xD, 0xE, 0xF, 0x14];
    !removable && !OUTSIDE.contains(&bus)
}

/// Whether `drive` (`C:`) is on an internal disk: asked of the disk (its bus); `false` where it cannot
/// be told.
fn internal(drive: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    // STORAGE_PROPERTY_QUERY: StorageDeviceProperty, PropertyStandardQuery.
    let query = [0u32; 3];
    let mut out = [0u8; 1024];
    let path: Vec<u16> = format!(r"\\.\{drive}").encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated path; no access asked (a query only); the handle is closed below.
    let h = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut got = 0u32;
    // SAFETY: the query and the buffer with their sizes; the handle opened above.
    let ok = unsafe { DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, query.as_ptr().cast(), 12, out.as_mut_ptr().cast(), out.len() as u32, &mut got, std::ptr::null_mut()) };
    // SAFETY: the handle opened above.
    unsafe { CloseHandle(h) };
    // STORAGE_DEVICE_DESCRIPTOR: RemovableMedia at 10, BusType at 28.
    ok != 0 && got >= 32 && internal_bus(out[10] != 0, u32::from_le_bytes([out[28], out[29], out[30], out[31]]))
}

/// The fixed drives on internal disks (no USB disk, no card) and their free space (GB).
pub fn fixed_drives() -> Vec<(String, f64)> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: a plain query.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let drive = format!("{}:", char::from(b'A' + i));
            let root: Vec<u16> = format!("{drive}\\").encode_utf16().chain(Some(0)).collect();
            // SAFETY: a terminated root path.
            if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED || !internal(&drive) {
                return None;
            }
            crate::system::free_and_total(&drive).map(|(free, _)| (drive, free))
        })
        .collect()
}

/// How a run of `reg.exe` as Administrator ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Written, and read back as written.
    Set,
    /// Windows' Administrator question declined (or not shown): nothing changed.
    Declined,
    /// Not written (`reg.exe`'s exit code, 13 where its command line could not be made).
    Failed(u32),
    /// `reg.exe` ended well but the value does not read back as written: it may be written or not.
    Unconfirmed,
}

/// `entries` written by `reg.exe` run as Administrator (Windows asks first), then read back. Waits
/// for it: to be run on a thread.
pub fn write(entries: &[String]) -> Outcome {
    const ERROR_INVALID_DATA: u32 = 13;
    let (Some(exe), Some(args)) = (reg_exe(), reg_args(entries)) else { return Outcome::Failed(ERROR_INVALID_DATA) };
    match crate::paths::run_elevated(&exe, &args) {
        None => Outcome::Declined,
        Some(0) => match crate::system::reg_multi(KEY, "PagingFiles") {
            Some(now) if now.iter().map(|e| e.trim()).eq(entries.iter().map(|e| e.trim())) => Outcome::Set,
            _ => Outcome::Unconfirmed,
        },
        Some(code) => Outcome::Failed(code),
    }
}

/// When Windows last started (seconds since 1970), from the clock and the time since.
fn boot_time() -> u64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // SAFETY: a plain query.
    now.saturating_sub(unsafe { GetTickCount64() } / 1000)
}

/// Kept in the launcher's folder once the page file is set: Windows not restarted since.
pub fn mark_restart(dir: &Path) {
    let _ = std::fs::write(dir.join(RESTART_FILE), boot_time().to_string());
}

/// Whether a page file was set and Windows not restarted since (said at PLAY: it takes effect then).
/// After a restart the file is removed.
pub fn restart_pending(dir: &Path) -> bool {
    let file = dir.join(RESTART_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else { return false };
    let same = text.trim().parse::<u64>().is_ok_and(|at| same_boot(at, boot_time()));
    if !same {
        let _ = std::fs::remove_file(&file);
    }
    same
}

/// Two boot times the same start of Windows (the clock may have moved a little between).
fn same_boot(a: u64, b: u64) -> bool {
    a.abs_diff(b) < 300
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drives(list: &[(&str, f64)]) -> Vec<(String, f64)> {
        list.iter().map(|(d, f)| ((*d).to_owned(), *f)).collect()
    }

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_size_makes_forty_gigabytes_with_the_ram() {
        // 16 GB of RAM: 24 GB initial, 32 GB at most.
        let p = plan(16.0, "C:", &drives(&[("C:", 200.0)])).unwrap();
        assert_eq!((p.drive.as_str(), p.min_mb, p.max_mb), ("C:", 24 * 1024, 32 * 1024));
        // 32 GB: 8 GB; 38 GB: the least, 4 GB.
        assert_eq!(plan(32.0, "C:", &drives(&[("C:", 200.0)])).unwrap().min_mb, 8 * 1024);
        assert_eq!(plan(38.0, "C:", &drives(&[("C:", 200.0)])).unwrap().min_mb, 4 * 1024);
        assert_eq!(room_needed(16.0), 42.0);
    }

    #[test]
    fn the_system_drive_first_else_the_one_with_most_room() {
        // The system drive has room: it.
        assert_eq!(plan(16.0, "C:", &drives(&[("D:", 900.0), ("C:", 50.0)])).unwrap().drive, "C:");
        // It has not (32 GB at most + 10 GB): the one with the most room that has.
        assert_eq!(plan(16.0, "c:", &drives(&[("C:", 30.0), ("D:", 60.0), ("E:", 500.0)])).unwrap().drive, "E:");
        // None has.
        assert_eq!(plan(16.0, "C:", &drives(&[("C:", 30.0), ("D:", 41.9)])), None);
    }

    #[test]
    fn the_room_is_looked_at_again_before_writing() {
        let p = Plan { drive: "D:".into(), min_mb: 24576, max_mb: 32768 };
        assert!(still_fits(&p, 16.0, &drives(&[("C:", 5.0), ("d:", 42.0)])));
        assert!(!still_fits(&p, 16.0, &drives(&[("C:", 500.0), ("D:", 41.0)])), "filled meanwhile");
        assert!(!still_fits(&p, 16.0, &drives(&[("C:", 500.0)])), "gone meanwhile");
    }

    #[test]
    fn only_internal_disks_are_offered() {
        // NVMe (0x11), SATA (0xB), SAS (0xA), RAID (0x8), ATA (0x3): yes. USB, SD, MMC, 1394, virtual
        // disks, iSCSI, Fibre Channel, NVMe over Fabrics or a removable medium: no.
        for bus in [0x11, 0xB, 0xA, 0x8, 0x3] {
            assert!(internal_bus(false, bus), "{bus:#x}");
        }
        for bus in [0x7, 0xC, 0xD, 0x4, 0xE, 0xF, 0x9, 0x6, 0x14] {
            assert!(!internal_bus(false, bus), "{bus:#x}");
        }
        assert!(!internal_bus(true, 0xB));
    }

    #[test]
    fn the_other_drives_page_files_are_kept() {
        let p = Plan { drive: "C:".into(), min_mb: 24576, max_mb: 32768 };
        assert_eq!(new_entries(&lines(&["?:\\pagefile.sys"]), &p, "C:"), ["C:\\pagefile.sys 24576 32768"]);
        let existing = lines(&["c:\\pagefile.sys 2048 4096", "D:\\pagefile.sys 0 0", ""]);
        assert_eq!(new_entries(&existing, &p, "C:"), ["D:\\pagefile.sys 0 0", "C:\\pagefile.sys 24576 32768"]);
        assert!(!keeps_system(&p, "c:"));
    }

    #[test]
    fn the_system_drive_keeps_a_page_file_when_the_new_one_goes_elsewhere() {
        let p = Plan { drive: "E:".into(), min_mb: 24576, max_mb: 32768 };
        assert!(keeps_system(&p, "C:"));
        // Windows managed the whole PC: C: gets 1 to 2 GB.
        assert_eq!(new_entries(&lines(&["?:\\pagefile.sys"]), &p, "C:"), ["C:\\pagefile.sys 1024 2048", "E:\\pagefile.sys 24576 32768"]);
        // No page file at all: the same.
        assert_eq!(new_entries(&[], &p, "C:"), ["C:\\pagefile.sys 1024 2048", "E:\\pagefile.sys 24576 32768"]);
        // C: managed by Windows, or 1 GB or more: kept as it is.
        for kept in ["C:\\pagefile.sys 0 0", "C:\\pagefile.sys", "c:\\pagefile.sys 4096 8192"] {
            assert_eq!(new_entries(&lines(&[kept, "E:\\pagefile.sys 16 16"]), &p, "C:"), [kept, "E:\\pagefile.sys 24576 32768"], "{kept}");
        }
        // C: too small to hold a memory dump: 1 to 2 GB.
        assert_eq!(new_entries(&lines(&["C:\\pagefile.sys 16 512", "D:\\pagefile.sys 0 0"]), &p, "C:"), ["D:\\pagefile.sys 0 0", "C:\\pagefile.sys 1024 2048", "E:\\pagefile.sys 24576 32768"]);
    }

    #[test]
    fn regs_command_line_writes_each_line_as_it_is() {
        let key = r#""HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management""#;
        assert_eq!(
            reg_args(&lines(&["C:\\pagefile.sys 1024 2048", "E:\\pagefile.sys 24576 32768"])).unwrap(),
            format!(r#"add {key} /v PagingFiles /t REG_MULTI_SZ /s | /d "C:\pagefile.sys 1024 2048|E:\pagefile.sys 24576 32768" /f"#)
        );
        // A folder with spaces, a `\0` that is not a separator here, several drives.
        assert_eq!(
            reg_args(&lines(&["D:\\dir with space\\pagefile.sys 0 0", "E:\\x\\0y\\pagefile.sys", "F:\\pagefile.sys 4096 4096"])).unwrap(),
            format!(r#"add {key} /v PagingFiles /t REG_MULTI_SZ /s | /d "D:\dir with space\pagefile.sys 0 0|E:\x\0y\pagefile.sys|F:\pagefile.sys 4096 4096" /f"#)
        );
        // Backslashes before the closing quote doubled, so the quote stays one.
        assert_eq!(quoted(r"D:\dir\").unwrap(), r#""D:\dir\\""#);
        assert!(reg_args(&lines(&[r"D:\dir\"])).unwrap().ends_with(r#"/d "D:\dir\\" /f"#));
        // What cannot be written so: nothing.
        for bad in [&["C:\\a|b.sys"][..], &["C:\\a\"b.sys"], &["C:\\a\nb.sys"], &[""], &[]] {
            assert_eq!(reg_args(&lines(bad)), None, "{bad:?}");
        }
    }

    /// This PC's drives as offered (by hand: `cargo test -- --ignored drives_here`).
    #[test]
    #[ignore]
    fn drives_here() {
        let d = fixed_drives();
        println!("system {} drives {d:?} reg {:?}", system_drive(), reg_exe());
        assert!(d.iter().any(|(x, _)| *x == system_drive()));
    }

    #[test]
    fn a_restart_is_said_until_windows_starts_again() {
        assert!(same_boot(1_000_000, 1_000_120));
        assert!(!same_boot(1_000_000, 1_090_000));
        let dir = std::env::temp_dir().join(format!("clancy-pagefile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!restart_pending(&dir));
        mark_restart(&dir);
        assert!(restart_pending(&dir));
        // Set before an earlier start of Windows: not said, and the file gone.
        std::fs::write(dir.join(RESTART_FILE), "1000").unwrap();
        assert!(!restart_pending(&dir));
        assert!(!dir.join(RESTART_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
