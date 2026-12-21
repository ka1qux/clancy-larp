//! A clean install (Support's "Other versions"): a release put in place of the one here, going
//! back to an older one or the same one again. The files of the version here are moved (not
//! deleted) to `backups\before-<version>-<time>`, so that nothing the release lacks is left
//! behind, and nothing of the player's is touched: saves, settings, cache, logs, backups, mods and
//! the DLLs the launcher downloads stay where they are.
//!
//! Only what is known to be Clancy's moves: files found in the folder (by reading it, not by the
//! names a list spells) whose names are those of a release's layout, of the last install's list
//! ([`FILES_LIST`]) or of the release being installed. Anything else stays.
//!
//! The release is first copied beside, into [`STAGING`] on the same drive (a full disk stops
//! there, nothing moved); then the swap is renames only (none over a file there), each written in
//! a journal in the backup before it is made. A failure undoes the swap from the journal; a
//! launcher that died in it is put right at its next start ([`recover`]), even when the folder has
//! lost `bin\clancy.exe` meanwhile. Neither the undoing nor the start's recovery deletes anything
//! or touches what stays: a journal that cannot be trusted leaves everything as it is.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::paths::{GAME_EXE, LAUNCHER_EXE, Root};
use crate::update::{self, Progress, Release, Source};

/// The launcher folder's backups (the saves' are there too, as `saves-*`).
pub const BACKUPS: &str = "backups";
/// The backups of clean installs kept (`before-*`); the older ones go after one that worked.
pub const KEEP_BACKUPS: usize = 2;
/// Free space kept over what an install takes.
pub const ROOM_MARGIN: u64 = 256 << 20;
/// The zip's size when nothing says it.
const ZIP_GUESS: u64 = 64 << 20;
/// Where the release is copied before the swap, in the launcher's folder (the same drive).
pub const STAGING: &str = ".clancy-staging";
/// The journal of a clean install, in its backup.
pub const JOURNAL: &str = "clean-journal.txt";
/// The first line of a journal: one without it is not believed.
const JOURNAL_HEAD: &str = "clancy clean install journal 1";
/// The mark of a backup some files of which could not go back, or whose journal could not be
/// trusted (the player was told): it is never pruned, nor looked at again.
pub const STRANDED: &str = "STRANDED.txt";
/// The lock of a clean install or an update under way, in `backups`: a file held open with no
/// sharing, which Windows lets go when its process ends.
pub const LOCK: &str = ".clean.lock";

/// What stays in place whatever a release has, from the launcher's folder: the title's data and
/// the shader cache (their default places), the logs, the backups, the mods, the settings, and
/// the DLLs `deps` downloads, and the DLSS INT8 package (`bin\dlss-int8`, downloaded by the launcher,
/// never part of a release). `bin\dlss-<version>` (an older DLSS) and what OptiScaler and the
/// native controls put in `bin` are added by [`kept_static`].
const KEPT: [&str; 14] = ["data", "cache", "logs", "backups", "mods", "launcher.ini", r"bin\mods", r"bin\D3D12", r"bin\fsr", r"bin\dlss", r"bin\xess", r"bin\streamline", r"bin\sdl", r"bin\dlss-int8"];

/// Clancy's own files in every release folder (`tools\package.ps1`), the list of the last
/// install's, and what the PowerShell launcher's folders had.
const OWN: [&str; 13] = [
    LAUNCHER_EXE,
    "Clancy.cmd",
    "nvidia-shader-heap.cmd",
    "LICENSE",
    "NOTICE",
    "VERSION",
    "README.txt",
    "LEIA-ME.txt",
    r"bin\clancy.exe",
    FILES_LIST,
    "launcher.ps1",
    "install-deps.ps1",
    "install-deps.cmd",
];
/// The list of a release's files, written by every install (a later clean install moves them).
pub const FILES_LIST: &str = r"bin\clancy-files.txt";
/// A folder that is Clancy's whole (the release mirrors it), as a key.
const OWN_DIR: &str = r"bin\shader-replace";
/// The layer, as a key: the last file out and the first in.
const LAYER: &str = r"bin\clancy.exe";

/// Why nothing was done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A source tree: there is no release here to replace.
    NotPackaged,
    /// This folder's game runs.
    GameRunning,
    /// The launcher's folder is the game's, or inside it, or has the game's executable.
    GameFolder,
    /// A link, a `..` or a place outside the launcher's folder on the way.
    Path(PathBuf),
    /// Too little free space: how many bytes more, and where.
    Space(u64, PathBuf),
    /// A folder chosen for the data, the cache or the game that is the launcher's folder or around
    /// it, holds Clancy's own files, or whose spelling cannot be checked.
    Keep(PathBuf),
    /// Another clean install or update of this folder is under way.
    Busy,
}

/// How a clean install ended badly.
#[derive(Debug)]
pub enum Failure {
    /// Nothing was touched.
    Refused(Refusal),
    /// It failed (the words), and the folder is as it was: what had moved is back.
    Undone(String),
    /// It failed (the words), and some files could not be put back: they are in the backup.
    Stranded(String, PathBuf),
    /// The player cancelled it before the swap: nothing of the folder was touched.
    Cancelled,
}

impl From<Refusal> for Failure {
    fn from(r: Refusal) -> Failure {
        Failure::Refused(r)
    }
}

/// A clean install done: the files moved, and the backup they are in.
#[derive(Debug, PartialEq, Eq)]
pub struct Done {
    pub moved: usize,
    pub backup: PathBuf,
}

/// What the start found of a clean install cut short ([`recover`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Undone: the folder is as it was before it.
    Undone,
    /// It had put every file in place: finished.
    Finished,
    /// Some files could not go back: they are in the backup.
    Stranded,
    /// Its journal could not be trusted, or the folder's version is neither of its own: nothing
    /// was touched, and it is not looked at again (marked [`STRANDED`]).
    Left,
    /// Its journal or the folder could not be read or written now (a passing failure): nothing was
    /// touched, and the next start tries again.
    Retry,
    /// Another launcher holds the lock (its install under way): nothing was looked at.
    Busy,
    /// The launcher of the folder was put back and could not be started: open it again.
    Reopen,
}

/// A clean install cut short and what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovered {
    pub backup: PathBuf,
    pub outcome: Outcome,
    /// The launcher in the folder was taken back (the one running may be the release's): it must
    /// be started again.
    pub relaunch: bool,
}

/// What the window tells a clean install or an update while it works, and is told: the player
/// cancelled it (heeded before the swap only), the swap has begun (the window holds its close).
#[derive(Clone, Debug, Default)]
pub struct Control {
    pub cancel: Arc<AtomicBool>,
    pub swapping: Arc<AtomicBool>,
}

impl Control {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    pub fn is_swapping(&self) -> bool {
        self.swapping.load(Ordering::SeqCst)
    }
}

/// A folder's backup name: `backups\before-<version>-<yyyymmdd-hhmmss>`.
pub fn backup_dir(dir: &Path, version: &str, stamp: &str) -> PathBuf {
    let version: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).collect();
    dir.join(BACKUPS).join(format!("before-{version}-{stamp}"))
}

/// `path`, or with `-2`, `-3`... where one of that name is there already.
fn free_name(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (1..1000).map(|n| if n == 1 { path.to_path_buf() } else { path.with_file_name(format!("{name}-{n}")) }).find(|p| !there(p)).unwrap_or_else(|| path.to_path_buf())
}

/// A path's key: its parts in lower case, joined by `\` (Windows' names have no case).
fn key(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>().join("\\")
}

/// Whether `rel` is plain names only: no root, no drive, no `..` or `.`.
fn plain(rel: &Path) -> bool {
    rel.components().next().is_some() && rel.components().all(|c| matches!(c, Component::Normal(_)))
}

/// A name Windows has one spelling for: not ending in a dot or a space (both dropped), no `~`
/// (a short 8.3 name), no `:` (a stream). A list naming a file otherwise is not believed.
fn one_spelling(name: &str) -> bool {
    !name.is_empty() && !name.ends_with('.') && !name.ends_with(' ') && !name.contains('~') && !name.contains(':')
}

/// [`plain`], each part with [`one_spelling`].
fn well_named(rel: &Path) -> bool {
    plain(rel) && rel.components().all(|c| one_spelling(&c.as_os_str().to_string_lossy()))
}

/// Whether the key `k` is `parent` or inside it.
fn under(k: &str, parent: &str) -> bool {
    k == parent || (k.len() > parent.len() && k.starts_with(parent) && k.as_bytes()[parent.len()] == b'\\')
}

/// A link (a symbolic link or a junction): `symlink_metadata` says so, without following it.
fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// A plain file (not a folder, not a link).
fn is_plain_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
}

/// No link from `root` (itself included) down to `root\rel`.
fn no_link_on_the_way(root: &Path, rel: &Path) -> bool {
    let mut at = root.to_path_buf();
    if is_link(&at) {
        return false;
    }
    rel.components().all(|part| {
        at.push(part);
        !is_link(&at)
    })
}

