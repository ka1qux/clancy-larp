//! The page file set with one click, where PLAY is refused for too little virtual memory (RAM and
//! page files under 40 GB): a fixed size on the system drive (or another fixed drive with room),
//! written to the registry by the launcher itself run as Administrator (`--set-pagefile`), never by a
//! script. The other drives' page files are kept; Windows takes the change at the next restart, which
//! the launcher says and never does.
//!
//! Where it is written: `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management`,
//! `PagingFiles` (REG_MULTI_SZ, one `X:\pagefile.sys <initial MB> <maximum MB>` a drive), the value
//! Windows' own Virtual Memory dialog writes. A drive Windows managed for the whole PC (`?:\pagefile.sys`)
//! becomes this fixed size, as "Custom size" in that dialog does.

/// The registry key of the page files.
pub const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";

/// Free space kept on the drive beyond the page file's maximum (GB).
const ROOM_GB: f64 = 10.0;
/// The sizes taken (MB): never under 1 GB nor over 256 GB.
const LEAST_MB: u64 = 1024;
const MOST_MB: u64 = 256 * 1024;

/// A page file to set: its drive (`C:`), its initial and its maximum size (MB).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub drive: String,
    pub min_mb: u64,
    pub max_mb: u64,
}

impl Plan {
    /// The launcher's own arguments to write it as Administrator.
    pub fn args(&self) -> String {
        format!("--set-pagefile {} {} {}", self.drive, self.min_mb, self.max_mb)
    }

    /// Its line of `PagingFiles`.
    pub fn entry(&self) -> String {
        format!("{}\\pagefile.sys {} {}", self.drive, self.min_mb, self.max_mb)
    }
}

/// The page file for a PC with `ram_gb` of RAM ([`crate::system::page_file_mb`]: what makes 40 GB,
/// 8 GB more at most), on the system drive where it has room for its maximum and 10 GB more, else on
/// the fixed drive with the most room that has it; `None` where none has.
pub fn plan(ram_gb: f64, system_drive: &str, drives: &[(String, f64)]) -> Option<Plan> {
    let (min_mb, max_mb) = crate::system::page_file_mb(ram_gb);
    let need = max_mb as f64 / 1024.0 + ROOM_GB;
    let fits = |(_, free): &&(String, f64)| *free >= need;
    let drive = drives
        .iter()
        .filter(fits)
        .find(|(d, _)| d.eq_ignore_ascii_case(system_drive))
        .or_else(|| drives.iter().filter(fits).max_by(|a, b| a.1.total_cmp(&b.1)))?;
    Some(Plan { drive: drive.0.to_ascii_uppercase(), min_mb, max_mb })
}

/// The free space a page file of `plan` needs on its drive (GB).
pub fn room_needed(ram_gb: f64) -> f64 {
    crate::system::page_file_mb(ram_gb).1 as f64 / 1024.0 + ROOM_GB
}

/// `PagingFiles` with `plan`: the other drives' lines kept, this drive's and Windows' whole-PC one
/// (`?:\…`) replaced by its line.
pub fn new_entries(existing: &[String], plan: &Plan) -> Vec<String> {
    let mut out: Vec<String> = existing
        .iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .filter(|e| !e.starts_with('?') && !e.get(..2).is_some_and(|d| d.eq_ignore_ascii_case(&plan.drive)))
        .collect();
    out.push(plan.entry());
    out
}

/// A plan from `--set-pagefile <X:> <initial MB> <maximum MB>`, checked: a drive letter, sizes of 1 to
/// 256 GB, the initial no larger than the maximum. Anything else is not taken.
pub fn parse_args(args: &[String]) -> Option<Plan> {
    let at = args.iter().position(|a| a == "--set-pagefile")?;
    let (drive, min, max) = (args.get(at + 1)?, args.get(at + 2)?, args.get(at + 3)?);
    let d = drive.as_bytes();
    if d.len() != 2 || !d[0].is_ascii_alphabetic() || d[1] != b':' {
        return None;
    }
    let (min_mb, max_mb) = (min.parse::<u64>().ok()?, max.parse::<u64>().ok()?);
    ((LEAST_MB..=MOST_MB).contains(&min_mb) && (LEAST_MB..=MOST_MB).contains(&max_mb) && min_mb <= max_mb).then(|| Plan { drive: drive.to_ascii_uppercase(), min_mb, max_mb })
}

