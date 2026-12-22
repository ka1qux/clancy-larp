//! `clancy save-import <file or folder> [--data <dir>] [--backups <dir>] [--dry-run]`: a story
//! save from a PlayStation 5 save tool (its zip or folder, the decrypted `JSAV`) or from the Xbox
//! (an `ASAV` data blob, or a folder of containers) installed as a new story slot of the title's
//! saves, for the launcher. Nothing is overwritten: the save goes to the first free slot
//! (`SARC0000` to `SARC0014`; 15 is the autosave's), after the title's saves are copied to
//! `backups\import-<stamp>`, which nothing removes.
//!
//! The source is only read. An archive is read in memory, never extracted: its entries' names
//! choose nothing on disk, and links, encrypted entries and names that leave the archive are
//! passed over (each said in a `skipped` line). A folder is walked without following links.
//!
//! Output, UTF-8, one record a line, fields apart by tabs: `dry_run 1` first with
//! `--dry-run`; `found <entry> <kind> <name> <completion>` for each save taken (kind
//! `ps5_decrypted`, `ps5_plain`, `xbox_plain`, `xbox_encrypted`); `skipped <entry> <why>`;
//! `backup <folder>` (`-` with no saves to keep); `note autosave <text>` when the autosave's
//! slot holds a save (the game's next autosave writes over it); `slot <container> <folder>` for
//! each save installed (with `--dry-run`, where it would go); `done <count>` last. A failure
//! prints `error <code> <reason>` and exits with 1, no slot left written ([`codes`]): a slot
//! installed before a later one failed is removed again.

use std::path::{Path, PathBuf};

use clancy_formats::gamesave::{self, Details, Kind, Placement};
use clancy_hle::modules::xgamesave::outside;

/// The error codes, fixed for the launcher.
pub mod codes {
    /// The path given is not there.
    pub const NOT_FOUND: &str = "not_found";
    /// A file or folder of the source could not be read.
    pub const READ: &str = "read";
    /// The archive is not a zip this reads (or is past its limits).
    pub const ZIP: &str = "zip";
    /// No story save in the source.
    pub const NO_SAVE: &str = "no_save";
    /// Only encrypted saves this cannot open (the PlayStation 5's, or sealed ones).
    pub const ENCRYPTED: &str = "encrypted";
    /// A story save whose own checks fail (damaged, or not this game's).
    pub const BAD_SAVE: &str = "bad_save";
    /// Fewer free story slots than saves to install.
    pub const NO_FREE_SLOT: &str = "no_free_slot";
    /// The data folder cannot be found (`CLANCY_DATA_DIR`, `clancy.toml`).
    pub const CONFIG: &str = "config";
    /// The saves could not be backed up: nothing was installed.
    pub const BACKUP: &str = "backup";
    /// A slot could not be written.
    pub const WRITE: &str = "write";
}

/// A failure: its code and why, in English.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub reason: String,
}

fn fail(code: &'static str, reason: impl Into<String>) -> Failure {
    Failure { code, reason: reason.into() }
}

/// The story slots a save may be installed in; 15 is the autosave's.
const SLOTS: std::ops::RangeInclusive<u32> = 0..=14;
/// The most bytes read of one file or archive entry.
const MAX_FILE: u64 = (gamesave::MAX_JSAV as u64) + (1 << 20);
/// The most bytes of an archive.
const MAX_ARCHIVE: u64 = 512 << 20;
/// The most files looked at in a folder or an archive.
const MAX_FILES: usize = 4096;
/// How deep a folder is walked.
const MAX_DEPTH: usize = 8;
/// Where in a file an `ASAV` header is looked for when the file is not a save itself (a
/// PlayStation 5 save tool's files keep the original header near their start).
const HEADER_WITHIN: usize = 0x100;
/// The blobs of a story container, by name, as the title writes them.
const DATA_BLOB: &str = "Save Game Data";
const HEADER_BLOB: &str = "Save Game Header";

/// A file of the source: its name there (`/` between folders) and bytes.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub bytes: Vec<u8>,
}

impl Entry {
    fn folder(&self) -> &str {
        self.name.rsplit_once('/').map_or("", |(d, _)| d)
    }
}

/// What a source holds: its files that may matter (saves, and files with a save's header near
/// their start) and what was passed over.
#[derive(Debug, Default)]
pub struct Source {
    pub entries: Vec<Entry>,
    pub skipped: Vec<(String, &'static str)>,
}

/// The first bytes that make a file worth reading whole, or a header source.
fn wanted(prefix: &[u8]) -> bool {
    matches!(prefix.get(..4), Some(b"JSAV" | b"ASAV" | b"SLAY"))
        || memchr::memmem::find(&prefix[..prefix.len().min(HEADER_WITHIN + 4)], b"ASAV").is_some()
}

/// The files of `path`: an archive (by its first bytes), a folder, or one file.
pub fn read_source(path: &Path) -> Result<Source, Failure> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => fail(codes::NOT_FOUND, format!("{}: not found", path.display())),
        _ => fail(codes::READ, format!("{}: {e}", path.display())),
    })?;
    if meta.is_dir() {
        return read_folder(path);
    }
    let mut head = [0u8; 4];
    let n = std::io::Read::read(&mut std::fs::File::open(path).map_err(|e| fail(codes::READ, format!("{}: {e}", path.display())))?, &mut head)
        .map_err(|e| fail(codes::READ, format!("{}: {e}", path.display())))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if head[..n] == *b"PK\x03\x04" || head[..n] == *b"PK\x05\x06" {
        if meta.len() > MAX_ARCHIVE {
            return Err(fail(codes::ZIP, format!("{name}: larger than {} MiB", MAX_ARCHIVE >> 20)));
        }
        let bytes = std::fs::read(path).map_err(|e| fail(codes::READ, format!("{}: {e}", path.display())))?;
        return zip_entries(&bytes).map_err(|why| fail(codes::ZIP, format!("{name}: {why}")));
    }
    if meta.len() > MAX_FILE {
        return Err(fail(codes::NO_SAVE, format!("{name}: larger than a save")));
    }
    let bytes = std::fs::read(path).map_err(|e| fail(codes::READ, format!("{}: {e}", path.display())))?;
    let mut source = Source::default();
    if wanted(&bytes) {
        source.entries.push(Entry { name, bytes });
    }
    Ok(source)
}