/// A path to compare: no `\\?\`, `\` only, no `\` at the end, lower case.
fn norm(p: &Path) -> String {
    p.to_string_lossy().trim_start_matches(r"\\?\").replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Whether a version is one a release tag names (`1.9.8`, `1.9.9-test.2`).
fn a_version(v: &str) -> bool {
    !v.is_empty() && update::release_of_tag(&format!("v{v}")).is_some()
}

/// The first line of a folder's `VERSION`.
fn version_of(d: &Path) -> String {
    std::fs::read_to_string(d.join("VERSION")).ok().and_then(|t| t.lines().next().map(|l| l.trim().to_owned())).unwrap_or_default()
}

/// Where a folder chosen for the data, the cache or the game (`path`) is in the launcher's
/// (`dir`, canonical and [`norm`]ed): its key, or `None` outside. One that is there is compared by
/// its canonical name (short names, `\\?\` and links resolved); one that is not, by its spelling,
/// which must then be a plain one. Refused: the launcher's folder itself or one around it, a `..`,
/// and a spelling that cannot be checked.
fn keep_rel(dir: &str, path: &Path) -> Result<Option<String>, Refusal> {
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    let refuse = || Refusal::Keep(path.to_path_buf());
    // A `..` or a `.` is not taken, even where Windows would resolve it.
    if path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err(refuse());
    }
    let p = if there(path) {
        norm(&std::fs::canonicalize(path).map_err(|_| refuse())?)
    } else {
        let text = path.to_string_lossy();
        let parts_fine = path.components().all(|c| match c {
            Component::Prefix(_) | Component::RootDir => true,
            Component::Normal(n) => one_spelling(&n.to_string_lossy()),
            _ => false,
        });
        if !path.is_absolute() || text.starts_with(r"\\") || !parts_fine {
            return Err(refuse());
        }
        norm(path)
    };
    if p == dir || under(dir, &p) {
        return Err(refuse());
    }
    Ok(p.strip_prefix(dir).and_then(|r| r.strip_prefix('\\')).map(str::to_owned))
}

/// The keys of what stays: [`KEPT`], OptiScaler's and the native controls' files in `bin`
/// (`bin\dlss-*` is in [`is_kept`]).
fn kept_static() -> Vec<String> {
    let bin = Path::new("bin");
    let mut out: Vec<String> = KEPT.iter().map(|k| key(Path::new(k))).collect();
    out.push(key(&crate::nativekeys::dir(bin)));
    for name in crate::optiscaler::OPTISCALER_FILES.iter().chain(&crate::optiscaler::UNLOCKER_FILES).chain(&[crate::optiscaler::LICENSE_DIR, crate::optiscaler::MANIFEST]) {
        out.push(key(&bin.join(name)));
    }
    out
}

fn is_kept(rel: &str, kept: &[String]) -> bool {
    // An older DLSS upscaler: `bin\dlss-<version>`.
    let mut parts = rel.split('\\');
    if parts.next() == Some("bin") && parts.next().is_some_and(|p| p.starts_with("dlss-")) {
        return true;
    }
    kept.iter().any(|k| under(rel, k))
}

/// The files under `root` (from it), and the links met (not followed).
fn walk(root: &Path, from: &Path, files: &mut Vec<PathBuf>, links: &mut Vec<PathBuf>) {
    let Ok(list) = std::fs::read_dir(root.join(from)) else { return };
    for e in list.flatten() {
        let rel = from.join(e.file_name());
        match std::fs::symlink_metadata(e.path()) {
            Ok(m) if m.file_type().is_symlink() => links.push(e.path()),
            Ok(m) if m.is_dir() => walk(root, &rel, files, links),
            Ok(m) if m.is_file() => files.push(rel),
            _ => {}
        }
    }
}

/// Clancy's files in `dir`, found by reading it (the names Windows gives): each file whose key is
/// in `own` or in the shaders' folder, the launcher left out. What stays and the staging folder
/// are not entered, links are not followed, and a link where Clancy's files are is refused.
fn found(dir: &Path, from: &Path, kept: &[String], own: &BTreeSet<String>, out: &mut Vec<PathBuf>) -> Result<(), Refusal> {
    let Ok(list) = std::fs::read_dir(dir.join(from)) else { return Ok(()) };
    let exe = key(Path::new(LAUNCHER_EXE));
    for e in list.flatten() {
        let rel = from.join(e.file_name());
        let k = key(&rel);
        if k == STAGING || is_kept(&k, kept) {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
        let mine = own.contains(&k) || under(&k, OWN_DIR);
        if m.file_type().is_symlink() {
            if mine || under(OWN_DIR, &k) || own.iter().any(|o| under(o, &k)) {
                return Err(Refusal::Path(e.path()));
            }
        } else if m.is_dir() {
            found(dir, &rel, kept, own, out)?;
        } else if m.is_file() && mine && k != exe {
            out.push(rel);
        }
    }
    Ok(())
}

/// The keys of what stays, and the folders kept inside the launcher's (key, as chosen).
type Kept = (Vec<String>, Vec<(String, PathBuf)>);

/// The keys of what stays in `dir`: [`kept_static`] and the folders of `keep` inside it.
fn kept_in(dir_key: &str, keep: &[PathBuf]) -> Result<Kept, Refusal> {
    let mut kept = kept_static();
    let mut inside = Vec::new();
    for path in keep {
        if let Some(r) = keep_rel(dir_key, path)? {
            kept.push(r.clone());
            inside.push((r, path.clone()));
        }
    }
    Ok((kept, inside))
}

/// What a clean install will do, worked out before anything is touched.
#[derive(Debug, Default)]
struct Plan {
    /// The files moved to the backup (from the launcher's folder), the layer last, the launcher
    /// left out (it goes last of all).
    moves: Vec<PathBuf>,
    /// The release's files put in place (from its folder), the layer first, the launcher left out.
    placed: Vec<PathBuf>,
}

/// The plan for putting the release unpacked in `x` into `dir`, its files moved to `backup`,
/// `keep` (the data, cache and game folders chosen) staying where they are. Refused when a path on
/// the way is a link or leaves the folder, when a folder kept mixes with Clancy's files, and when
/// the release has no launcher or a name with more than one spelling.
fn plan(dir: &Path, x: &Path, backup: &Path, keep: &[PathBuf]) -> Result<Plan, Failure> {
    let refuse = |p: &Path| Failure::Refused(Refusal::Path(p.to_path_buf()));
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) || is_link(dir) {
        return Err(refuse(dir));
    }
    if dir.join(GAME_EXE).exists() {
        return Err(Refusal::GameFolder.into());
    }
    let backups = dir.join(BACKUPS);
    let named = backup.file_name().is_some_and(|n| n.to_string_lossy().starts_with("before-") && well_named(Path::new(n)));
    if backup.parent() != Some(backups.as_path()) || !named || is_link(&backups) || is_link(&dir.join(STAGING)) {
        return Err(refuse(backup));
    }
    if !x.join(LAUNCHER_EXE).is_file() {
        return Err(Failure::Undone(format!("the release has no {LAUNCHER_EXE}")));
    }
    // The versions the journal names, for the start to check the folder against.
    let (from, to) = (version_of(dir), version_of(x));
    if !a_version(&from) || !a_version(&to) {
        return Err(Failure::Undone(format!("the versions {from:?} and {to:?} are not a release's")));
    }
    // The release's files: no link among them (a zip can hold one), one spelling each.
    let (mut release, mut links) = (Vec::new(), Vec::new());
    walk(x, Path::new(""), &mut release, &mut links);
    if let Some(l) = links.first() {
        return Err(refuse(l));
    }
    if let Some(r) = release.iter().find(|r| !well_named(r)) {
        return Err(refuse(&x.join(r)));
    }
    // Clancy's names: the layout's, the release's, the last install's list (where well named).
    let mut own: BTreeSet<String> = OWN.iter().map(|o| key(Path::new(o))).collect();
    own.extend(release.iter().map(|r| key(r)));
    if let Ok(text) = std::fs::read_to_string(dir.join(FILES_LIST)) {
        own.extend(text.lines().map(|l| PathBuf::from(l.trim())).filter(|r| well_named(r)).map(|r| key(&r)));
    }
    // The folders kept: none the folder itself or around it, none with Clancy's files in it.
    let dir_key = norm(&std::fs::canonicalize(dir).map_err(|_| refuse(dir))?);
    let (kept, inside) = kept_in(&dir_key, keep)?;
    for (r, path) in inside {
        if under("bin", &r) || under(OWN_DIR, &r) || own.iter().any(|o| under(o, &r)) {
            return Err(Refusal::Keep(path).into());
        }
    }
    let mut moves = Vec::new();
    found(dir, Path::new(""), &kept, &own, &mut moves)?;
    moves.sort_by_key(|m| (key(m) == LAYER, key(m)));
    let moving: BTreeSet<String> = moves.iter().map(|m| key(m)).collect();
    // Where the release's files go: no link on the way, nothing unknown in the place.
    let exe = key(Path::new(LAUNCHER_EXE));
    let mut placed = Vec::new();
    for rel in &release {
        if !no_link_on_the_way(dir, rel) {
            return Err(refuse(&dir.join(rel)));
        }
        // What stays is not touched, not even to add a release's note to it (a folder of DLLs).
        let k = key(rel);
        let taken = there(&dir.join(rel));
        if k == exe || is_kept(&k, &kept) {
            continue;
        }
        if taken && !moving.contains(&k) {
            return Err(Failure::Undone(format!("{}: in the way", dir.join(rel).display())));
        }
        placed.push(rel.clone());
    }
    placed.sort_by_key(|r| (key(r) != LAYER, key(r)));
    Ok(Plan { moves, placed })
}

/// `from` renamed `to` on the same drive, never over a file or folder there (Windows'
/// `MoveFileExW` without its replacing flag).
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let (f, t) = (long_wide(from), long_wide(to));
    // SAFETY: two terminated paths that live through the call.
    if unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), 0) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// A path for Windows' own calls, past 260 characters too: an absolute one with `\\?\` (a network
/// one with `\\?\UNC\`), terminated.
fn long_wide(p: &Path) -> Vec<u16> {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = if s.starts_with(r"\\?\") || !p.is_absolute() {
        s
    } else if let Some(share) = s.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{share}")
    } else {
        format!(r"\\?\{s}")
    };
    crate::paths::wide(&s)
}

/// `from` moved to `to` ([`rename_new`]), the folders to it made.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    rename_new(from, to)
}

/// The folders of `rels` left empty in `root`, deepest first, `root` itself kept.
fn drop_empty(root: &Path, rels: &[PathBuf]) {
    let mut dirs: Vec<PathBuf> = rels.iter().flat_map(|r| r.ancestors().skip(1).filter(|a| !a.as_os_str().is_empty()).map(Path::to_path_buf).collect::<Vec<_>>()).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    dirs.dedup();
    for d in dirs {
        // Only an empty one goes: `remove_dir` refuses any other.
        let _ = std::fs::remove_dir(root.join(d));
    }
}

/// A staging folder put away in `into` as `staging-<n>` (never deleted here: the pruning of the
/// backups takes it later).
fn put_away_staging(dir: &Path, into: &Path) {
    let staging = dir.join(STAGING);
    if there(&staging) && !is_link(&staging) {
        let _ = std::fs::create_dir_all(into);
        let _ = rename_new(&staging, &free_name(&into.join("staging-1")));
    }
}

/// A clean install's journal: a line a step, each ended by CRLF, written before the step is made.
struct Journal(PathBuf);

// For a test: how many more journal lines can be written (none: any).
#[cfg(test)]
thread_local! {
    static WRITES_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

impl Journal {
    fn add(&self, line: &str) -> std::io::Result<()> {
        #[cfg(test)]
        if WRITES_LEFT.with(|w| match w.get() {
            Some(0) => true,
            n => {
                w.set(n.map(|n| n - 1));
                false
            }
        }) {
            return Err(std::io::Error::other("the journal cannot be written"));
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.0)?;
        f.write_all(format!("{line}\r\n").as_bytes())
    }
}

/// A journal's whole lines, when it is a plain file that starts with [`JOURNAL_HEAD`]; a last line
/// without its CRLF was cut short as it was written (its step was not made): dropped.
fn journal_lines(path: &Path) -> Option<Vec<String>> {
    match read_journal(path) {
        Read::Lines(lines) => Some(lines),
        _ => None,
    }
}

/// A journal as read: its lines; not one to trust (a folder, a link, no head, not text); or not
/// read now (a passing failure).
enum Read {
    Lines(Vec<String>),
    Invalid,
    Unread,
}

fn read_journal(path: &Path) -> Read {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Invalid,
        Err(_) => return Read::Unread,
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Read::Invalid;
    }
    let Ok(bytes) = std::fs::read(path) else { return Read::Unread };
    let Ok(text) = String::from_utf8(bytes) else { return Read::Invalid };
    let mut parts: Vec<&str> = text.split("\r\n").collect();
    parts.pop();
    if parts.first() == Some(&JOURNAL_HEAD) { Read::Lines(parts.into_iter().map(str::to_owned).collect()) } else { Read::Invalid }
}

/// A journal's `out VERSION`, in any case.
fn moved_version(lines: &[String]) -> bool {
    lines.iter().any(|l| l.strip_prefix("out ").is_some_and(|r| key(Path::new(r)) == "version"))
}

/// A journal closed: done, undone, or stranded.
fn closed(lines: &[String]) -> bool {
    lines.iter().any(|l| l == "done" || l == "undone" || l == "stranded")
}

/// What the swap does at a step, for a test: go on, fail as a rename can, or stop dead (as a
/// killed process, nothing undone). At `staged` (before the swap), a failure is a cancel.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Go,
    Fail,
    Die,
}

/// The words of a clean install stopped dead by a test.
const DIED: &str = "stopped dead";

/// The release unpacked in `x` put into `dir` in place of what is there: copied into
/// [`STAGING`] first (nothing of the folder touched), then Clancy's files moved to `backup`
/// (`backups\before-*`, `-2` added where one of that name is there), the release's renamed into
/// place, the launcher last (renamed `.old`, as the running one can be, then the release's). What
/// stays ([`KEPT`], `keep`) is not moved and gets nothing of the release. A failure puts back what moved; the backup's name and the files moved.
#[cfg(test)]
pub fn replace(dir: &Path, x: &Path, backup: &Path, keep: &[PathBuf], copy: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>) -> Result<Done, Failure> {
    replace_with(dir, x, backup, keep, copy, &mut |_| Step::Go)
}