/// The fixed drives and their free space (GB).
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
            if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
                return None;
            }
            crate::system::free_and_total(&drive).map(|(free, _)| (drive, free))
        })
        .collect()
}

/// `plan` written to `PagingFiles` (the launcher run as Administrator): `Ok`, or Windows' error code.
pub fn apply(plan: &Plan) -> Result<(), u32> {
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_MULTI_SZ, RegCloseKey, RegOpenKeyExW, RegSetValueExW};
    // Not read: nothing written (written from nothing, the other drives' page files would be lost).
    const ERROR_INVALID_DATA: u32 = 13;
    let existing = crate::system::reg_multi(KEY, "PagingFiles").ok_or(ERROR_INVALID_DATA)?;
    let entries = new_entries(&existing, plan);
    // REG_MULTI_SZ: each line ending in a NUL, and one more at the end.
    let mut data: Vec<u16> = Vec::new();
    for e in &entries {
        data.extend(e.encode_utf16());
        data.push(0);
    }
    data.push(0);
    let key: Vec<u16> = KEY.encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = "PagingFiles".encode_utf16().chain(Some(0)).collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: terminated strings; the key opened is closed below.
    let opened = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut hkey) };
    if opened != 0 {
        return Err(opened);
    }
    // SAFETY: the key open for setting; the data's length in bytes.
    let set = unsafe { RegSetValueExW(hkey, name.as_ptr(), 0, REG_MULTI_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) };
    // SAFETY: the key opened above.
    unsafe { RegCloseKey(hkey) };
    if set == 0 { Ok(()) } else { Err(set) }
}

/// `--set-pagefile`: the plan of the arguments applied; 0 when written, 2 for arguments not taken,
/// else Windows' error code (5: not run as Administrator).
pub fn run(args: &[String]) -> i32 {
    match parse_args(args) {
        Some(plan) => match apply(&plan) {
            Ok(()) => 0,
            Err(code) => code as i32,
        },
        None => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drives(list: &[(&str, f64)]) -> Vec<(String, f64)> {
        list.iter().map(|(d, f)| ((*d).to_owned(), *f)).collect()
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
    fn the_other_drives_page_files_are_kept() {
        let p = Plan { drive: "C:".into(), min_mb: 24576, max_mb: 32768 };
        let existing = ["?:\\pagefile.sys".to_owned()];
        assert_eq!(new_entries(&existing, &p), ["C:\\pagefile.sys 24576 32768"]);
        let existing = ["c:\\pagefile.sys 2048 4096".to_owned(), "D:\\pagefile.sys 0 0".to_owned(), String::new()];
        assert_eq!(new_entries(&existing, &p), ["D:\\pagefile.sys 0 0", "C:\\pagefile.sys 24576 32768"]);
        assert_eq!(p.args(), "--set-pagefile C: 24576 32768");
    }

    #[test]
    fn only_checked_arguments_are_taken() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse_args(&a(&["--set-pagefile", "c:", "24576", "32768"])), Some(Plan { drive: "C:".into(), min_mb: 24576, max_mb: 32768 }));
        for bad in [
            &["--set-pagefile", "C", "24576", "32768"][..],
            &["--set-pagefile", "C:\\", "24576", "32768"],
            &["--set-pagefile", "1:", "24576", "32768"],
            &["--set-pagefile", "C:", "512", "32768"],
            &["--set-pagefile", "C:", "32768", "24576"],
            &["--set-pagefile", "C:", "24576", "999999"],
            &["--set-pagefile", "C:", "x", "32768"],
            &["--set-pagefile", "C:", "24576"],
        ] {
            assert_eq!(parse_args(&a(bad)), None, "{bad:?}");
        }
        assert_eq!(run(&a(&["--set-pagefile", "C:"])), 2);
    }
}