/// The files of a folder worth reading, its links not followed.
fn read_folder(root: &Path) -> Result<Source, Failure> {
    let mut source = Source::default();
    let mut seen = 0usize;
    let mut kept = 0u64;
    let walk = walkdir::WalkDir::new(root).follow_links(false).max_depth(MAX_DEPTH).sort_by_file_name();
    for entry in walk {
        let entry = entry.map_err(|e| fail(codes::READ, e.to_string()))?;
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        let name = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        if entry.path_is_symlink() || is_reparse_point(entry.path()) {
            source.skipped.push((name, "link"));
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        seen += 1;
        if seen > MAX_FILES {
            return Err(fail(codes::READ, format!("more than {MAX_FILES} files in {}", root.display())));
        }
        let len = entry.metadata().map_err(|e| fail(codes::READ, format!("{name}: {e}")))?.len();
        if len > MAX_FILE {
            source.skipped.push((name, "too large"));
            continue;
        }
        let mut prefix = vec![0u8; HEADER_WITHIN + gamesave::HEADER];
        let mut file = std::fs::File::open(entry.path()).map_err(|e| fail(codes::READ, format!("{name}: {e}")))?;
        let n = read_up_to(&mut file, &mut prefix).map_err(|e| fail(codes::READ, format!("{name}: {e}")))?;
        prefix.truncate(n);
        if !wanted(&prefix) {
            continue;
        }
        kept += len;
        if kept > MAX_ARCHIVE {
            return Err(fail(codes::READ, format!("more than {} MiB of saves in {}", MAX_ARCHIVE >> 20, root.display())));
        }
        let bytes = std::fs::read(entry.path()).map_err(|e| fail(codes::READ, format!("{name}: {e}")))?;
        source.entries.push(Entry { name, bytes });
    }
    Ok(source)
}

fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match std::io::Read::read(file, &mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// A junction or other reparse point (walkdir sees only symbolic links as links).
#[cfg(windows)]
pub(crate) fn is_reparse_point(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_point(_: &Path) -> bool {
    false
}

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// An archive entry's name that stays inside the archive: relative, no `..`, no drive.
fn inside(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['/', '\\'])
        && !name.contains(':')
        && !name.split(['/', '\\']).any(|part| part == "..")
}

/// What an archive may hold: bytes of one entry, bytes of all its entries unpacked, entries.
#[derive(Clone, Copy)]
pub struct Limits {
    pub file: u64,
    pub total: u64,
    pub entries: usize,
}

const LIMITS: Limits = Limits { file: MAX_FILE, total: MAX_ARCHIVE, entries: MAX_FILES };

/// The entries of a zip worth reading, in memory, within [`LIMITS`].
pub fn zip_entries(zip: &[u8]) -> Result<Source, &'static str> {
    zip_entries_within(zip, LIMITS)
}

/// The entries of a zip worth reading, in memory. Stored and deflated entries only; links,
/// encrypted entries, names outside the archive and entries past `limits.file` are skipped. Two
/// entries of one name (case ignored) refuse the archive. Each entry's unpacked size counts
/// against `limits.total` before it is inflated, and the inflate writes into a buffer of that
/// size and one byte, so a stream that runs past what its entry says stops there.
pub fn zip_entries_within(zip: &[u8], limits: Limits) -> Result<Source, &'static str> {
    zip_files_within(zip, limits, |_, bytes| wanted(bytes))
}

/// The entries of a zip that `keep` takes (by name and bytes), in memory, read and refused as
/// [`zip_entries_within`]'s.
pub fn zip_files_within(zip: &[u8], limits: Limits, keep: impl Fn(&str, &[u8]) -> bool) -> Result<Source, &'static str> {
    // The end of the central directory: its signature within the last 64 KiB and 22 bytes.
    let tail = zip.len().saturating_sub(0xFFFF + 22);
    let end = (tail..zip.len().saturating_sub(21)).rev().find(|&i| zip[i..i + 4] == *b"PK\x05\x06").ok_or("no zip directory")?;
    let count = le16(zip, end + 10).ok_or("cut short")?;
    let mut at = le32(zip, end + 16).ok_or("cut short")? as usize;
    if count > limits.entries {
        return Err("too many entries");
    }
    let mut source = Source::default();
    let mut total = 0u64;
    let mut names = std::collections::HashSet::new();
    for _ in 0..count {
        let header = zip.get(at..at + 46).ok_or("directory cut short")?;
        if header[..4] != *b"PK\x01\x02" {
            return Err("bad directory entry");
        }
        let made_by_host = header[5];
        let flags = le16(header, 8).ok_or("cut short")?;
        let method = le16(header, 10).ok_or("cut short")?;
        let crc = le32(header, 16).ok_or("cut short")?;
        let packed = le32(header, 20).ok_or("cut short")? as u64;
        let size = le32(header, 24).ok_or("cut short")? as u64;
        let (name_len, extra_len, comment_len) = (le16(header, 28).unwrap_or(0), le16(header, 30).unwrap_or(0), le16(header, 32).unwrap_or(0));
        let attributes = le32(header, 38).ok_or("cut short")?;
        let local = le32(header, 42).ok_or("cut short")? as usize;
        let name_bytes = zip.get(at + 46..at + 46 + name_len).ok_or("directory cut short")?;
        let name = String::from_utf8_lossy(name_bytes).replace('\\', "/");
        at += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        if !names.insert(name.to_lowercase()) {
            return Err("two entries of one name");
        }
        // A Unix host's mode in the high half: a symbolic link.
        let link = made_by_host == 3 && (attributes >> 16) & 0o170_000 == 0o120_000;
        let why = if link {
            Some("link")
        } else if !inside(&name) {
            Some("name outside the archive")
        } else if flags & 1 != 0 {
            Some("encrypted entry")
        } else if method != 0 && method != 8 {
            Some("unsupported method")
        } else if size > limits.file || packed > limits.total || size == u64::from(u32::MAX) {
            Some("too large")
        } else {
            None
        };
        if let Some(why) = why {
            source.skipped.push((name, why));
            continue;
        }
        total += size;
        if total > limits.total {
            return Err("unpacks past the limit");
        }
        let local_header = zip.get(local..local + 30).ok_or("entry cut short")?;
        if local_header[..4] != *b"PK\x03\x04" {
            return Err("bad entry header");
        }
        let data_at = local + 30 + le16(local_header, 26).unwrap_or(0) + le16(local_header, 28).unwrap_or(0);
        let data = zip.get(data_at..data_at + packed as usize).ok_or("entry cut short")?;
        let bytes = match method {
            // Its two sizes agree before anything is copied.
            0 if packed != size => return Err("stored entry of two sizes"),
            0 => data.to_vec(),
            _ => inflate(data, size as usize).ok_or("entry does not inflate")?,
        };
        if bytes.len() as u64 != size || crate::ziplogs::crc32(&bytes) != crc {
            return Err("entry fails its CRC");
        }
        if keep(&name, &bytes) {
            source.entries.push(Entry { name, bytes });
        }
    }
    Ok(source)
}

/// A raw deflate stream inflated to exactly `size` bytes.
fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut state = zlib_rs::Inflate::new(false, 15);
    let mut out = vec![0u8; size + 1];
    let status = state.decompress(data, &mut out, zlib_rs::InflateFlush::Finish).ok()?;
    (status == zlib_rs::Status::StreamEnd && state.total_out() as usize == size).then(|| {
        out.truncate(size);
        out
    })
}

/// A save to install: where it came from, what it is and its data blob, unplaced.
#[derive(Debug)]
pub struct Found {
    pub entry: String,
    pub kind: &'static str,
    pub details: Details,
    what: What,
}

#[derive(Debug)]
enum What {
    /// A decrypted `JSAV`.
    Jsav(Vec<u8>),
    /// A data blob of either console.
    Data(Vec<u8>),
}