fn replace_with(dir: &Path, x: &Path, backup: &Path, keep: &[PathBuf], copy: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>, step: &mut dyn FnMut(&str) -> Step) -> Result<Done, Failure> {
    let plan = plan(dir, x, backup, keep)?;
    let backup = free_name(backup);
    let staging = dir.join(STAGING);
    let exe = dir.join(LAUNCHER_EXE);
    let old = update::old_path(&exe);
    // The release copied beside, on the same drive: a full disk stops here, with nothing moved.
    let journal = Journal(backup.join(JOURNAL));
    let mut copied: Vec<PathBuf> = Vec::new();
    let staged = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(dir.join(BACKUPS))?;
        std::fs::create_dir(&backup)?;
        journal.add(&format!("{JOURNAL_HEAD}\r\nfrom {}\r\nto {}\r\nstage", version_of(dir), version_of(x)))?;
        // One left by a launcher that died before its start put it away: put away now.
        put_away_staging(dir, &backup);
        for rel in plan.placed.iter().map(PathBuf::as_path).chain([Path::new(LAUNCHER_EXE)]) {
            let to = staging.join(rel);
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p)?;
            }
            copied.push(rel.to_path_buf());
            copy(&x.join(rel), &to)?;
        }
        // The launcher here copied into the backup (it is renamed, not moved, below), and a
        // `.old` left by an update put there too (the rename to it must not write over one).
        if exe.is_file() {
            std::fs::copy(&exe, backup.join(LAUNCHER_EXE))?;
        }
        if there(&old) {
            rename_new(&old, &free_name(&backup.join(format!("{LAUNCHER_EXE}.old"))))?;
        }
        journal.add("staged")
    })();
    // The last moment to cancel: the swap begins after it.
    let staged = match staged.as_ref().map(|_| step("staged")) {
        Ok(Step::Die) => return Err(Failure::Undone(DIED.into())),
        Ok(Step::Fail) => Err(std::io::Error::other("cancelled")),
        _ => staged,
    };
    if let Err(e) = staged {
        // Nothing moved yet: what this run copied goes (only that), the backup closed.
        for rel in &copied {
            let _ = std::fs::remove_file(staging.join(rel));
        }
        drop_empty(&staging, &copied);
        let _ = std::fs::remove_dir(&staging);
        let _ = journal.add("undone");
        return Err(if e.to_string() == "cancelled" { Failure::Cancelled } else { Failure::Undone(format!("{}: {e}", staging.display())) });
    }
    // The swap: renames only, each written down before it is made.
    let mut swap = |line: String, from: &Path, to: &Path| -> Result<(), Failure> {
        let made = match step(&line) {
            Step::Die => return Err(Failure::Undone(DIED.into())),
            Step::Fail => Err(std::io::Error::other("failed")),
            Step::Go => journal.add(&line).and_then(|()| move_file(from, to)),
        };
        made.map_err(|e| {
            let error = format!("{}: {e}", from.display());
            match settle(dir, &backup).0 {
                Outcome::Undone => Failure::Undone(error),
                outcome => {
                    // A journal it could not trust: left as it is, marked (the player is told now).
                    if outcome == Outcome::Left {
                        strand(&backup);
                    }
                    Failure::Stranded(error, backup.clone())
                }
            }
        })
    };
    for rel in &plan.moves {
        swap(format!("out {}", rel.display()), &dir.join(rel), &backup.join(rel))?;
    }
    for rel in &plan.placed {
        swap(format!("in {}", rel.display()), &staging.join(rel), &dir.join(rel))?;
    }
    if there(&exe) {
        swap("exe-old".to_owned(), &exe, &old)?;
    }
    swap(format!("in {LAUNCHER_EXE}"), &staging.join(LAUNCHER_EXE), &exe)?;
    if step("placed") == Step::Die {
        return Err(Failure::Undone(DIED.into()));
    }
    let _ = journal.add("placed");
    // Done: the staging folder (empty) and the folders the old files left empty go, the release's
    // files are noted, the journal closed, and the oldest backups beyond the last two pruned.
    drop_empty(&staging, &plan.placed);
    let _ = std::fs::remove_dir(&staging);
    put_away_staging(dir, &backup);
    drop_empty(dir, &plan.moves);
    note_files(dir, x, false);
    let _ = journal.add("done");
    prune(dir, &backup);
    Ok(Done { moved: plan.moves.len(), backup })
}

/// A journal's step undone ("in", "out", the launcher's `.old`), or one with nothing to do.
enum Undo {
    In(PathBuf),
    Out(PathBuf),
    ExeOld,
}

/// Whether a journal of `backup` can be trusted for `dir`, and its steps: its head; its versions
/// a release's, and the folder at one of them (or between them, `VERSION` moved out); every line
/// one a clean install writes; every file named well named, not one that stays (`kept`), a plain
/// file where it is, with no link on its way in the folder, the backup or the staging folder.
fn trusted(dir: &Path, backup: &Path, lines: &[String], kept: &[String]) -> Result<Vec<(usize, Undo)>, String> {
    let field = |name: &str| lines.iter().find_map(|l| l.strip_prefix(name)).unwrap_or_default().to_owned();
    let (from, to) = (field("from "), field("to "));
    if !a_version(&from) || !a_version(&to) {
        return Err(format!("versions {from:?} and {to:?}"));
    }
    let staging = dir.join(STAGING);
    for root in [dir, backup, staging.as_path()] {
        if is_link(root) {
            return Err(format!("{} is a link", root.display()));
        }
    }
    let mut steps = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let file = |rel: &str| -> Result<PathBuf, String> {
            let rel = PathBuf::from(rel);
            let fine = well_named(&rel) && !is_kept(&key(&rel), kept) && [dir, backup, staging.as_path()].iter().all(|root| no_link_on_the_way(root, &rel));
            if fine { Ok(rel) } else { Err(format!("line {n}: {line}")) }
        };
        if let Some(rel) = line.strip_prefix("in ") {
            let rel = file(rel)?;
            if there(&dir.join(&rel)) && !is_plain_file(&dir.join(&rel)) {
                return Err(format!("line {n}: {line}"));
            }
            steps.push((n, Undo::In(rel)));
        } else if let Some(rel) = line.strip_prefix("out ") {
            let rel = file(rel)?;
            if there(&backup.join(&rel)) && !is_plain_file(&backup.join(&rel)) {
                return Err(format!("line {n}: {line}"));
            }
            steps.push((n, Undo::Out(rel)));
        } else if line == "exe-old" {
            steps.push((n, Undo::ExeOld));
        } else if let Some(b) = line.strip_prefix("back ") {
            let step = b.parse::<usize>().ok().filter(|&b| b < n).map(|b| lines[b].as_str());
            if !step.is_some_and(|l| l.starts_with("in ") || l.starts_with("out ") || l == "exe-old") {
                return Err(format!("line {n}: {line}"));
            }
        } else if !(n == 0 || line.starts_with("from ") || line.starts_with("to ") || ["stage", "staged", "placed", "recover"].contains(&line.as_str())) {
            return Err(format!("line {n}: {line}"));
        }
    }
    // The folder's version: the one before, the release's, or none with VERSION moved out.
    let here = version_of(dir);
    let between = here.is_empty() && moved_version(lines) && version_of(backup) == from;
    if here != from && here != to && !between {
        return Err(format!("the folder's VERSION {here:?} is neither {from} nor {to}"));
    }
    Ok(steps)
}

/// The swap of `backup`'s journal settled, the lock held by the caller: finished when every file
/// was in place (the release's launcher among them), else undone from its last step back. Nothing
/// is deleted, nothing that stays is touched; a journal that cannot be trusted or written leaves
/// everything as it is. Whether the launcher in the folder was taken back.
fn settle(dir: &Path, backup: &Path) -> (Outcome, bool) {
    let journal = Journal(backup.join(JOURNAL));
    let lines = match read_journal(&journal.0) {
        Read::Lines(lines) => lines,
        Read::Invalid => return (Outcome::Left, false),
        Read::Unread => return (Outcome::Retry, false),
    };
    let Ok(dir_key) = std::fs::canonicalize(dir).map(|d| norm(&d)) else { return (Outcome::Retry, false) };
    // The folders `launcher.ini` chooses, where they can be checked now (a network drive off is
    // not): a journal of a clean install never names them, and their default places stay anyway.
    let mut kept = kept_static();
    kept.extend(keep_of(dir).iter().filter_map(|p| keep_rel(&dir_key, p).ok().flatten()));
    let steps = match trusted(dir, backup, &lines, &kept) {
        Ok(steps) => steps,
        Err(_) => return (Outcome::Left, false),
    };
    // A journal that cannot be written now is not acted on (each step undone must be written).
    if journal.add("recover").is_err() {
        return (Outcome::Retry, false);
    }
    if placed(dir, &lines) {
        return (finish(dir, backup, &lines), false);
    }
    let (stuck, relaunch) = undo(dir, backup, &journal, &lines, &steps);
    if stuck {
        strand(backup);
        return (Outcome::Stranded, relaunch);
    }
    let _ = journal.add("undone");
    (Outcome::Undone, relaunch)
}

/// Whether every file was in place when the install was cut short: its journal says so, or the
/// release's launcher went in (its step written and not undone, the file there and out of the
/// staging folder) with the folder at the release's version.
fn placed(dir: &Path, lines: &[String]) -> bool {
    if lines.iter().any(|l| l == "placed") {
        return true;
    }
    let exe_in = format!("in {LAUNCHER_EXE}");
    let Some(n) = lines.iter().position(|l| *l == exe_in) else { return false };
    let undone = lines.iter().any(|l| l.strip_prefix("back ").and_then(|b| b.parse::<usize>().ok()) == Some(n));
    let to = lines.iter().find_map(|l| l.strip_prefix("to ")).unwrap_or_default();
    let here = version_of(dir);
    let at_release = here == to || (here.is_empty() && moved_version(lines));
    !undone && at_release && is_plain_file(&dir.join(LAUNCHER_EXE)) && !there(&dir.join(STAGING).join(LAUNCHER_EXE))
}

/// The steps of a journal undone from the last back (each one written down as it is undone; one
/// that cannot be, or cannot be written, stops it all), the staging folder put away. Whether it
/// stopped short, and whether the launcher in the folder was taken back.
fn undo(dir: &Path, backup: &Path, journal: &Journal, lines: &[String], steps: &[(usize, Undo)]) -> (bool, bool) {
    let staging = dir.join(STAGING);
    let exe = dir.join(LAUNCHER_EXE);
    let back: BTreeSet<usize> = lines.iter().filter_map(|l| l.strip_prefix("back ")?.parse().ok()).collect();
    let exe_key = key(Path::new(LAUNCHER_EXE));
    let (mut stuck, mut relaunch) = (false, false);
    for (n, undo) in steps.iter().rev() {
        if back.contains(n) {
            continue;
        }
        let undone = match undo {
            Undo::In(rel) => match (there(&dir.join(rel)), there(&staging.join(rel))) {
                (true, false) => {
                    let ok = move_file(&dir.join(rel), &staging.join(rel)).is_ok();
                    relaunch |= ok && key(rel) == exe_key;
                    ok
                }
                // Never put in place, or taken back already.
                (false, _) => true,
                (true, true) => false,
            },
            Undo::ExeOld => {
                let old = update::old_path(&exe);
                match (there(&exe), there(&old)) {
                    (false, true) => rename_new(&old, &exe).is_ok(),
                    (true, _) => true,
                    (false, false) => false,
                }
            }
            Undo::Out(rel) => match (there(&backup.join(rel)), there(&dir.join(rel))) {
                (true, false) => move_file(&backup.join(rel), &dir.join(rel)).is_ok(),
                // Never moved, or back already.
                (false, true) => true,
                _ => false,
            },
        };
        // A step undone that cannot be written down stops it all here.
        if !undone || journal.add(&format!("back {n}")).is_err() {
            stuck = true;
            break;
        }
    }
    put_away_staging(dir, backup);
    (stuck, relaunch)
}

/// A backup marked: its journal closed as stranded, and the note in it (the player told).
fn strand(backup: &Path) {
    let _ = Journal(backup.join(JOURNAL)).add("stranded");
    let _ = std::fs::write(backup.join(STRANDED), "A clean install of Clancy was cut short or undone, and these files could not go back (or its journal could not be trusted).\r\nCopy them back into the launcher's folder (the folder above backups).\r\n");
}

/// The data, cache and game folders `launcher.ini` chooses, kept where they are inside.
fn keep_of(dir: &Path) -> Vec<PathBuf> {
    let s = crate::settings::Settings::load(&dir.join("launcher.ini"));
    vec![crate::paths::data_dir(dir, s.get("data_dir")), crate::paths::cache_dir(dir, s.get("cache_dir")), PathBuf::from(s.get("game_dir").trim())]
}

