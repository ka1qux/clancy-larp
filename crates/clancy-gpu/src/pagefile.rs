//! How far the page files can still grow: Windows' commit headroom
//! (`crate::pipeline`'s `SystemCommit`) counts it (`CLANCY_COMMIT_GROWTH`,
//! on; `0`: today's commit limit only).
//!
//! The commit left against today's limit alone is not what a PC can commit
//! when its page file can grow: Windows grows it as the commit reaches the
//! limit, so the guards that go by the headroom (the drawn pipelines kept,
//! the world's load kept, the pipeline workers' brake, the low-RAM mode)
//! acted as if the PC were out of commit while it was not (a log:
//! 216 MB of headroom with 43 GB free on the drive). The growth counted is:
//! a file Windows manages up to three times the PC's memory but no more than
//! an eighth of its drive (Windows' own rule), a file of fixed size up to its
//! maximum; and either no further than its drive's free space less 1 GiB.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// How long one reading of the registry and the drives stands.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// The free space left on a page file's drive, whatever the file may grow to.
const DRIVE_LEFT: u64 = GIB;

/// Whether the page files' growth counts in the commit headroom
/// (`CLANCY_COMMIT_GROWTH`; `0`: not).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CLANCY_COMMIT_GROWTH").map_or(true, |v| v.trim() != "0");
        tracing::info!(on, "memory: the page files' growth counts in Windows' commit headroom (CLANCY_COMMIT_GROWTH)");
        on
    })
}

/// How far the page files can still grow, in bytes, for a PC of `phys` bytes
/// of memory whose commit limit is `limit` (memory and page files) now; 0
/// with [`on`] off. Read again at most every [`LOOK_EVERY`].
pub(crate) fn growth(phys: u64, limit: u64) -> u64 {
    if !on() {
        return 0;
    }
    static LAST: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, grow)) = *last
        && at.elapsed() < LOOK_EVERY
    {
        return grow;
    }
    let files = read_paging_files();
    let files = parse(files.iter().map(String::as_str));
    let grow = growth_of(&files, phys, limit, |letter| drive_space(letter).unwrap_or((0, 0)));
    *last = Some((Instant::now(), grow));
    grow
}

/// One page file as the registry names it: its drive letter (`None`: `?:`,
/// on the drive Windows picks) and its maximum in MiB (`None`: managed by
/// Windows).
#[derive(Debug, PartialEq, Eq)]
struct PageFile {
    drive: Option<char>,
    max_mib: Option<u64>,
}

/// Reads `PagingFiles` entries: `c:\pagefile.sys 32768 49152` (fixed, up to
/// 49152 MiB), `c:\pagefile.sys 4096` (fixed at 4096), `?:\pagefile.sys` and
/// `c:\pagefile.sys 0 0` (managed by Windows).
fn parse<'a>(entries: impl IntoIterator<Item = &'a str>) -> Vec<PageFile> {
    entries
        .into_iter()
        .filter_map(|e| {
            let mut parts = e.split_whitespace();
            let path = parts.next()?;
            let drive = path.chars().next().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_uppercase());
            let min = parts.next().and_then(|v| v.parse::<u64>().ok());
            let max = parts.next().and_then(|v| v.parse::<u64>().ok());
            let max_mib = match (min, max) {
                (Some(0), Some(0)) | (None, _) => None,
                (Some(min), None) => Some(min),
                (_, Some(max)) => Some(max),
            };
            Some(PageFile { drive, max_mib })
        })
        .collect()
}

/// [`growth`] for `files`, with `space` a drive's free bytes and size.
fn growth_of(files: &[PageFile], phys: u64, limit: u64, space: impl Fn(char) -> (u64, u64)) -> u64 {
    let now = limit.saturating_sub(phys);
    let system = || std::env::var("SystemDrive").ok().and_then(|d| d.chars().next()).map_or('C', |c| c.to_ascii_uppercase());
    let most: u64 = files
        .iter()
        .map(|f| match f.max_mib {
            Some(mib) => mib.saturating_mul(MIB),
            None => phys.saturating_mul(3).min(space(f.drive.unwrap_or_else(system)).1 / 8),
        })
        .fold(0, u64::saturating_add);
    let room = files
        .iter()
        .map(|f| space(f.drive.unwrap_or_else(system)).0)
        .max()
        .unwrap_or(0)
        .saturating_sub(DRIVE_LEFT);
    most.saturating_sub(now).min(room)
}

/// The `PagingFiles` value of the memory manager's key; empty if unread.
fn read_paging_files() -> Vec<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let key = wide(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management");
    let name = wide("PagingFiles");
    let mut buf = vec![0u16; 2048];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated names and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_MULTI_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return Vec::new();
    }
    buf.truncate(bytes as usize / 2);
    String::from_utf16_lossy(&buf).split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// The free bytes and the size of drive `letter`.
fn drive_space(letter: char) -> Option<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain(Some(0)).collect();
    let (mut free, mut size) = (0u64, 0u64);
    // SAFETY: a NUL-terminated root and live outputs.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut size, std::ptr::null_mut()) };
    (ok != 0).then_some((free, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_file_entries_name_their_drive_and_maximum() {
        let files = parse(["c:\\pagefile.sys 32768 49152", "?:\\pagefile.sys", "d:\\pagefile.sys 0 0", "e:\\pagefile.sys 4096"]);
        assert_eq!(
            files,
            [
                PageFile { drive: Some('C'), max_mib: Some(49152) },
                PageFile { drive: None, max_mib: None },
                PageFile { drive: Some('D'), max_mib: None },
                PageFile { drive: Some('E'), max_mib: Some(4096) },
            ]
        );
    }

    #[test]
    fn growth_is_up_to_the_maximum_within_the_free_space() {
        // 32 GiB of memory, a 16 GiB page file that may grow to 48 GiB.
        let files = [PageFile { drive: Some('C'), max_mib: Some(48 * 1024) }];
        let limit = 48 * GIB;
        assert_eq!(growth_of(&files, 32 * GIB, limit, |_| (500 * GIB, 2000 * GIB)), 32 * GIB);
        // Less room on the drive (1 GiB is left free).
        assert_eq!(growth_of(&files, 32 * GIB, limit, |_| (11 * GIB, 2000 * GIB)), 10 * GIB);
        // Managed by Windows: up to three times the memory...
        let managed = [PageFile { drive: Some('C'), max_mib: None }];
        assert_eq!(growth_of(&managed, 32 * GIB, limit, |_| (500 * GIB, 2000 * GIB)), 80 * GIB);
        // ... but no more than an eighth of its drive: 32 GiB of a 256 GiB one.
        assert_eq!(growth_of(&managed, 32 * GIB, limit, |_| (200 * GIB, 256 * GIB)), 16 * GIB);
        // At its maximum, no page file, or a drive with under 1 GiB free: nothing.
        let full = [PageFile { drive: Some('C'), max_mib: Some(16 * 1024) }];
        assert_eq!(growth_of(&full, 32 * GIB, limit, |_| (500 * GIB, 2000 * GIB)), 0);
        assert_eq!(growth_of(&[], 32 * GIB, limit, |_| (500 * GIB, 2000 * GIB)), 0);
        assert_eq!(growth_of(&managed, 32 * GIB, limit, |_| (GIB / 2, 2000 * GIB)), 0);
    }
}