impl Found {
    /// Its data and header blobs placed.
    pub fn blobs(&self, placement: &Placement) -> Result<(Vec<u8>, [u8; gamesave::HEADER_BLOB]), gamesave::Error> {
        let data = match &self.what {
            What::Jsav(jsav) => gamesave::plain(jsav, &self.details, placement)?,
            What::Data(data) => gamesave::placed(data, placement)?,
        };
        let header = gamesave::header_blob(&data);
        gamesave::check(&data, &header)?;
        Ok((data, header))
    }
}

/// The `v<N>` of a container version's folder.
fn version_of(folder: &str) -> Option<u64> {
    let last = folder.rsplit('/').next()?;
    let digits = last.strip_prefix('v')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().ok())?
}

/// The saves a source holds, each checked, in the order of their names. A container's older
/// versions (`v<N>` folders) and copies of the same bytes are taken once. A decrypted `JSAV`
/// takes its name, mission and completion from a PlayStation 5 header beside it (in its folder,
/// else the source's only one).
pub fn saves(source: &mut Source) -> Result<Vec<Found>, Failure> {
    // Headers that give a decrypted save its details: (folder, details).
    let headers: Vec<(&str, Details)> = source
        .entries
        .iter()
        .filter_map(|e| {
            let at = memchr::memmem::find(&e.bytes[..e.bytes.len().min(HEADER_WITHIN + 4)], b"ASAV")?;
            Some((e.folder(), Details::of(&e.bytes[at..])?))
        })
        .collect();
    let details_for = |folder: &str| -> Option<Details> {
        let here: Vec<&Details> = headers.iter().filter(|(f, _)| *f == folder).map(|(_, d)| d).collect();
        match (here.as_slice(), headers.as_slice()) {
            ([one], _) => Some((*one).clone()),
            ([], [(_, only)]) => Some(only.clone()),
            _ => None,
        }
    };
    // The newest version of each container folder: (container, file) -> version.
    let key = |e: &Entry| {
        let container = e.folder().rsplit_once('/').map_or("", |(c, _)| c).to_owned();
        (container, e.name.rsplit('/').next().unwrap_or("").to_owned())
    };
    let mut newest: std::collections::HashMap<(String, String), u64> = std::collections::HashMap::new();
    for e in &source.entries {
        if let Some(v) = version_of(e.folder()) {
            let best = newest.entry(key(e)).or_insert(v);
            *best = (*best).max(v);
        }
    }
    let is_newest = |e: &Entry| version_of(e.folder()).is_none_or(|v| newest.get(&key(e)) == Some(&v));
    let mut found = Vec::new();
    let mut hashes = std::collections::HashSet::new();
    let mut encrypted = Vec::new();
    let mut passed = Vec::new();
    for e in source.entries.iter().filter(|e| is_newest(e)) {
        // A version not yet committed (`v<N>.new`, a save cut short) or a container being
        // deleted (`.gone`), as the title's own saves leave them.
        let folders = e.folder().split('/');
        if let Some(why) = folders.fold(None, |why, part| {
            why.or(if part.ends_with(".new") {
                Some("unfinished version")
            } else if part.ends_with(".gone") {
                Some("deleted container")
            } else {
                None
            })
        }) {
            passed.push((e.name.clone(), why));
            continue;
        }
        let kind = gamesave::kind(&e.bytes);
        let (label, what) = match kind {
            Kind::Jsav => {
                gamesave::jsav_ok(&e.bytes).map_err(|why| fail(codes::BAD_SAVE, format!("{}: {why}", e.name)))?;
                ("ps5_decrypted", What::Jsav(e.bytes.clone()))
            }
            // A header alone (a save tool's copy of the original's) gives details, not a save.
            Kind::Asav { .. } if e.bytes.len() <= gamesave::HEADER => continue,
            Kind::Asav { kind: gamesave::STORY, version, flags } => {
                let sealed = flags & (gamesave::SIGNED | gamesave::ENCRYPTED) != 0;
                match (version == gamesave::XBOX, sealed) {
                    (true, true) => ("xbox_encrypted", What::Data(e.bytes.clone())),
                    (true, false) => ("xbox_plain", What::Data(e.bytes.clone())),
                    (false, false) => ("ps5_plain", What::Data(e.bytes.clone())),
                    (false, true) => {
                        encrypted.push(e.name.clone());
                        continue;
                    }
                }
            }
            Kind::Sealed => {
                encrypted.push(e.name.clone());
                continue;
            }
            Kind::Asav { .. } | Kind::Other => continue,
        };
        if !hashes.insert(blake3::hash(&e.bytes)) {
            continue;
        }
        let details = match &what {
            What::Jsav(_) => details_for(e.folder()).unwrap_or_else(|| Details::named("Imported save")),
            What::Data(data) => Details::of(data).unwrap_or_else(|| Details::named("Imported save")),
        };
        let found_save = Found { entry: e.name.clone(), kind: label, details, what };
        // Checked now, so that nothing is written for a source with one bad save.
        let probe = Placement { container: "SARC0000".into(), slot: 0, time: 0 };
        found_save.blobs(&probe).map_err(|why| match why {
            gamesave::Error::Encrypted => fail(codes::ENCRYPTED, format!("{}: {why}", e.name)),
            _ => fail(codes::BAD_SAVE, format!("{}: {why}", e.name)),
        })?;
        found.push(found_save);
    }
    source.skipped.extend(passed);
    if !found.is_empty() {
        source.skipped.extend(encrypted.into_iter().map(|name| (name, "encrypted")));
    } else {
        return Err(match encrypted.first() {
            Some(name) => fail(
                codes::ENCRYPTED,
                format!("{name}: encrypted; decrypt it with a PlayStation 5 save tool first (the decrypted file starts with JSAV)"),
            ),
            None => fail(codes::NO_SAVE, "no story save (a file starting with JSAV or ASAV) found"),
        });
    }
    Ok(found)
}

/// The folder of the title's provider for its saves under its data folder `title`, as the
/// title opens it: the title's own service configuration's when it is there; else the one
/// that holds containers (an empty leftover is not taken for it); with none, the title's own,
/// yet to be made; several without the title's own are refused (the save could land where the
/// title does not read).
pub fn provider_root(title: &Path, id: u32) -> Result<PathBuf, Failure> {
    let saves = title.join("saves");
    let own = outside::provider_root(&saves, &format!("00000000-0000-0000-0000-0000{id:08x}"));
    if own.is_dir() {
        return Ok(own);
    }
    let folders = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir).map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
    };
    // A container's folder is its name, `~` and a hash.
    let holds = |dir: &Path| folders(dir).iter().any(|c| c.file_name().is_some_and(|n| n.to_string_lossy().contains('~')));
    let user = own.parent().map(Path::to_path_buf).unwrap_or_default();
    let present: Vec<PathBuf> = folders(&user).into_iter().filter(|p| holds(p)).collect();
    match present.as_slice() {
        [] => Ok(own),
        [only] => Ok(only.clone()),
        many => Err(fail(
            codes::CONFIG,
            format!("{} save folders in {} and none is the title's own ({}); cannot tell which the game reads", many.len(), user.display(), own.display()),
        )),
    }
}