/// A clean install that had put every file in place when it was cut short, finished: the staging
/// folder put away, the list of the release's files written (well-named ones), the version of
/// before kept for "Back to", the journal closed. Nothing is deleted.
fn finish(dir: &Path, backup: &Path, lines: &[String]) -> Outcome {
    let journal = Journal(backup.join(JOURNAL));
    put_away_staging(dir, backup);
    let mut placed: Vec<PathBuf> = lines.iter().filter_map(|l| l.strip_prefix("in ")).map(PathBuf::from).filter(|r| well_named(r)).collect();
    placed.sort_by_key(|r| key(r));
    placed.dedup_by_key(|r| key(r));
    let _ = std::fs::write(dir.join(FILES_LIST), placed.iter().map(|f| format!("{}\r\n", f.display())).collect::<String>());
    let field = |name: &str| lines.iter().find_map(|l| l.strip_prefix(name)).map(str::trim).unwrap_or_default().to_owned();
    let (from, to) = (field("from "), field("to "));
    // Only into choices read as they are (never the defaults over a file not read).
    let ini = dir.join("launcher.ini");
    if a_version(&from)
        && from != to
        && let Ok(text) = std::fs::read_to_string(&ini)
    {
        let mut s = crate::settings::Settings::parse(&text);
        s.set("prev_version", from.as_str());
        let _ = s.save(&ini);
    }
    let _ = journal.add("done");
    Outcome::Finished
}

/// At the launcher's start, before anything else reads the folder: the lock taken (another
/// launcher holding it: nothing looked at, said); each clean install cut short (an open journal in
/// `backups\before-*`) finished when every file was in place, else undone; a journal stranded and
/// not yet told of, told (once); a staging folder left put away in `backups`. Nothing deleted.
pub fn recover(dir: &Path) -> Vec<Recovered> {
    let backups = dir.join(BACKUPS);
    if is_link(&backups) || !backups.is_dir() {
        return Vec::new();
    }
    let _lock = match Lock::take(dir) {
        Ok(lock) => lock,
        Err(Failure::Refused(Refusal::Busy)) => return vec![Recovered { backup: backups, outcome: Outcome::Busy, relaunch: false }],
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    // Read again, the lock held.
    let mut open: Vec<PathBuf> = std::fs::read_dir(&backups)
        .map(|list| list.flatten().map(|e| e.path()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("before-")))
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()))
        .filter(|p| there(&p.join(JOURNAL)) && !p.join(STRANDED).exists())
        .collect();
    open.sort();
    for backup in open {
        match read_journal(&backup.join(JOURNAL)) {
            Read::Lines(lines) if lines.iter().any(|l| l == "stranded") => {
                // Stranded and not told yet (its mark could not be written): told now.
                strand(&backup);
                out.push(Recovered { backup, outcome: Outcome::Stranded, relaunch: false });
            }
            Read::Lines(lines) if closed(&lines) => {}
            // Not read now: said, and tried again at the next start.
            Read::Unread => out.push(Recovered { backup, outcome: Outcome::Retry, relaunch: false }),
            _ => {
                let (outcome, relaunch) = settle(dir, &backup);
                if outcome == Outcome::Left {
                    // Not trusted: left as it is, marked so that it is said once.
                    strand(&backup);
                }
                out.push(Recovered { backup, outcome, relaunch });
            }
        }
    }
    // A staging folder with no open journal: put away in `backups`, for the pruning (not while a
    // journal left as it was may own it).
    if !out.iter().any(|r| matches!(r.outcome, Outcome::Left | Outcome::Retry)) {
        put_away_staging(dir, &backups);
    }
    out
}

/// Whether the process `pid` runs.
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened for a query, closed once; a sized out value.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

/// Whether `name` is the download's folder of a clean install or an update of a process that runs
/// no more: `clancy-clean-<version>-<pid>` or `clancy-update-<version>-<pid>` exactly.
fn stale_work(name: &str, alive: &dyn Fn(u32) -> bool) -> bool {
    let Some(rest) = name.strip_prefix("clancy-clean-").or_else(|| name.strip_prefix("clancy-update-")) else { return false };
    let Some((version, pid)) = rest.rsplit_once('-') else { return false };
    let Ok(n) = pid.parse::<u32>() else { return false };
    n.to_string() == pid && a_version(version) && n != std::process::id() && !alive(n)
}

/// At the start: the download folders in the temporary folder (`temp`) that launchers which ended
/// left behind, deleted; only those (never anything in the player's folders).
pub fn sweep_temp(temp: &Path) {
    let Ok(list) = std::fs::read_dir(temp) else { return };
    for e in list.flatten() {
        let real_dir = std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        if real_dir && stale_work(&e.file_name().to_string_lossy(), &pid_alive) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The lock of a clean install or an update of a folder: `backups\.clean.lock` held open with no
/// sharing (another open of it fails with a sharing violation), let go when this is dropped or its
/// process ends.
pub struct Lock {
    _file: std::fs::File,
}

/// Windows' "the file is used by another process".
const SHARING_VIOLATION: i32 = 32;

impl Lock {
    pub fn take(dir: &Path) -> Result<Lock, Failure> {
        use std::os::windows::fs::OpenOptionsExt;
        let backups = dir.join(BACKUPS);
        if is_link(&backups) || is_link(&backups.join(LOCK)) {
            return Err(Refusal::Path(backups).into());
        }
        std::fs::create_dir_all(&backups).map_err(|e| Failure::Undone(format!("{}: {e}", backups.display())))?;
        match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(backups.join(LOCK)) {
            Ok(file) => Ok(Lock { _file: file }),
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Err(Refusal::Busy.into()),
            Err(e) => Err(Failure::Undone(format!("{}: {e}", backups.join(LOCK).display()))),
        }
    }
}

/// Whether a clean install or an update of this folder holds its lock: PLAY, the update and the
/// other downloads wait for it.
pub fn locked(dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.join(BACKUPS).join(LOCK)).is_err_and(|e| e.raw_os_error() == Some(SHARING_VIOLATION))
}

/// The release's files (unpacked in `x`) written down in `dir`'s [`FILES_LIST`], so that a
/// later clean install moves exactly them; with `merge` (an update over the folder, which leaves
/// the older files), the ones of the list before that are still there too. Best effort: without
/// the list, a clean install moves the layout's files and the release's.
pub fn note_files(dir: &Path, x: &Path, merge: bool) {
    let (mut files, mut links) = (Vec::new(), Vec::new());
    walk(x, Path::new(""), &mut files, &mut links);
    if merge && let Ok(text) = std::fs::read_to_string(dir.join(FILES_LIST)) {
        files.extend(text.lines().map(|l| PathBuf::from(l.trim())).filter(|r| well_named(r) && dir.join(r).is_file()));
    }
    files.sort_by_key(|f| key(f));
    files.dedup_by_key(|f| key(f));
    let text: String = files.iter().map(|f| format!("{}\r\n", f.display())).collect();
    let _ = std::fs::write(dir.join(FILES_LIST), text);
}

/// The time in a backup's name (`yyyymmdd-hhmmss`, the last one in it), for its order.
fn stamp_of(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    let is_stamp = |w: &[char]| w.iter().enumerate().all(|(i, ch)| if i == 8 { *ch == '-' } else { ch.is_ascii_digit() });
    c.windows(15).rev().find(|w| is_stamp(w)).map(|w| w.iter().collect()).unwrap_or_default()
}

/// The backups of clean installs beyond [`KEEP_BACKUPS`] deleted, after one that worked: kept,
/// `current` and the newest other one that worked (`done`); deleted, the older ones that worked or
/// were undone, and staging folders put away in `backups`. Never one marked [`STRANDED`], one
/// whose journal is open or cannot be read.
fn prune(dir: &Path, current: &Path) {
    let backups = dir.join(BACKUPS);
    let Ok(list) = std::fs::read_dir(&backups) else { return };
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    let mut old: Vec<(PathBuf, bool)> = Vec::new();
    for p in list.flatten().map(|e| e.path()) {
        if !real_dir(&p) || p == current {
            continue;
        }
        if name(&p).starts_with("staging-") {
            let _ = std::fs::remove_dir_all(&p);
            continue;
        }
        if !name(&p).starts_with("before-") || p.join(STRANDED).exists() {
            continue;
        }
        match journal_lines(&p.join(JOURNAL)) {
            Some(lines) if lines.iter().any(|l| l == "done") => old.push((p, true)),
            Some(lines) if lines.iter().any(|l| l == "undone") => old.push((p, false)),
            _ => {}
        }
    }
    old.sort_by_key(|(p, _)| std::cmp::Reverse(stamp_of(&name(p))));
    let mut worked = 0;
    for (p, done) in old {
        if done && worked < KEEP_BACKUPS.saturating_sub(1) {
            worked += 1;
            continue;
        }
        let _ = std::fs::remove_dir_all(p);
    }
}

/// The free bytes for this user on the drive of `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let w = crate::paths::wide_path(path);
    let mut free = 0u64;
    // SAFETY: a terminated path, a sized out value, the other two not asked.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Whether two paths are on the same drive (their volumes' roots, any case).
pub fn same_drive(a: &Path, b: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    let root = |p: &Path| {
        let w = crate::paths::wide_path(p);
        let mut buf = vec![0u16; 1024];
        // SAFETY: a terminated path and a buffer of the length given.
        let ok = unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } != 0;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        ok.then(|| String::from_utf16_lossy(&buf[..len]).to_lowercase())
    };
    matches!((root(a), root(b)), (Some(x), Some(y)) if x == y)
}

/// The bytes more needed than there are free (0: enough), and whether the launcher's drive is the
/// short one. The temporary folder holds the zip and its files; the launcher's folder gets them
/// again in its staging folder (the old ones move on the same drive, which takes no room); each
/// with [`ROOM_MARGIN`]. On one drive, all of it there.
pub fn room_short(free_temp: Option<u64>, free_dir: Option<u64>, same: bool, zip: u64, unpacked: u64) -> (u64, bool) {
    let temp_need = zip + unpacked + ROOM_MARGIN;
    let dir_need = unpacked + ROOM_MARGIN;
    // A drive whose free space could not be read is not held against the install.
    let short = |free: Option<u64>, need: u64| free.map_or(0, |f| need.saturating_sub(f));
    if same {
        (short(free_dir.or(free_temp), temp_need + unpacked), true)
    } else {
        let t = short(free_temp, temp_need);
        if t > 0 { (t, false) } else { (short(free_dir, dir_need), true) }
    }
}

/// The bytes of the files under `x`.
fn size_of(x: &Path) -> u64 {
    let (mut files, mut links) = (Vec::new(), Vec::new());
    walk(x, Path::new(""), &mut files, &mut links);
    files.iter().filter_map(|f| std::fs::metadata(x.join(f)).ok()).map(|m| m.len()).sum()
}

/// What a clean install is told of this PC: whether the game runs (asked again before anything
/// moves, the download taking a while), the free bytes on a drive, whether two paths share one.
pub struct Checks<'a> {
    pub game_running: &'a dyn Fn() -> bool,
    pub free: &'a dyn Fn(&Path) -> Option<u64>,
    pub same_drive: &'a dyn Fn(&Path, &Path) -> bool,
}

/// The download's folder of a clean install: of this process (two launchers do not share it).
pub fn work_dir(release: &Release) -> PathBuf {
    std::env::temp_dir().join(format!("clancy-clean-{}-{}", release.version_text(), std::process::id()))
}