/// The first `n` free story slots in `root`.
pub fn free_slots(root: &Path, n: usize) -> Result<Vec<u32>, Failure> {
    let free: Vec<u32> = SLOTS.filter(|s| !outside::taken(root, &container_name(*s))).take(n).collect();
    if free.len() < n {
        return Err(fail(codes::NO_FREE_SLOT, format!("{n} save(s) to install and {} free story slot(s) of {}", free.len(), SLOTS.count())));
    }
    Ok(free)
}

fn container_name(slot: u32) -> String {
    format!("SARC{slot:04}")
}

/// The local time as `yyyyMMdd-HHmmss`, as the launcher names its backups.
fn stamp_now() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
        // SAFETY: a sized structure.
        unsafe { GetLocalTime(&mut t) };
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
    #[cfg(not(windows))]
    {
        format!("{}", unix_now())
    }
}

fn unix_now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

/// The title's saves (`saves` and `storage` of its data folder) copied into
/// `backups\import-<stamp>` (`-2` and on when taken). Not `saves-<stamp>`: the launcher keeps
/// only its newest five of those, and this one has to outlast the starts that follow (the
/// game's next autosave writes over the one there now). Nothing removes it. `None` when there
/// are no saves.
///
/// The folder is claimed by its creation, so two imports at once never share one, and removed
/// again when the copy fails: one that is there is whole. Links are followed ([`copy_tree`]),
/// since the title and the import write through them.
pub fn backup(title: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    // One that is there and cannot be followed (a broken link) fails in the copy.
    let parts: Vec<&str> = ["saves", "storage"].into_iter().filter(|p| std::fs::symlink_metadata(title.join(p)).is_ok()).collect();
    if parts.is_empty() {
        return Ok(None);
    }
    std::fs::create_dir_all(backups)?;
    let mut to = backups.join(format!("import-{stamp}"));
    let mut n = 2;
    while let Err(e) = std::fs::create_dir(&to) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e);
        }
        to = backups.join(format!("import-{stamp}-{n}"));
        n += 1;
    }
    for p in parts {
        if let Err(e) = copy_tree(&title.join(p), &to.join(p), &mut Vec::new()) {
            let _ = std::fs::remove_dir_all(&to);
            return Err(e);
        }
    }
    Ok(Some(to))
}

/// `from` copied to `to`, its links followed as the launcher's own backup does: what a link
/// leads to is copied, never passed over. A link that leads nowhere, or back to a folder being
/// copied (`above`, their real paths), is an error, with its path.
fn copy_tree(from: &Path, to: &Path, above: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let at = |path: &Path, e: std::io::Error| std::io::Error::new(e.kind(), format!("{}: {e}", path.display()));
    let real = std::fs::canonicalize(from).map_err(|e| at(from, e))?;
    if above.contains(&real) {
        return Err(at(from, std::io::Error::other("a link back to a folder above it")));
    }
    above.push(real);
    std::fs::create_dir_all(to).map_err(|e| at(to, e))?;
    for e in std::fs::read_dir(from).map_err(|e| at(from, e))? {
        let e = e.map_err(|e| at(from, e))?;
        let path = e.path();
        if std::fs::metadata(&path).map_err(|e| at(&path, e))?.is_dir() {
            copy_tree(&path, &to.join(e.file_name()), above)?;
        } else {
            std::fs::copy(&path, to.join(e.file_name())).map_err(|e| at(&path, e))?;
        }
    }
    above.pop();
    Ok(())
}

/// What the command was asked.
pub struct Request {
    pub source: PathBuf,
    /// The title's data folder (`<data>\<title id>`).
    pub title: PathBuf,
    pub id: u32,
    pub backups: PathBuf,
    pub dry_run: bool,
    /// Seconds since 1970 the saves are dated.
    pub time: u32,
    pub stamp: String,
}

/// Does what `request` asks and returns the lines to print (all but `error` lines).
pub fn import(request: &Request) -> Result<Vec<String>, Failure> {
    let clean = |text: &str| text.replace(['\t', '\r', '\n'], " ");
    let mut out = Vec::new();
    if request.dry_run {
        out.push("dry_run\t1".to_owned());
    }
    out.push(format!("source\t{}", clean(&request.source.display().to_string())));
    let mut source = read_source(&request.source)?;
    let found = saves(&mut source)?;
    for (name, why) in &source.skipped {
        out.push(format!("skipped\t{}\t{why}", clean(name)));
    }
    for f in &found {
        out.push(format!("found\t{}\t{}\t{}\t{:.2}", clean(&f.entry), f.kind, clean(&f.details.text()), f.details.completion));
    }
    let root = provider_root(&request.title, request.id)?;
    let slots = free_slots(&root, found.len())?;
    let mut placed = Vec::new();
    for (f, slot) in found.iter().zip(&slots) {
        let placement = Placement { container: container_name(*slot), slot: *slot, time: request.time };
        let blobs = f.blobs(&placement).map_err(|why| fail(codes::BAD_SAVE, format!("{}: {why}", f.entry)))?;
        placed.push((placement, blobs));
    }
    // The game goes on from the newest save, the one imported, and its next autosave takes
    // the autosave's slot: the one there now is then only in the backup.
    let autosave = outside::taken(&root, &container_name(AUTOSAVE_SLOT)).then(|| {
        format!(
            "note\tautosave\tthe game's next autosave writes over the autosave there now ({}); it is kept in the backup",
            container_name(AUTOSAVE_SLOT)
        )
    });
    if request.dry_run {
        out.push("backup\t-".to_owned());
        out.extend(autosave);
        for (p, _) in &placed {
            out.push(format!("slot\t{}\t{}", p.container, clean(&root.display().to_string())));
        }
        out.push(format!("done\t{}", placed.len()));
        return Ok(out);
    }
    let kept = backup(&request.title, &request.backups, &request.stamp)
        .map_err(|e| fail(codes::BACKUP, format!("{}: {e}", request.backups.display())))?;
    out.push(format!("backup\t{}", kept.map_or("-".to_owned(), |k| clean(&k.display().to_string()))));
    out.extend(autosave);
    let dirs = install_all(&placed, |p, data, header| {
        outside::install(&root, &p.container, &p.container, &[(DATA_BLOB, data), (HEADER_BLOB, header)])
    })?;
    for ((p, _), dir) in placed.iter().zip(dirs) {
        out.push(format!("slot\t{}\t{}", p.container, clean(&dir.display().to_string())));
    }
    out.push(format!("done\t{}", placed.len()));
    Ok(out)
}

/// The slot of the game's autosave.
const AUTOSAVE_SLOT: u32 = 15;

/// Each placed save installed with `install`, all or none: when one fails, the containers this
/// call installed before it are removed again (their folders were made by it, empty before)
/// and the failure is returned. The folders made, in order.
fn install_all(
    placed: &[(Placement, (Vec<u8>, [u8; gamesave::HEADER_BLOB]))],
    mut install: impl FnMut(&Placement, &[u8], &[u8]) -> std::io::Result<PathBuf>,
) -> Result<Vec<PathBuf>, Failure> {
    let mut made: Vec<PathBuf> = Vec::new();
    for (p, (data, header)) in placed {
        match install(p, data, header) {
            Ok(dir) => made.push(dir),
            Err(e) => {
                let undone = made.iter().filter(|dir| std::fs::remove_dir_all(dir).is_ok()).count();
                let left = made.len() - undone;
                let tail = if left == 0 { String::new() } else { format!("; {left} slot(s) installed before it could not be removed") };
                return Err(fail(codes::WRITE, format!("{}: {e}{tail}", p.container)));
            }
        }
    }
    Ok(made)
}

/// The request for the command's arguments: the data folder given, else the configured one
/// (`CLANCY_DATA_DIR`, `clancy.toml`); the backups beside it, as the launcher keeps them.
fn asked(source: PathBuf, data: Option<PathBuf>, backups: Option<PathBuf>, dry_run: bool, id: u32) -> Result<Request, Failure> {
    let data = match data {
        Some(d) => d,
        None => clancy_core::Config::load().map_err(|e| fail(codes::CONFIG, format!("{e:#}")))?.data_dir,
    };
    let backups = backups.unwrap_or_else(|| data.parent().unwrap_or(&data).join("backups"));
    Ok(Request { source, title: data.join(format!("{id:08X}")), id, backups, dry_run, time: unix_now(), stamp: stamp_now() })
}

/// The command: prints its lines, or its failure and exits with 1.
pub fn run(source: PathBuf, data: Option<PathBuf>, backups: Option<PathBuf>, dry_run: bool, id: u32) -> ! {
    let code = match asked(source, data, backups, dry_run, id).and_then(|request| import(&request)) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(f) => {
            println!("error\t{}\t{}", f.code, f.reason.replace(['\t', '\r', '\n'], " "));
            1
        }
    };
    let _ = std::io::Write::flush(&mut std::io::stdout());
    clancy_core::logging::flush();
    std::process::exit(code)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("clancy-save-import-{tag}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A small `JSAV`: one block in its index, pointing into its text.
    pub(crate) fn jsav(tag: u8) -> Vec<u8> {
        let text = format!("{{\"CodeSaveBlocks\":[{{\"tag\":{tag},\"cash\":999}}]}}");
        let block_at = 16 + 20;
        let mut out = b"JSAV".to_vec();
        for v in [3u32, 1, 0, 0x1234_5678, 1, 0, (block_at + 19) as u32, (text.len() - 21) as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(&[0; 7]);
        out
    }

    /// A PlayStation 5 header as its save tools keep it: version 1, encrypted flags, a name.
    fn ps5_header(name: &str, completion: f32) -> Vec<u8> {
        let mut h = vec![0u8; gamesave::HEADER];
        h[..4].copy_from_slice(b"ASAV");
        h[4..8].copy_from_slice(&1u32.to_le_bytes());
        h[8..12].copy_from_slice(&1u32.to_le_bytes());
        h[0x10..0x14].copy_from_slice(&0x180u32.to_le_bytes());
        h[0x14..0x18].copy_from_slice(&0x170u32.to_le_bytes());
        for (i, u) in name.encode_utf16().enumerate() {
            h[0x28 + 2 * i..0x2A + 2 * i].copy_from_slice(&u.to_le_bytes());
        }
        h[0x154..0x158].copy_from_slice(&0x8D64_4400u32.to_le_bytes());
        h[0x158..0x15C].copy_from_slice(&completion.to_bits().to_le_bytes());
        h
    }

    /// A zip of `(name, bytes, deflated, unix mode)` entries, with the CRC each needs.
    pub(crate) fn zip(entries: &[(&str, &[u8], bool, Option<u32>)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut directory = Vec::new();
        for (name, bytes, deflated, mode) in entries {
            let data = if *deflated {
                let mut packed = vec![0u8; zlib_rs::compress_bound(bytes.len()) + 64];
                let config = zlib_rs::DeflateConfig { window_bits: -15, ..zlib_rs::DeflateConfig::new(6) };
                let (written, rc) = zlib_rs::compress_slice(&mut packed, bytes, config);
                assert_eq!(rc, zlib_rs::ReturnCode::Ok);
                written.to_vec()
            } else {
                bytes.to_vec()
            };
            let crc = crate::ziplogs::crc32(bytes);
            let method: u16 = if *deflated { 8 } else { 0 };
            let local = out.len() as u32;
            out.extend_from_slice(b"PK\x03\x04");
            for v in [20u16, 0, method, 0, 0] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crc, data.len() as u32, bytes.len() as u32] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&data);
            directory.extend_from_slice(b"PK\x01\x02");
            let made_by: u16 = if mode.is_some() { 0x031E } else { 20 };
            for v in [made_by, 20, 0, method, 0, 0] {
                directory.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crc, data.len() as u32, bytes.len() as u32] {
                directory.extend_from_slice(&v.to_le_bytes());
            }
            for v in [name.len() as u16, 0, 0, 0, 0] {
                directory.extend_from_slice(&v.to_le_bytes());
            }
            directory.extend_from_slice(&(mode.unwrap_or(0) << 16).to_le_bytes());
            directory.extend_from_slice(&local.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend_from_slice(&directory);
        out.extend_from_slice(b"PK\x05\x06");
        for v in [0u16, 0, entries.len() as u16, entries.len() as u16] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn request(source: PathBuf, base: &Path, dry_run: bool) -> Request {
        Request {
            source,
            title: base.join("data").join("7952987A"),
            id: 0x7952_987A,
            backups: base.join("backups"),
            dry_run,
            time: 0x6B20_B9BA,
            stamp: "20261221-120000".into(),
        }
    }

    fn lines_with<'a>(lines: &'a [String], key: &str) -> Vec<&'a str> {
        lines.iter().filter(|l| l.split('\t').next() == Some(key)).map(String::as_str).collect()
    }

    /// A PlayStation 5 tool's zip: the decrypted save goes to the first free slot with the
    /// name and completion of the header beside it, a backup is made first, and the title
    /// reads it back as the same save.
    #[test]
    fn a_ps5_zip_is_installed_in_the_first_free_slot_after_a_backup() {
        let base = scratch("ps5");
        let title = base.join("data").join("7952987A");
        let root = provider_root(&title, 0x7952_987A).unwrap();
        // Slot 0 is taken by a save of the player's.
        let theirs = outside::install(&root, "SARC0000", "SARC0000", &[(DATA_BLOB, b"mine"), (HEADER_BLOB, b"head")]).unwrap();
        let save = jsav(1);
        let archive = zip(&[
            ("PPSA01547/SARC0001", &save, true, None),
            ("PPSA01547/chives.dat", &[vec![0u8; 0x20], ps5_header("Company Cars", 70.29)].concat(), false, None),
            ("PPSA01547/icon0.png", b"\x89PNG", false, None),
        ]);
        let file = base.join("save.zip");
        std::fs::write(&file, archive).unwrap();

        let lines = import(&request(file, &base, false)).unwrap();
        assert_eq!(lines_with(&lines, "found"), ["found\tPPSA01547/SARC0001\tps5_decrypted\tCompany Cars\t70.29"]);
        let backup = base.join("backups").join("import-20261221-120000");
        assert_eq!(lines_with(&lines, "backup"), [format!("backup\t{}", backup.display())]);
        assert!(backup.join("saves").join("0009000000000001").is_dir());
        let slot = lines_with(&lines, "slot");
        assert_eq!(slot.len(), 1);
        assert!(slot[0].starts_with("slot\tSARC0001\t"));
        assert_eq!(lines.last().unwrap(), "done\t1");
        // The player's save is untouched.
        assert_eq!(std::fs::read(theirs.join("v1").join("0")).unwrap(), b"mine");
        // What was written: the title's layout, the save, checksums that hold.
        let dir = root.join(slot[0].split('\t').nth(2).unwrap().rsplit(['/', '\\']).next().unwrap());
        let data = std::fs::read(dir.join("v1").join("0")).unwrap();
        let header = std::fs::read(dir.join("v1").join("1")).unwrap();
        gamesave::check(&data, &header).unwrap();
        assert_eq!(gamesave::unpack(&data).unwrap(), save);
        assert_eq!(Details::of(&data).unwrap().text(), "Company Cars");
        assert_eq!(u32::from_le_bytes(data[0x15C..0x160].try_into().unwrap()), 1);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Nothing is overwritten: each import takes the next free slot, and with none left the
    /// import is refused before anything is written.
    #[test]
    fn imports_never_overwrite_and_stop_when_the_slots_are_full() {
        let base = scratch("full");
        let title = base.join("data").join("7952987A");
        let file = base.join("SARC0001");
        std::fs::write(&file, jsav(2)).unwrap();
        for expected in 0..=14u32 {
            let lines = import(&request(file.clone(), &base, false)).unwrap();
            let slot = lines_with(&lines, "slot");
            assert!(slot[0].starts_with(&format!("slot\tSARC{expected:04}\t")), "{slot:?}");
        }
        let backups = std::fs::read_dir(base.join("backups")).unwrap().count();
        let failure = import(&request(file.clone(), &base, false)).unwrap_err();
        assert_eq!(failure.code, codes::NO_FREE_SLOT);
        assert_eq!(std::fs::read_dir(base.join("backups")).unwrap().count(), backups, "no backup for a refused import");
        // The autosave's slot is never taken.
        let root = provider_root(&title, 0x7952_987A).unwrap();
        assert!(!outside::taken(&root, "SARC0015"));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A dry run says where the save would go and writes nothing.
    #[test]
    fn a_dry_run_writes_nothing() {
        let base = scratch("dry");
        let file = base.join("SARC0001");
        std::fs::write(&file, jsav(3)).unwrap();
        let lines = import(&request(file, &base, true)).unwrap();
        assert_eq!(lines[0], "dry_run\t1");
        assert!(lines_with(&lines, "slot")[0].starts_with("slot\tSARC0000\t"));
        assert!(!base.join("data").exists());
        assert!(!base.join("backups").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Encrypted saves this cannot open are refused with their own code; a damaged one too.
    #[test]
    fn encrypted_and_damaged_saves_are_refused() {
        let base = scratch("enc");
        let folder = base.join("ps5");
        std::fs::create_dir_all(&folder).unwrap();
        let mut sealed = ps5_header("X", 1.0);
        sealed.extend_from_slice(&[0x5A; 4096]);
        std::fs::write(folder.join("SARC0001"), &sealed).unwrap();
        let failure = import(&request(folder.clone(), &base, false)).unwrap_err();
        assert_eq!(failure.code, codes::ENCRYPTED);
        assert!(failure.reason.contains("JSAV"), "{}", failure.reason);
        std::fs::write(folder.join("SARC0001"), b"SLAY and the rest").unwrap();
        assert_eq!(import(&request(folder.clone(), &base, false)).unwrap_err().code, codes::ENCRYPTED);
        let mut broken = jsav(4);
        broken[8..12].copy_from_slice(&900u32.to_le_bytes());
        std::fs::write(folder.join("SARC0001"), &broken).unwrap();
        assert_eq!(import(&request(folder.clone(), &base, false)).unwrap_err().code, codes::BAD_SAVE);
        std::fs::write(folder.join("SARC0001"), b"nothing here").unwrap();
        assert_eq!(import(&request(folder.clone(), &base, false)).unwrap_err().code, codes::NO_SAVE);
        assert_eq!(import(&request(base.join("missing"), &base, false)).unwrap_err().code, codes::NOT_FOUND);
        assert!(!base.join("data").exists(), "nothing written for a refused source");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// An Xbox container folder: only its newest version is taken, encrypted or not, and it
    /// keeps its block.
    #[test]
    fn an_xbox_container_gives_its_newest_version() {
        let base = scratch("xbox");
        let old = gamesave::plain(&jsav(5), &Details::named("Old"), &Placement { container: "SARC0004".into(), slot: 4, time: 1 }).unwrap();
        let new = gamesave::plain(&jsav(6), &Details::named("New"), &Placement { container: "SARC0004".into(), slot: 4, time: 2 }).unwrap();
        let container = base.join("export").join("SARC0004~f3a9b0e1a0576000");
        for (v, data) in [("v2", &old), ("v10", &new)] {
            std::fs::create_dir_all(container.join(v)).unwrap();
            std::fs::write(container.join(v).join("0"), data).unwrap();
            std::fs::write(container.join(v).join("1"), gamesave::header_blob(data)).unwrap();
        }
        let lines = import(&request(base.join("export"), &base, true)).unwrap();
        assert_eq!(lines_with(&lines, "found"), ["found\tSARC0004~f3a9b0e1a0576000/v10/0\txbox_plain\tNew\t0.00"]);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A hostile zip: names that leave the archive, absolute names and links are passed over
    /// and nothing of them is written anywhere; the save in it is still found.
    #[test]
    fn a_hostile_zip_writes_nothing_outside() {
        let base = scratch("hostile");
        let save = jsav(7);
        let archive = zip(&[
            ("../../evil/SARC0001", &save, false, None),
            ("/abs/SARC0002", &save, false, None),
            ("C:/drive/SARC0003", &save, false, None),
            ("dir\\..\\..\\SARC0004", &save, false, None),
            ("link", b"../../../Windows", false, Some(0o120_777)),
            ("ok/SARC0001", &save, true, Some(0o100_644)),
        ]);
        let source = zip_entries(&archive).unwrap();
        let skipped: Vec<(&str, &str)> = source.skipped.iter().map(|(n, w)| (n.as_str(), *w)).collect();
        assert_eq!(
            skipped,
            [
                ("../../evil/SARC0001", "name outside the archive"),
                ("/abs/SARC0002", "name outside the archive"),
                ("C:/drive/SARC0003", "name outside the archive"),
                ("dir/../../SARC0004", "name outside the archive"),
                ("link", "link"),
            ]
        );
        assert_eq!(source.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["ok/SARC0001"]);
        let file = base.join("in").join("hostile.zip");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &archive).unwrap();
        let lines = import(&request(file, &base, false)).unwrap();
        assert_eq!(lines_with(&lines, "skipped").len(), 5);
        assert_eq!(lines.last().unwrap(), "done\t1");
        // Only the data folder got anything: no `evil`, `abs`, `drive` or link anywhere.
        let mut names: Vec<String> = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["data", "in"]);
        assert!(!base.parent().unwrap().join("evil").exists());
        // A broken archive is refused as a zip.
        let mut cut = archive.clone();
        cut.truncate(archive.len() / 2);
        assert!(zip_entries(&cut).is_err());
        let mut bad_crc = zip(&[("a/SARC0001", &save, false, None)]);
        bad_crc[30 + 10 + 20] ^= 1;
        assert_eq!(zip_entries(&bad_crc).unwrap_err(), "entry fails its CRC");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// An encrypted Xbox save from another slot goes through the whole import with its block
    /// as it was; with an autosave there, the output says the next autosave writes over it.
    #[test]
    fn an_encrypted_xbox_save_is_imported_whole_and_the_autosave_note_is_given() {
        let base = scratch("sealed");
        let title = base.join("data").join("7952987A");
        let root = provider_root(&title, 0x7952_987A).unwrap();
        outside::install(&root, "SARC0015", "SARC0015", &[(DATA_BLOB, b"auto"), (HEADER_BLOB, b"head")]).unwrap();
        let plain = gamesave::plain(&jsav(10), &Details::named("Sealed"), &Placement { container: "SARC0007".into(), slot: 7, time: 5 }).unwrap();
        let mut sealed = plain[..gamesave::HEADER].to_vec();
        sealed.extend(std::iter::repeat_n(0x3C, gamesave::sealed_len(100)));
        sealed[0x10..0x14].copy_from_slice(&0x180u32.to_le_bytes());
        sealed[0x18..0x1C].copy_from_slice(&((gamesave::HEADER + 100) as u32).to_le_bytes());
        let len = sealed.len() as u32;
        sealed[0x168..0x16C].copy_from_slice(&len.to_le_bytes());
        let sum = gamesave::header_checksum(&sealed);
        sealed[0x160..0x164].copy_from_slice(&sum.to_le_bytes());
        let file = base.join("0");
        std::fs::write(&file, &sealed).unwrap();
        let lines = import(&request(file, &base, false)).unwrap();
        assert_eq!(lines_with(&lines, "found"), ["found\t0\txbox_encrypted\tSealed\t0.00"]);
        assert_eq!(lines_with(&lines, "note").len(), 1);
        assert!(lines_with(&lines, "note")[0].starts_with("note\tautosave\t"));
        assert!(lines_with(&lines, "backup")[0].contains("import-20261221-120000"));
        let dir = root.join(gamesave_dir(&lines));
        let data = std::fs::read(dir.join("v1").join("0")).unwrap();
        assert_eq!(data[gamesave::HEADER..], sealed[gamesave::HEADER..]);
        gamesave::check(&data, &std::fs::read(dir.join("v1").join("1")).unwrap()).unwrap();
        assert_eq!(u32::from_le_bytes(data[0x15C..0x160].try_into().unwrap()), 0);
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn gamesave_dir(lines: &[String]) -> String {
        lines_with(lines, "slot")[0].split('\t').nth(2).unwrap().rsplit(['/', '\\']).next().unwrap().to_owned()
    }

    /// All or nothing: a later slot that fails takes the earlier ones of the same import away.
    #[test]
    fn a_failed_slot_undoes_the_slots_installed_before_it() {
        let base = scratch("undo");
        let root = base.join("root");
        let placed: Vec<(Placement, (Vec<u8>, [u8; gamesave::HEADER_BLOB]))> = (0..3)
            .map(|slot| {
                let p = Placement { container: container_name(slot), slot, time: 1 };
                let data = gamesave::plain(&jsav(slot as u8), &Details::named("U"), &p).unwrap();
                let header = gamesave::header_blob(&data);
                (p, (data, header))
            })
            .collect();
        let mut calls = 0;
        let failure = install_all(&placed, |p, data, header| {
            calls += 1;
            if calls == 3 {
                return Err(std::io::Error::other("disk full"));
            }
            outside::install(&root, &p.container, &p.container, &[(DATA_BLOB, data), (HEADER_BLOB, header)])
        })
        .unwrap_err();
        assert_eq!(failure.code, codes::WRITE);
        assert!(failure.reason.starts_with("SARC0002: disk full"), "{}", failure.reason);
        for slot in 0..3 {
            assert!(!outside::taken(&root, &container_name(slot)), "slot {slot} left behind");
        }
        let dirs = install_all(&placed, |p, data, header| {
            outside::install(&root, &p.container, &p.container, &[(DATA_BLOB, data), (HEADER_BLOB, header)])
        })
        .unwrap();
        assert_eq!(dirs.len(), 3);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A version not committed (`v<N>.new`) and a container being deleted (`.gone`) are passed
    /// over, never taken as a save.
    #[test]
    fn unfinished_and_deleted_containers_are_passed_over() {
        let base = scratch("unfinished");
        let good = gamesave::plain(&jsav(11), &Details::named("Good"), &Placement { container: "SARC0001".into(), slot: 1, time: 1 }).unwrap();
        let other = gamesave::plain(&jsav(12), &Details::named("Half"), &Placement { container: "SARC0001".into(), slot: 1, time: 2 }).unwrap();
        let export = base.join("export");
        for (folder, data) in [("SARC0001~a/v2", &good), ("SARC0001~a/v3.new", &other), ("SARC0002~b.gone/v1", &other)] {
            std::fs::create_dir_all(export.join(folder)).unwrap();
            std::fs::write(export.join(folder).join("0"), data).unwrap();
        }
        let lines = import(&request(export, &base, true)).unwrap();
        assert_eq!(lines_with(&lines, "found"), ["found\tSARC0001~a/v2/0\txbox_plain\tGood\t0.00"]);
        let skipped = lines_with(&lines, "skipped");
        assert!(skipped.contains(&"skipped\tSARC0001~a/v3.new/0\tunfinished version"), "{skipped:?}");
        assert!(skipped.contains(&"skipped\tSARC0002~b.gone/v1/0\tdeleted container"), "{skipped:?}");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The provider's folder: the one there, the title's own among several, else refused.
    #[test]
    fn the_provider_folder_is_the_titles_or_refused() {
        let base = scratch("provider");
        let title = base.join("7952987A");
        let user = title.join("saves").join("0009000000000001");
        let own = user.join("00000000-0000-0000-0000-00007952987a");
        assert_eq!(provider_root(&title, 0x7952_987A).unwrap(), own);
        // An empty leftover is not where the game reads; one that holds containers is.
        std::fs::create_dir_all(user.join("other-a")).unwrap();
        assert_eq!(provider_root(&title, 0x7952_987A).unwrap(), own);
        std::fs::create_dir_all(user.join("other-a").join("Player~333dc56ddffd8ea0")).unwrap();
        assert_eq!(provider_root(&title, 0x7952_987A).unwrap(), user.join("other-a"));
        std::fs::create_dir_all(user.join("other-b").join("SARC0001~f3a9b5e1a0576e49")).unwrap();
        assert_eq!(provider_root(&title, 0x7952_987A).unwrap_err().code, codes::CONFIG);
        std::fs::create_dir_all(&own).unwrap();
        assert_eq!(provider_root(&title, 0x7952_987A).unwrap(), own);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The zip's limits: an entry past the file limit is skipped, entries whose sizes add up
    /// past the total are refused before they are inflated, too many entries and two of one
    /// name refuse the archive.
    #[test]
    fn a_zip_past_its_limits_is_refused() {
        let save = jsav(13);
        let small = Limits { file: 1 << 20, total: 1 << 20, entries: 8 };
        let big = vec![b'J'; 3000];
        let archive = zip(&[("big.bin", &big, true, None), ("a/SARC0001", &save, false, None)]);
        let tight = Limits { file: 2000, ..small };
        let source = zip_entries_within(&archive, tight).unwrap();
        assert_eq!(source.skipped, [("big.bin".to_owned(), "too large")]);
        assert_eq!(source.entries.len(), 1);
        // Three entries of 1,000 bytes against a total of 2,500: refused at the third, before it
        // is inflated (a stream that says less than it holds stops at what it says).
        let block = vec![b'x'; 1000];
        let archive = zip(&[("1", &block, true, None), ("2", &block, true, None), ("3", &block, true, None)]);
        assert_eq!(zip_entries_within(&archive, Limits { total: 2500, ..small }).unwrap_err(), "unpacks past the limit");
        assert!(zip_entries_within(&archive, Limits { total: 3000, ..small }).is_ok());
        assert_eq!(zip_entries_within(&archive, Limits { entries: 2, ..small }).unwrap_err(), "too many entries");
        let twice = zip(&[("a/SARC0001", &save, false, None), ("A/sarc0001", &jsav(14), false, None)]);
        assert_eq!(zip_entries(&twice).unwrap_err(), "two entries of one name");
        // A stored entry whose two sizes differ.
        let mut stored = zip(&[("x", &block, false, None)]);
        let directory = stored.len() - 22 - (46 + 1);
        stored[directory + 24..directory + 28].copy_from_slice(&10u32.to_le_bytes());
        assert_eq!(zip_entries(&stored).unwrap_err(), "stored entry of two sizes");
        // An entry that says it is smaller than its stream does not inflate past what it says.
        let mut lying = zip(&[("x", &block, true, None)]);
        let directory = lying.len() - 22 - (46 + 1);
        lying[directory + 24..directory + 28].copy_from_slice(&10u32.to_le_bytes());
        assert_eq!(zip_entries(&lying).unwrap_err(), "entry does not inflate");
    }

    /// A real PlayStation 5 tool's folder or zip (`CLANCY_TEST_PS5_SAVE`, a local path never
    /// copied into the repository) installed into a scratch data folder: what the command
    /// prints, and a slot whose checksums hold and that unpacks to the decrypted save.
    #[test]
    #[ignore]
    fn a_real_ps5_save_is_installed() {
        let source = PathBuf::from(std::env::var("CLANCY_TEST_PS5_SAVE").expect("CLANCY_TEST_PS5_SAVE"));
        let base = scratch("real");
        let lines = import(&request(source, &base, false)).unwrap();
        for line in &lines {
            println!("{line}");
        }
        let slot = lines_with(&lines, "slot");
        assert_eq!(slot.len(), 1);
        let dir = PathBuf::from(slot[0].split('\t').nth(2).unwrap());
        let data = std::fs::read(dir.join("v1").join("0")).unwrap();
        gamesave::check(&data, &std::fs::read(dir.join("v1").join("1")).unwrap()).unwrap();
        assert_eq!(&gamesave::unpack(&data).unwrap()[..4], b"JSAV");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Links in a folder are not followed.
    #[cfg(windows)]
    #[test]
    fn a_folder_link_is_not_followed() {
        let base = scratch("link");
        let outside_dir = base.join("elsewhere");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("SARC0001"), jsav(8)).unwrap();
        let folder = base.join("export");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SARC0002"), jsav(9)).unwrap();
        junction(&folder.join("j"), &outside_dir);
        let source = read_source(&folder).unwrap();
        assert_eq!(source.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["SARC0002"]);
        assert_eq!(source.skipped, [("j".to_owned(), "link")]);
        std::fs::remove_dir(folder.join("j")).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A junction (it needs no privilege, as a symbolic link may).
    #[cfg(windows)]
    fn junction(link: &Path, to: &Path) {
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(to).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    }

    /// Saves kept elsewhere through a junction are in the backup, the autosave the note speaks
    /// of among them; a junction that leads nowhere or back up stops the import before
    /// anything is written, with no half backup left.
    #[cfg(windows)]
    #[test]
    fn the_backup_follows_links_or_stops_the_import() {
        let base = scratch("backuplink");
        let title = base.join("data").join("7952987A");
        let user = title.join("saves").join("0009000000000001");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let own = user.join("00000000-0000-0000-0000-00007952987a");
        junction(&own, &elsewhere);
        let auto = outside::install(&own, "SARC0015", "SARC0015", &[(DATA_BLOB, b"auto"), (HEADER_BLOB, b"head")]).unwrap();
        let container = auto.file_name().unwrap().to_owned();
        let file = base.join("SARC0001");
        std::fs::write(&file, jsav(20)).unwrap();
        let lines = import(&request(file.clone(), &base, false)).unwrap();
        assert_eq!(lines_with(&lines, "note").len(), 1);
        let kept = PathBuf::from(lines_with(&lines, "backup")[0].split('\t').nth(1).unwrap());
        let copy = kept.join("saves").join("0009000000000001").join("00000000-0000-0000-0000-00007952987a").join(&container);
        assert_eq!(std::fs::read(copy.join("v1").join("0")).unwrap(), b"auto");

        // Back to a folder above it, then nowhere: refused, no slot and no backup more.
        let entries = |dir: &Path| std::fs::read_dir(dir).unwrap().count();
        let (slots, backups) = (entries(&elsewhere), entries(&base.join("backups")));
        let link = title.join("saves").join("loop");
        junction(&link, &title.join("saves"));
        let failure = import(&request(file.clone(), &base, false)).unwrap_err();
        assert_eq!(failure.code, codes::BACKUP);
        assert!(failure.reason.contains("a link back to a folder above it"), "{}", failure.reason);
        std::fs::remove_dir(&link).unwrap();
        let gone = base.join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        junction(&title.join("storage"), &gone);
        std::fs::remove_dir(&gone).unwrap();
        assert_eq!(import(&request(file, &base, false)).unwrap_err().code, codes::BACKUP);
        assert_eq!((entries(&elsewhere), entries(&base.join("backups"))), (slots, backups));
        std::fs::remove_dir(title.join("storage")).unwrap();
        std::fs::remove_dir(&own).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Imports at the same second, at once, each get a backup folder of their own.
    #[test]
    fn backups_at_once_never_share_a_folder() {
        let base = scratch("atonce");
        let title = base.join("title");
        std::fs::create_dir_all(title.join("saves")).unwrap();
        std::fs::write(title.join("saves").join("x"), b"x").unwrap();
        let backups = base.join("backups");
        let made: Vec<PathBuf> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|_| scope.spawn(|| backup(&title, &backups, "s").unwrap().unwrap())).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let distinct: std::collections::HashSet<_> = made.iter().collect();
        assert_eq!(distinct.len(), 8, "{made:?}");
        assert!(made.iter().all(|d| d.join("saves").join("x").is_file()));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