/// A clean install of `release` into the launcher's folder: refused (nothing touched) in a
/// source tree, with this folder's game running, a launcher folder that is the game's or in it,
/// another clean install under way, too little room or a link on the way; then, the folder locked
/// ([`LOCK`]), the zip from `source`, checked (SHA-256, `VERSION`, `bin\clancy.exe`) in `work`
/// before the folder is touched, and [`replace`]d in, this version's files going to `backup`.
/// `keep`: the data, cache and game folders (kept where they are inside). `control`: cancelled
/// (heeded until the swap begins: nothing of the folder touched), told when the swap begins.
#[allow(clippy::too_many_arguments)]
pub fn install(root: &Root, release: &Release, backup: &Path, keep: &[PathBuf], game: Option<&Path>, source: &dyn Source, work: &Path, checks: &Checks, size: Option<u64>, progress: &Progress, control: &Control) -> Result<Done, Failure> {
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    if !root.packaged {
        return Err(Refusal::NotPackaged.into());
    }
    if (checks.game_running)() {
        return Err(Refusal::GameRunning.into());
    }
    // The game's folder is the launcher's or around it (inside it, it is kept instead).
    let real = |p: &Path| std::fs::canonicalize(p).map_or_else(|_| norm(p), |c| norm(&c));
    let in_game = game.is_some_and(|g| {
        let (g, d) = (real(g), real(&root.dir));
        !g.is_empty() && (g == d || under(&d, &g))
    });
    if in_game || root.dir.join(GAME_EXE).exists() {
        return Err(Refusal::GameFolder.into());
    }
    let _lock = Lock::take(&root.dir)?;
    let zip = size.unwrap_or(ZIP_GUESS);
    // The download's folder is made later: its parent's drive is the one asked.
    let temp = work.parent().unwrap_or(work);
    let room = |unpacked: u64| -> Result<(), Refusal> {
        let same = (checks.same_drive)(temp, &root.dir);
        let (short, at_dir) = room_short((checks.free)(temp), (checks.free)(&root.dir), same, zip, unpacked);
        if short > 0 {
            return Err(Refusal::Space(short, if at_dir { root.dir.clone() } else { temp.to_path_buf() }));
        }
        Ok(())
    };
    // Before the download, the files guessed at three times the zip.
    room(zip * 3)?;
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).map_err(|e| Failure::Undone(format!("{}: {e}", work.display())))?;
    let result = (|| {
        let x = update::fetch(source, release, work, &say).map_err(|e| Failure::Undone(format!("{e:#}")))?;
        if control.cancelled() {
            return Err(Failure::Cancelled);
        }
        room(size_of(&x))?;
        if (checks.game_running)() {
            return Err(Refusal::GameRunning.into());
        }
        say("copy".into());
        // Cancelled up to the swap; from it on, the window holds its close.
        let mut step = |line: &str| {
            if line == "staged" {
                if control.cancelled() {
                    return Step::Fail;
                }
                control.swapping.store(true, Ordering::SeqCst);
            }
            Step::Go
        };
        replace_with(&root.dir, &x, backup, keep, &mut |from, to| std::fs::copy(from, to).map(|_| ()), &mut step)
    })();
    let _ = std::fs::remove_dir_all(work);
    result
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A folder of its own under the temporary one, empty.
    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-launcher-clean-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// The DLSS INT8 package is the launcher's download, never a release's file: its folder stays by name.
    #[test]
    fn the_dlss_int8_package_stays_by_name() {
        let kept = kept_static();
        assert!(kept.iter().any(|k| k == r"bin\dlss-int8"), "{kept:?}");
        assert!(is_kept(r"bin\dlss-int8\dlssg_sm86\sr\nvngx_dlss.dll", &kept));
        assert!(is_kept(&key(Path::new(r"bin\dlss-int8\dlss-int8-installed.txt")), &kept));
    }

    fn read(root: &Path, rel: &str) -> Option<String> {
        std::fs::read_to_string(root.join(rel)).ok()
    }

    /// What the player has, which no install touches: (path, contents).
    const MINE: [(&str, &str); 26] = [
        (r"data\title\saves\slot1.sav", "save"),
        (r"cache\pipelines.bin", "cache"),
        (r"logs\play.log", "log"),
        (r"backups\saves-20261201-000000\slot1.sav", "old save"),
        (r"mods\a.asi", "mod"),
        (r"bin\mods\b.asi", "bin mod"),
        ("launcher.ini", "game_dir = D:\\Game\r\n"),
        (r"bin\D3D12\D3D12Core.dll", "agility"),
        (r"bin\fsr\amd_fidelityfx_loader_dx12.dll", "fsr"),
        (r"bin\dlss\nvngx_dlss.dll", "dlss"),
        (r"bin\dlss-3.7.20\nvngx_dlss.dll", "older dlss"),
        (r"bin\xess\libxess_fg.dll", "xess"),
        (r"bin\streamline\sl.interposer.dll", "streamline"),
        (r"bin\sdl\SDL3.dll", "sdl"),
        (r"bin\dxgi.dll", "optiscaler"),
        (r"bin\OptiScaler.ini", "optiscaler ini"),
        (r"bin\winmm.dll", "unlocker"),
        (r"bin\optiscaler-installed.txt", "manifest"),
        (r"bin\optiscaler-licenses\LICENSE.txt", "licence"),
        // The DLSS INT8 package the launcher downloaded, with what clancy.exe and the package wrote there.
        (r"bin\dlss-int8\dlssg_sm86.dll", "int8 proxy"),
        (r"bin\dlss-int8\dlssg_sm86.ini", "int8 settings"),
        (r"bin\dlss-int8\dlssg_sm86\logs\dlssg_sm86.log", "int8 log"),
        // Not known to be Clancy's: stays where it is.
        ("my notes.txt", "notes"),
        (r"bin\someone-else.dll", "foreign"),
        (r"chosen saves\title\x.sav", "chosen data folder"),
        (r"game\maps.rpf", "game"),
    ];

    /// A launcher folder with v1.9.9 in it (a file only it has, written in its list) and what the
    /// player has; `x`, the release v1.9.8 unpacked. The folder, `x` and the backup to use.
    fn setup(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let t = temp(name);
        let (dir, x) = (t.join("Clancy"), t.join("x"));
        for (rel, text) in [
            (LAUNCHER_EXE, "launcher 1.9.9"),
            ("VERSION", "1.9.9"),
            ("LICENSE", "gpl"),
            ("README.txt", "readme 1.9.9"),
            (r"bin\clancy.exe", "clancy 1.9.9"),
            (r"bin\shader-replace\a.dxil", "shader a"),
            (r"bin\only-new.dll", "only in 1.9.9"),
            (r"bin\D3D12\WHAT-GOES-HERE.txt", "note 1.9.9"),
        ] {
            put(&dir, rel, text);
        }
        put(&dir, FILES_LIST, "Clancy Launcher.exe\r\nVERSION\r\nLICENSE\r\nREADME.txt\r\nbin\\clancy.exe\r\nbin\\only-new.dll\r\nbin\\shader-replace\\a.dxil\r\n");
        for (rel, text) in MINE {
            put(&dir, rel, text);
        }
        for (rel, text) in [
            (LAUNCHER_EXE, "launcher 1.9.8"),
            ("VERSION", "1.9.8"),
            ("LICENSE", "gpl"),
            ("README.txt", "readme 1.9.8"),
            (r"bin\clancy.exe", "clancy 1.9.8"),
            (r"bin\shader-replace\b.dxil", "shader b"),
            (r"bin\D3D12\WHAT-GOES-HERE.txt", "note 1.9.8"),
            (r"bin\fsr\WHAT-GOES-HERE.txt", "fsr note 1.9.8"),
        ] {
            put(&x, rel, text);
        }
        let backup = backup_dir(&dir, "1.9.9", "20261218-120000");
        (dir, x, backup)
    }

    /// The data folder chosen inside the launcher's, the cache, and the game's folder there too.
    fn keep(dir: &Path) -> Vec<PathBuf> {
        vec![dir.join("chosen saves"), dir.join("cache"), dir.join("game")]
    }

    fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::copy(from, to).map(|_| ())
    }

    fn mine_untouched(dir: &Path) {
        for (rel, text) in MINE {
            assert_eq!(read(dir, rel).as_deref(), Some(text), "{rel}");
        }
    }

    /// Every file under `dir` with its contents.
    fn snapshot(dir: &Path) -> Vec<(PathBuf, String)> {
        let (mut files, mut links) = (Vec::new(), Vec::new());
        walk(dir, Path::new(""), &mut files, &mut links);
        files.sort();
        files.into_iter().map(|f| (f.clone(), std::fs::read_to_string(dir.join(&f)).unwrap_or_default())).collect()
    }

    /// [`snapshot`] but the clean installs' own things in `backups` (their backups, a staging
    /// folder put away, the lock).
    fn folder(dir: &Path) -> Vec<(PathBuf, String)> {
        let ours = |f: &Path| {
            let k = key(f);
            k.starts_with(r"backups\before-") || k.starts_with(r"backups\staging-") || k == key(&Path::new(BACKUPS).join(LOCK))
        };
        snapshot(dir).into_iter().filter(|(f, _)| !ours(f)).collect()
    }

    fn clear(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The folder after 1.9.8 went in, as an install that was not cut short leaves it.
    fn is_the_release(dir: &Path) {
        for (rel, text) in [
            (LAUNCHER_EXE, "launcher 1.9.8"),
            ("VERSION", "1.9.8"),
            ("README.txt", "readme 1.9.8"),
            (r"bin\clancy.exe", "clancy 1.9.8"),
            (r"bin\shader-replace\b.dxil", "shader b"),
            (r"bin\D3D12\WHAT-GOES-HERE.txt", "note 1.9.9"),
        ] {
            assert_eq!(read(dir, rel).as_deref(), Some(text), "{rel}");
        }
        // A folder that stays gets nothing of the release, not even its note.
        assert!(!dir.join(r"bin\fsr\WHAT-GOES-HERE.txt").exists());
        assert!(!dir.join(r"bin\only-new.dll").exists() && !dir.join(r"bin\shader-replace\a.dxil").exists() && !dir.join(STAGING).exists());
    }

    /// A clean install stopped dead after `n` steps (as a killed launcher): the folder and the backup.
    fn cut(name: &str, n: usize) -> (PathBuf, PathBuf) {
        let (dir, x, backup) = setup(name);
        let made = Cell::new(0);
        let r = replace_with(&dir, &x, &backup, &keep(&dir), &mut copy, &mut |_| {
            made.set(made.get() + 1);
            if made.get() > n { Step::Die } else { Step::Go }
        });
        assert!(matches!(&r, Err(Failure::Undone(e)) if e == DIED), "{r:?}");
        (dir, backup)
    }

    fn outcomes(found: &[Recovered]) -> Vec<Outcome> {
        found.iter().map(|r| r.outcome).collect()
    }

    /// Going back from 1.9.9 to 1.9.8: what the player has stays as it was; Clancy's files of
    /// 1.9.9 are in the backup (moved, not deleted, the file only 1.9.9 had too), the launcher
    /// renamed `.old` with a copy in the backup; the folder has 1.9.8's files and their list.
    #[test]
    fn a_clean_install_keeps_what_is_the_players_and_moves_the_rest() {
        let (dir, x, backup) = setup("keeps");
        let done = replace(&dir, &x, &backup, &keep(&dir), &mut copy).expect("installed");
        assert_eq!(done, Done { moved: 7, backup: backup.clone() }, "VERSION, LICENSE, README, clancy.exe, the shader, the 1.9.9-only DLL, the list");
        mine_untouched(&dir);
        is_the_release(&dir);
        for (rel, text) in [("VERSION", "1.9.9"), ("README.txt", "readme 1.9.9"), (r"bin\clancy.exe", "clancy 1.9.9"), (r"bin\shader-replace\a.dxil", "shader a"), (r"bin\only-new.dll", "only in 1.9.9"), (LAUNCHER_EXE, "launcher 1.9.9")] {
            assert_eq!(read(&backup, rel).as_deref(), Some(text), "{rel} in the backup");
        }
        assert_eq!(read(&dir, &format!("{LAUNCHER_EXE}.old")).as_deref(), Some("launcher 1.9.9"));
        for (rel, _) in MINE {
            assert!(!backup.join(rel).exists(), "{rel} in the backup");
        }
        let list = read(&dir, FILES_LIST).unwrap();
        assert!(list.contains(r"bin\shader-replace\b.dxil") && !list.contains("only-new"), "{list}");
        assert!(journal_lines(&backup.join(JOURNAL)).unwrap().iter().any(|l| l == "done"));
        assert!(recover(&dir).is_empty(), "a finished install is not recovered");
        clear(&dir);
    }

    /// The file only the newer version had is not left behind when going back, and is not deleted;
    /// without a list (a folder updated before there was one), the layout's and the release's
    /// files still move, and a file nobody named stays.
    #[test]
    fn going_back_moves_the_newer_versions_own_files_out() {
        let (dir, x, backup) = setup("downgrade");
        replace(&dir, &x, &backup, &keep(&dir), &mut copy).unwrap();
        assert!(!dir.join(r"bin\only-new.dll").exists());
        assert_eq!(read(&backup, r"bin\only-new.dll").as_deref(), Some("only in 1.9.9"));
        let (dir2, x2, backup2) = setup("downgrade-nolist");
        std::fs::remove_file(dir2.join(FILES_LIST)).unwrap();
        replace(&dir2, &x2, &backup2, &keep(&dir2), &mut copy).unwrap();
        assert_eq!(read(&backup2, r"bin\clancy.exe").as_deref(), Some("clancy 1.9.9"));
        assert_eq!(read(&backup2, r"bin\shader-replace\a.dxil").as_deref(), Some("shader a"));
        assert_eq!(read(&dir2, r"bin\only-new.dll").as_deref(), Some("only in 1.9.9"), "not known to be Clancy's: stays");
        mine_untouched(&dir2);
        clear(&dir);
        clear(&dir2);
    }

    /// A full disk while the release is copied beside: nothing of the folder was touched, the
    /// backup's journal closed as undone; a rename that fails in the swap is undone, the staging
    /// folder put away in the backup (not deleted).
    #[test]
    fn a_failure_puts_everything_back() {
        let (dir, x, backup) = setup("undo");
        let before = folder(&dir);
        let calls = Cell::new(0);
        let mut failing = |from: &Path, to: &Path| {
            calls.set(calls.get() + 1);
            if calls.get() == 3 { Err(std::io::Error::other("disk full")) } else { copy(from, to) }
        };
        let failed = replace(&dir, &x, &backup, &keep(&dir), &mut failing);
        assert!(matches!(&failed, Err(Failure::Undone(e)) if e.contains("disk full")), "{failed:?}");
        assert_eq!(folder(&dir), before, "the folder is as it was");
        assert!(!dir.join(STAGING).exists());
        assert!(journal_lines(&backup.join(JOURNAL)).unwrap().iter().any(|l| l == "undone"));
        // A rename that fails halfway through the swap (the layer just moved out).
        let failed = replace_with(&dir, &x, &backup, &keep(&dir), &mut copy, &mut |line| if line.starts_with("in ") { Step::Fail } else { Step::Go });
        assert!(matches!(&failed, Err(Failure::Undone(_))), "{failed:?}");
        assert_eq!(folder(&dir), before, "the folder is as it was");
        let second = dir.join(BACKUPS).join("before-1.9.9-20261218-120000-2");
        assert_eq!(read(&second, r"staging-1\bin\clancy.exe").as_deref(), Some("clancy 1.9.8"), "the staging folder put away");
        assert!(!dir.join(STAGING).exists() && !dir.join(format!("{LAUNCHER_EXE}.old")).exists());
        clear(&dir);
    }

    /// A failure whose undoing fails too (a file cannot go back where it was): the error names the
    /// backup, which holds that file and is marked so that it is never pruned nor looked at again.
    #[test]
    fn files_that_cannot_go_back_are_left_in_the_backup_and_named() {
        let (dir, x, backup) = setup("stranded");
        let dir2 = dir.clone();
        let mut step = |line: &str| {
            if line.starts_with("in ") {
                // Something takes README.txt's place meanwhile: it cannot be moved back.
                std::fs::create_dir_all(dir2.join("README.txt").join("x")).unwrap();
                return Step::Fail;
            }
            Step::Go
        };
        match replace_with(&dir, &x, &backup, &keep(&dir), &mut copy, &mut step) {
            Err(Failure::Stranded(_, at)) => assert_eq!(at, backup),
            other => panic!("{other:?}"),
        }
        assert_eq!(read(&backup, "README.txt").as_deref(), Some("readme 1.9.9"));
        assert!(backup.join(STRANDED).is_file());
        assert_eq!(read(&dir, LAUNCHER_EXE).as_deref(), Some("launcher 1.9.9"));
        assert_eq!(read(&dir, r"bin\clancy.exe").as_deref(), Some("clancy 1.9.9"));
        assert_eq!(read(&dir, "VERSION").as_deref(), Some("1.9.9"), "the others came back");
        mine_untouched(&dir);
        // Never pruned, older than the two kept.
        for n in 1..=3 {
            put(&dir, &format!(r"backups\before-2.0.{n}-2027010{n}-000000\{JOURNAL}"), &format!("{JOURNAL_HEAD}\r\ndone\r\n"));
        }
        prune(&dir, &dir.join(BACKUPS).join("before-none"));
        assert!(backup.join(STRANDED).is_file());
        assert!(!dir.join(r"backups\before-2.0.1-20270101-000000").exists() && dir.join(r"backups\before-2.0.3-20270103-000000").exists());
        // The start does not take it up again.
        let before = snapshot(&dir);
        assert!(recover(&dir).is_empty());
        assert_eq!(snapshot(&dir).into_iter().filter(|(f, _)| key(f) != key(&Path::new(BACKUPS).join(LOCK))).collect::<Vec<_>>(), before);
        clear(&dir);
    }

    /// A launcher killed anywhere in the install (after any number of steps, the layer or the
    /// launcher maybe missing from the folder) is put right at its next start: the folder as it was,
    /// a release folder again, or, the release's launcher in place, the release; a second start
    /// finds nothing to do. The staging folder is never deleted: put away in the backup.
    #[test]
    fn a_clean_install_cut_short_anywhere_is_put_right_at_the_next_start() {
        let (dir, x, backup) = setup("cut-count");
        let steps = Cell::new(0);
        replace_with(&dir, &x, &backup, &keep(&dir), &mut copy, &mut |_| {
            steps.set(steps.get() + 1);
            Step::Go
        })
        .unwrap();
        clear(&dir);
        let total = steps.get();
        assert!(total > 10, "{total}");
        let mut no_layer = false;
        for n in 0..total {
            let (dir, backup) = cut(&format!("cut-{n}"), n);
            let before = folder(&setup(&format!("cut-{n}-ref")).0);
            no_layer |= !dir.join(r"bin\clancy.exe").exists();
            let staged: Vec<(PathBuf, String)> = snapshot(&dir.join(STAGING));
            let found = recover(&dir);
            let finished = n + 1 == total;
            assert_eq!(outcomes(&found), [if finished { Outcome::Finished } else { Outcome::Undone }], "{n}");
            assert!(!found[0].relaunch, "{n}");
            if finished {
                is_the_release(&dir);
            } else {
                assert_eq!(folder(&dir), before, "{n}: the folder as it was");
                // What was in the staging folder, and what went back to it, is in the backup.
                let away = backup.join("staging-1");
                for (f, text) in staged {
                    assert_eq!(read(&away, &f.display().to_string()).as_deref(), Some(text.as_str()), "{n}: {}", f.display());
                }
            }
            assert!(Root::at(&dir).packaged, "{n}");
            if !finished {
                mine_untouched(&dir);
            }
            let settled = snapshot(&dir);
            assert!(recover(&dir).is_empty(), "{n}: nothing left to do");
            assert_eq!(snapshot(&dir), settled, "{n}: the second start changes nothing");
            clear(&dir);
            clear(&setup(&format!("cut-{n}-ref")).0);
        }
        assert!(no_layer, "some cut left the folder without bin\\clancy.exe");
    }

    /// Cut short after every file was in place, before the journal was closed: finished at the next
    /// start, with the version of before kept for "Back to"; the staging folder put away.
    #[test]
    fn a_clean_install_cut_short_at_its_end_is_finished() {
        let (dir, x, backup) = setup("cut-end");
        replace(&dir, &x, &backup, &keep(&dir), &mut copy).unwrap();
        // As if it had died before "done": the line taken out, the staging folder still there.
        let journal = backup.join(JOURNAL);
        let text = std::fs::read_to_string(&journal).unwrap().replace("done\r\n", "");
        std::fs::write(&journal, text).unwrap();
        put(&dir, &format!(r"{STAGING}\left.txt"), "left");
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Finished]);
        is_the_release(&dir);
        assert_eq!(read(&backup, r"staging-1\left.txt").as_deref(), Some("left"));
        assert_eq!(crate::settings::Settings::load(&dir.join("launcher.ini")).get("prev_version"), "1.9.9");
        assert!(read(&dir, FILES_LIST).is_some_and(|l| l.contains(r"bin\clancy.exe")));
        assert!(recover(&dir).is_empty());
        clear(&dir);
        // Without a launcher.ini that can be read, no file of defaults is written in its place.
        let (dir, x, backup) = setup("cut-end-noini");
        replace(&dir, &x, &backup, &keep(&dir), &mut copy).unwrap();
        let journal = backup.join(JOURNAL);
        let text = std::fs::read_to_string(&journal).unwrap().replace("done\r\n", "");
        std::fs::write(&journal, text).unwrap();
        std::fs::remove_file(dir.join("launcher.ini")).unwrap();
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Finished]);
        assert!(!dir.join("launcher.ini").exists());
        clear(&dir);
    }

    /// A journal the start cannot trust leaves everything as it is, said once: no head; a step
    /// naming a file that stays, a folder, a link, a `..`, a short name or a name ending in a dot;
    /// the folder at another version. A last line without its CRLF (cut as it was written) is no
    /// step, and does not make the journal untrusted.
    #[test]
    fn a_journal_that_cannot_be_trusted_touches_nothing() {
        let away = temp("journal-away");
        let mut tried = Vec::new();
        let bad: [(&str, &str); 9] = [
            ("head", ""),
            ("kept", "in launcher.ini\r\n"),
            ("save", "in data\\title\\saves\\slot1.sav\r\n"),
            ("kept-folder", "in bin\\mods\r\n"),
            ("folder", "in bin\\shader-replace\r\n"),
            ("dots", "in ..\\outside.txt\r\n"),
            ("short", "in bin\\CLANCY~1.EXE\r\n"),
            ("dot", "out VERSION.\r\n"),
            ("link", "in bin\\linked\\x.dll\r\n"),
        ];
        for (name, line) in bad {
            let (dir, backup) = cut(&format!("journal-{name}"), 3);
            let journal = backup.join(JOURNAL);
            if name == "head" {
                let text = std::fs::read_to_string(&journal).unwrap();
                std::fs::write(&journal, text.replacen(JOURNAL_HEAD, "a journal", 1)).unwrap();
            } else {
                std::fs::OpenOptions::new().append(true).open(&journal).unwrap().write_all(line.as_bytes()).unwrap();
            }
            if name == "link" && std::os::windows::fs::symlink_dir(&away, dir.join(r"bin\linked")).is_err() {
                eprintln!("no symbolic link allowed here: the link case is not tried");
                clear(&dir);
                continue;
            }
            tried.push(name);
            let before = snapshot(&dir);
            assert_eq!(outcomes(&recover(&dir)), [Outcome::Left], "{name}");
            let marked = |s: Vec<(PathBuf, String)>| s.into_iter().filter(|(f, _)| !f.ends_with(STRANDED) && !f.ends_with(JOURNAL) && !f.ends_with(LOCK)).collect::<Vec<_>>();
            assert_eq!(marked(snapshot(&dir)), marked(before), "{name}: nothing touched");
            assert!(dir.join(STAGING).join(r"bin\clancy.exe").is_file(), "{name}: the staging folder stays");
            // Said once.
            assert!(recover(&dir).is_empty(), "{name}");
            clear(&dir);
        }
        assert!(tried.len() >= 8);
        // The folder at a version that is neither of the journal's.
        let (dir, _) = cut("journal-version", 3);
        put(&dir, "VERSION", "1.9.5");
        let before = folder(&dir);
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Left]);
        assert_eq!(folder(&dir), before);
        clear(&dir);
        // A last line cut as it was written: dropped, the rest undone.
        let (dir, backup) = cut("journal-cut-line", 3);
        std::fs::OpenOptions::new().append(true).open(backup.join(JOURNAL)).unwrap().write_all(b"in launcher.i").unwrap();
        let before = folder(&setup("journal-cut-line-ref").0);
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Undone]);
        assert_eq!(folder(&dir), before);
        clear(&dir);
        clear(&setup("journal-cut-line-ref").0);
        let _ = std::fs::remove_dir_all(&away);
    }

    /// A journal that cannot be written now is not acted on, and is tried again at the next start
    /// (a passing failure is no reason to give up); a step undone that cannot be written down stops
    /// it all there (stranded), and the start does not take it up again.
    #[test]
    fn a_journal_that_cannot_be_written_stops_the_undoing() {
        // Not written now: nothing touched, not marked, done at the next start.
        let (dir, backup) = cut("unwritable", 3);
        let before = folder(&dir);
        WRITES_LEFT.with(|w| w.set(Some(0)));
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Retry]);
        WRITES_LEFT.with(|w| w.set(None));
        assert_eq!(folder(&dir), before);
        assert!(!backup.join(STRANDED).exists() && dir.join(STAGING).exists());
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Undone]);
        assert_eq!(folder(&dir), folder(&setup("unwritable-ref").0));
        clear(&dir);
        clear(&setup("unwritable-ref").0);
        // The first step undone, its line not written: stranded, the next step not made.
        let (dir, backup) = cut("unwritable-back", 3);
        assert!(!dir.join(r"bin\only-new.dll").exists() && !dir.join(FILES_LIST).exists());
        WRITES_LEFT.with(|w| w.set(Some(1)));
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Stranded]);
        WRITES_LEFT.with(|w| w.set(None));
        assert_eq!(read(&dir, r"bin\only-new.dll").as_deref(), Some("only in 1.9.9"), "the last step out, undone");
        assert!(!dir.join(FILES_LIST).exists() && backup.join(FILES_LIST).is_file(), "the one before it, not");
        assert!(backup.join(STRANDED).is_file());
        let before = snapshot(&dir);
        assert!(recover(&dir).is_empty(), "stranded: not taken up again");
        assert_eq!(snapshot(&dir), before);
        clear(&dir);
    }

    /// Folders `launcher.ini` chooses that cannot be checked now (a network path, a short name of
    /// one that is not there) do not stop the start from undoing a journal that is good.
    #[test]
    fn folders_chosen_that_cannot_be_checked_do_not_stop_the_recovery() {
        let (dir, _) = cut("unchecked-keep", 3);
        put(&dir, "launcher.ini", "data_dir = \\\\nas\\saves\r\ncache_dir = C:\\nothing\\CHOSEN~1\r\ngame_dir = \\\\nas\\game\r\n");
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Undone]);
        let reference = setup("unchecked-keep-ref").0;
        put(&reference, "launcher.ini", &read(&dir, "launcher.ini").unwrap());
        assert_eq!(folder(&dir), folder(&reference));
        clear(&dir);
        clear(&reference);
    }

    /// A start that died while it undid (after the staging folder was put away, before "undone")
    /// is not taken for an install that finished: the release's launcher step is undone, and the
    /// folder is at the version of before. The next start ends the undoing.
    #[test]
    fn an_undoing_cut_short_is_not_taken_for_a_finished_install() {
        let (dir, x, backup) = setup("undo-cut");
        let steps = Cell::new(0);
        // Every rename made, the journal not closed ("placed" not written).
        let r = replace_with(&dir, &x, &backup, &keep(&dir), &mut copy, &mut |line| {
            steps.set(steps.get() + 1);
            if line == "placed" { Step::Die } else { Step::Go }
        });
        assert!(matches!(&r, Err(Failure::Undone(e)) if e == DIED));
        // An earlier start undid every step, then died before writing "undone".
        let journal = Journal(backup.join(JOURNAL));
        let lines = journal_lines(&journal.0).unwrap();
        let dir_key = norm(&std::fs::canonicalize(&dir).unwrap());
        let steps = trusted(&dir, &backup, &lines, &kept_in(&dir_key, &[]).unwrap().0).unwrap();
        assert_eq!(undo(&dir, &backup, &journal, &lines, &steps), (false, true));
        assert!(!placed(&dir, &journal_lines(&journal.0).unwrap()), "the launcher's step was undone");
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Undone]);
        assert_eq!(folder(&dir), folder(&setup("undo-cut-ref").0));
        assert_eq!(read(&dir, "VERSION").as_deref(), Some("1.9.9"));
        clear(&dir);
        clear(&setup("undo-cut-ref").0);
    }

    /// Only the download folders of launchers that ended are swept from the temporary folder,
    /// named exactly so; nothing else.
    #[test]
    fn only_download_folders_of_launchers_that_ended_are_swept() {
        let t = temp("sweep");
        let me = std::process::id();
        let gone = ["clancy-clean-1.9.8-4294967290", "clancy-update-1.9.9-test.2-4294967291"];
        let stay = [format!("clancy-clean-1.9.8-{me}"), "clancy-clean-1.9.8-0123".to_owned(), "clancy-clean-x-4294967290".to_owned(), "clancy-update-1.9.8".to_owned(), "clancy-deps".to_owned(), "clancy-clean-1.9.8-4294967290-x".to_owned()];
        for name in gone.iter().map(|n| n.to_string()).chain(stay.iter().cloned()) {
            put(&t, &format!(r"{name}\f"), "x");
        }
        put(&t, "clancy-update-1.9.8-4294967292", "a file, not a folder");
        sweep_temp(&t);
        for name in gone {
            assert!(!t.join(name).exists(), "{name}");
        }
        for name in &stay {
            assert!(t.join(name).join("f").is_file(), "{name}");
        }
        assert!(t.join("clancy-update-1.9.8-4294967292").is_file());
        assert!(stale_work("clancy-clean-1.9.8-77", &|_| false) && !stale_work("clancy-clean-1.9.8-77", &|_| true));
        let _ = std::fs::remove_dir_all(&t);
    }

    /// Two backups of clean installs that worked are kept, the newest by their time; the saves'
    /// backups and one with no journal are not theirs to prune; a backup of the same second gets `-2`.
    #[test]
    fn only_the_last_two_backups_are_kept() {
        let (dir, x, backup) = setup("prune");
        let closed = format!("{JOURNAL_HEAD}\r\ndone\r\n");
        for (n, stamp) in [(5, "20260101-000000"), (7, "20260301-000000"), (6, "20260201-000000")] {
            put(&dir, &format!(r"backups\before-1.9.{n}-{stamp}\{JOURNAL}"), &closed);
        }
        put(&dir, r"backups\before-1.9.1-20250101-000000\VERSION", "no journal");
        // One of the same name, made in the same second.
        put(&backup, JOURNAL, &closed);
        let done = replace(&dir, &x, &backup, &keep(&dir), &mut copy).unwrap();
        assert_eq!(done.backup.file_name().unwrap(), "before-1.9.9-20261218-120000-2");
        let mut left: Vec<String> = std::fs::read_dir(dir.join(BACKUPS)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["before-1.9.1-20250101-000000", "before-1.9.9-20261218-120000", "before-1.9.9-20261218-120000-2", "saves-20261201-000000"]);
        assert_eq!(stamp_of("before-1.9.9-test.2-20261218-120000-2"), "20261218-120000");
        clear(&dir);
    }

    /// Nothing is touched with a `..` in the folder's path, a backup outside `backups`, a link on
    /// the way (where this PC lets a test make one), or the game's executable in the folder; a list
    /// naming files outside the folder, or spelling a kept file another way (a dot or a space at an
    /// end, a short name, a stream), moves nothing of them.
    #[test]
    fn paths_out_of_the_folder_links_and_other_spellings_are_refused() {
        let (dir, x, backup) = setup("paths");
        let before = snapshot(&dir);
        let refused = |r: Result<Done, Failure>| matches!(r, Err(Failure::Refused(_)));
        assert!(refused(replace(&dir.join("..").join("Clancy"), &x, &backup, &[], &mut copy)));
        let outside = dir.parent().unwrap().join("before-elsewhere");
        assert!(refused(replace(&dir, &x, &outside, &[], &mut copy)));
        assert!(refused(replace(&dir, &x, &dir.join(BACKUPS).join("saves-1"), &[], &mut copy)));
        put(&dir, GAME_EXE, "game");
        assert!(matches!(replace(&dir, &x, &backup, &[], &mut copy), Err(Failure::Refused(Refusal::GameFolder))));
        std::fs::remove_file(dir.join(GAME_EXE)).unwrap();
        assert_eq!(snapshot(&dir), before, "nothing touched");
        // A link in place of the shaders' folder, to a folder outside.
        let away = dir.parent().unwrap().join("away");
        put(&away, "keep.txt", "outside");
        let shaders = dir.join(OWN_DIR);
        std::fs::remove_dir_all(&shaders).unwrap();
        if std::os::windows::fs::symlink_dir(&away, &shaders).is_ok() {
            let before = snapshot(&dir);
            assert!(matches!(replace(&dir, &x, &backup, &[], &mut copy), Err(Failure::Refused(Refusal::Path(p))) if p == shaders));
            assert_eq!(snapshot(&dir), before);
            assert_eq!(read(&away, "keep.txt").as_deref(), Some("outside"));
            std::fs::remove_dir(&shaders).unwrap();
        } else {
            eprintln!("no symbolic link allowed here: the link case is not tried");
        }
        // A list naming files outside the folder, and the player's files in other spellings.
        put(dir.parent().unwrap(), "outside.txt", "outside");
        let mut list = read(&dir, FILES_LIST).unwrap();
        for odd in [r"..\outside.txt", r"data.\title\saves\slot1.sav", "launcher.ini.", "launcher.ini ", r"bin\STREAM~1\sl.interposer.dll", r"bin\OPTISC~1.INI", "launcher.ini:x", r"logs \play.log", r"LOGS\PLAY.LOG", r"Bin\D3D12\D3D12Core.dll"] {
            list.push_str(&format!("{odd}\r\n"));
        }
        list.push_str(&format!("{}\r\n", dir.parent().unwrap().join("outside.txt").display()));
        put(&dir, FILES_LIST, &list);
        let done = replace(&dir, &x, &backup, &[], &mut copy).unwrap();
        assert_eq!(read(dir.parent().unwrap(), "outside.txt").as_deref(), Some("outside"));
        assert_eq!(read(&away, "keep.txt").as_deref(), Some("outside"));
        mine_untouched(&dir);
        for (rel, _) in MINE {
            assert!(!done.backup.join(rel).exists(), "{rel} moved");
        }
        clear(&dir);
    }

    /// The folders kept: one inside is kept whatever its spelling (a canonical one with `\\?\`);
    /// refused, nothing touched: the launcher's folder itself or one around it, `bin` or the
    /// shaders' folder, one holding a release's file, and a spelling that cannot be checked (a
    /// short name, a `..`, a network path) of a folder that is not there.
    #[test]
    fn folders_kept_that_mix_with_clancys_files_are_refused() {
        let (dir, x, backup) = setup("keep");
        let before = snapshot(&dir);
        let canonical = std::fs::canonicalize(dir.join("chosen saves")).unwrap();
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
        for bad in [
            dir.clone(),
            dir.parent().unwrap().to_path_buf(),
            dir.join("bin"),
            dir.join(OWN_DIR),
            dir.join(r"bin\D3D12"),
            dir.join("CHOSEN~9"),
            dir.join("nothing").join("..").join("chosen saves"),
            PathBuf::from(r"\\server\share\saves"),
            PathBuf::from(format!(r"\\?\{}", dir.join("not there").display())),
        ] {
            let r = replace(&dir, &x, &backup, std::slice::from_ref(&bad), &mut copy);
            assert!(matches!(&r, Err(Failure::Refused(Refusal::Keep(p))) if *p == bad), "{}: {r:?}", bad.display());
        }
        assert_eq!(snapshot(&dir), before, "nothing touched");
        // Inside and canonical: kept.
        put(&dir, r"chosen saves\VERSION", "a save named so");
        replace(&dir, &x, &backup, &[canonical], &mut copy).unwrap();
        assert_eq!(read(&dir, r"chosen saves\VERSION").as_deref(), Some("a save named so"));
        mine_untouched(&dir);
        clear(&dir);
    }

    /// A release made by the test: a fake zip (its bytes, its published SHA-256) that unpacks
    /// into the tree of `x`. No network, no `tar`. `cancel`: the player cancels while it downloads.
    struct Fake {
        zip: Vec<u8>,
        sha: String,
        tree: PathBuf,
        downloads: Cell<u32>,
        cancel: Option<Arc<AtomicBool>>,
    }

    impl Source for Fake {
        fn download(&self, _: &Release, to: &Path, say: &dyn Fn(String)) -> anyhow::Result<()> {
            self.downloads.set(self.downloads.get() + 1);
            if let Some(c) = &self.cancel {
                c.store(true, Ordering::SeqCst);
            }
            say("1 / 1 MB".into());
            Ok(std::fs::write(to, &self.zip)?)
        }
        fn sha256(&self, _: &Release) -> anyhow::Result<String> {
            Ok(format!("{}  Clancy-1.9.8.zip\n", self.sha))
        }
        fn unpack(&self, _: &Path, to: &Path) -> anyhow::Result<()> {
            let (mut files, mut links) = (Vec::new(), Vec::new());
            walk(&self.tree, Path::new(""), &mut files, &mut links);
            for f in files {
                std::fs::create_dir_all(to.join(&f).parent().unwrap())?;
                std::fs::copy(self.tree.join(&f), to.join(&f))?;
            }
            Ok(())
        }
    }

    fn fake(x: &Path) -> Fake {
        let zip = b"PK\x05\x06 a release".to_vec();
        let file = x.parent().unwrap().join("zip-for-sha");
        std::fs::write(&file, &zip).unwrap();
        let sha = clancy_net::sha256_file(&file).unwrap();
        Fake { zip, sha, tree: x.to_path_buf(), downloads: Cell::new(0), cancel: None }
    }

    /// The whole clean install with a release of the test's: refused before the download with the
    /// game running, too little room, a source tree, the launcher in the game's folder or another
    /// install under way; a zip whose SHA-256 or VERSION is wrong, a release without a launcher,
    /// or a cancel while it downloads, touches nothing; a good one goes in, and the lock is let go.
    #[test]
    fn a_clean_install_is_refused_and_checked_before_anything_moves() {
        let (dir, x, backup) = setup("install");
        let root = Root::at(&dir);
        assert!(root.packaged);
        let release = update::release_of_tag("v1.9.8").unwrap();
        assert!(work_dir(&release).to_string_lossy().ends_with(&format!("-{}", std::process::id())));
        let work = dir.parent().unwrap().join("tmp").join("work");
        let progress: Progress = Default::default();
        let source = fake(&x);
        let (no, yes) = (|| false, || true);
        let plenty = |_: &Path| Some(u64::MAX / 4);
        let same = |_: &Path, _: &Path| true;
        let fine = Checks { game_running: &no, free: &plenty, same_drive: &same };
        let before = folder(&dir);
        let run = |root: &Root, source: &Fake, checks: &Checks, game: Option<&Path>, control: &Control| install(root, &release, &backup, &keep(&dir), game, source, &work, checks, Some(1 << 20), &progress, control);
        let go = Control::default();
        let running = Checks { game_running: &yes, ..fine };
        assert!(matches!(run(&root, &source, &running, None, &go), Err(Failure::Refused(Refusal::GameRunning))));
        let little = |_: &Path| Some(100 << 20);
        let short = Checks { free: &little, ..fine };
        assert!(matches!(run(&root, &source, &short, None, &go), Err(Failure::Refused(Refusal::Space(n, _))) if n > 0));
        let tree = Root { packaged: false, ..root.clone() };
        assert!(matches!(run(&tree, &source, &fine, None, &go), Err(Failure::Refused(Refusal::NotPackaged))));
        assert!(matches!(run(&root, &source, &fine, Some(dir.parent().unwrap()), &go), Err(Failure::Refused(Refusal::GameFolder))));
        assert!(matches!(run(&root, &source, &fine, Some(&dir), &go), Err(Failure::Refused(Refusal::GameFolder))));
        // Another install holds the lock.
        let held = Lock::take(&dir).unwrap();
        assert!(matches!(run(&root, &source, &fine, None, &go), Err(Failure::Refused(Refusal::Busy))));
        drop(held);
        assert_eq!(source.downloads.get(), 0, "refused before the download");
        // A zip that is not the one published, a release whose VERSION is not its tag's, one
        // without its launcher.
        let wrong = Fake { sha: "0".repeat(64), ..fake(&x) };
        assert!(matches!(run(&root, &wrong, &fine, None, &go), Err(Failure::Undone(e)) if e.contains("SHA-256")));
        put(&x, "VERSION", "1.9.7");
        assert!(matches!(run(&root, &source, &fine, None, &go), Err(Failure::Undone(e)) if e.contains("VERSION")));
        put(&x, "VERSION", "1.9.8");
        std::fs::rename(x.join(LAUNCHER_EXE), x.join("launcher.bak")).unwrap();
        assert!(matches!(run(&root, &source, &fine, None, &go), Err(Failure::Undone(e)) if e.contains(LAUNCHER_EXE)));
        std::fs::rename(x.join("launcher.bak"), x.join(LAUNCHER_EXE)).unwrap();
        // Cancelled while it downloads.
        let stop = Control::default();
        let cancelling = Fake { cancel: Some(stop.cancel.clone()), ..fake(&x) };
        assert!(matches!(run(&root, &cancelling, &fine, None, &stop), Err(Failure::Cancelled)));
        assert!(!stop.is_swapping());
        assert_eq!(folder(&dir), before, "nothing touched");
        assert!(!work.exists(), "the download's folder is removed");
        assert!(!locked(&dir), "the lock let go");
        // The game's folder inside the launcher's is kept, and the good zip goes in.
        assert_eq!(run(&root, &source, &fine, Some(&dir.join("game")), &go).map(|d| d.moved).ok(), Some(7));
        assert!(go.is_swapping());
        is_the_release(&dir);
        mine_untouched(&dir);
        assert!(!work.exists() && !locked(&dir));
        clear(&dir);
    }

    /// The lock is Windows' own: a file held open with no sharing. While one holds it, another
    /// sees it taken, and the start's recovery looks at nothing; let go, it is free again.
    #[test]
    fn the_lock_is_one_at_a_time() {
        let (dir, _) = cut("lock", 3);
        let held = Lock::take(&dir).unwrap();
        assert!(locked(&dir));
        assert!(matches!(Lock::take(&dir), Err(Failure::Refused(Refusal::Busy))));
        let before = snapshot(&dir);
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Busy]);
        assert_eq!(snapshot(&dir), before, "nothing looked at");
        drop(held);
        assert!(!locked(&dir));
        assert_eq!(outcomes(&recover(&dir)), [Outcome::Undone]);
        clear(&dir);
        // A staging folder left with no journal: put away in `backups`, not deleted.
        let t = temp("lock-staging");
        put(&t, &format!(r"{BACKUPS}\saves-1\x.sav"), "save");
        put(&t, &format!(r"{STAGING}\bin\clancy.exe"), "left");
        assert!(recover(&t).is_empty());
        assert_eq!(read(&t, &format!(r"{BACKUPS}\staging-1\bin\clancy.exe")).as_deref(), Some("left"));
        assert!(!t.join(STAGING).exists());
        let _ = std::fs::remove_dir_all(&t);
    }

    /// A rename never writes over a file there, and works past 260 characters.
    #[test]
    fn a_rename_never_writes_over() {
        let t = temp("rename");
        put(&t, "a", "a");
        put(&t, "b", "b");
        assert!(rename_new(&t.join("a"), &t.join("b")).is_err());
        assert_eq!((read(&t, "a").as_deref(), read(&t, "b").as_deref()), (Some("a"), Some("b")));
        rename_new(&t.join("a"), &t.join("c")).unwrap();
        assert_eq!(read(&t, "c").as_deref(), Some("a"));
        let deep = (0..6).fold(t.clone(), |p, n| p.join(format!("{n}-a-folder-with-a-long-name-to-pass-the-old-limit-of-paths")));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("from.txt"), "deep").unwrap();
        assert!(deep.join("to.txt").to_string_lossy().len() > 260);
        rename_new(&deep.join("from.txt"), &deep.join("to.txt")).unwrap();
        assert_eq!(std::fs::read_to_string(deep.join("to.txt")).unwrap(), "deep");
        assert_eq!(String::from_utf16_lossy(&long_wide(Path::new(r"\\nas\s\x"))), "\\\\?\\UNC\\nas\\s\\x\0");
        let _ = std::fs::remove_dir_all(&t);
    }

    /// The room: the zip and its files in the temporary folder, the files again in the launcher's,
    /// a margin on each; one drive holds all of it; a drive that cannot be read is no reason.
    #[test]
    fn the_room_needed_is_the_zip_its_files_and_a_margin() {
        const MB: u64 = 1 << 20;
        let (zip, files) = (20 * MB, 60 * MB);
        let one = 20 * MB + 60 * MB + 60 * MB + ROOM_MARGIN;
        assert_eq!(room_short(Some(one), Some(one), true, zip, files), (0, true));
        assert_eq!(room_short(Some(one), Some(one - MB), true, zip, files), (MB, true));
        assert_eq!(room_short(Some(zip + files + ROOM_MARGIN), Some(files + ROOM_MARGIN), false, zip, files), (0, true));
        assert_eq!(room_short(Some(zip + files + ROOM_MARGIN - 1), Some(u64::MAX), false, zip, files), (1, false));
        assert_eq!(room_short(Some(u64::MAX), Some(files), false, zip, files), (ROOM_MARGIN, true));
        assert_eq!(room_short(None, None, false, zip, files), (0, true));
        let t = std::env::temp_dir();
        assert!(free_bytes(&t).is_some_and(|f| f > 0));
        assert!(same_drive(&t, &t.join("x")));
    }

    #[test]
    fn names_and_spellings() {
        let dir = Path::new(r"C:\Games\Clancy");
        assert_eq!(backup_dir(dir, "1.9.9-test.2", "20261218-101500"), PathBuf::from(r"C:\Games\Clancy\backups\before-1.9.9-test.2-20261218-101500"));
        assert_eq!(backup_dir(dir, r"..\x", "1"), PathBuf::from(r"C:\Games\Clancy\backups\before-..x-1"));
        let d = norm(dir);
        assert_eq!(keep_rel(&d, Path::new(r"c:\games\clancy\Data")), Ok(Some("data".to_owned())));
        assert_eq!(keep_rel(&d, Path::new(r"C:\Games\Clancy 2\data")), Ok(None));
        assert_eq!(keep_rel(&d, Path::new("")), Ok(None));
        for bad in [r"C:\Games\Clancy", r"C:\Games", r"C:\Games\CLANCY~1\data", r"C:\Games\Clancy\data.", r"C:\Games\Clancy\a\..\data", r"\\?\C:\Games\Clancy\data", r"\\nas\games\data", r"data"] {
            assert!(keep_rel(&d, Path::new(bad)).is_err(), "{bad}");
        }
        for (name, ok) in [("data", true), ("data.", false), ("data ", false), ("STREAM~1", false), ("a:b", false), ("", false)] {
            assert_eq!(one_spelling(name), ok, "{name:?}");
        }
        assert!(under(r"bin\x", "bin") && under("bin", "bin") && !under("binary", "bin") && !under("bin", r"bin\x"));
        assert!(OWN.contains(&FILES_LIST));
        assert!(crate::paths::nested(Path::new(r"\\?\C:\Games\Clancy\data"), Path::new(r"c:\games\clancy")));
        assert!(a_version("1.9.8") && a_version("1.9.9-test.2") && !a_version("") && !a_version("2026.12.06") && !a_version("x"));
    }
}
