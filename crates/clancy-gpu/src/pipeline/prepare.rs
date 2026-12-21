//! The launcher's "Prepare shaders": a preload run's progress
//! (`CLANCY_PRELOAD=1`, `super::make::preload_done`), its stop request, and
//! `clancy preload-status`, what a preload would still make.
//!
//! - Progress: `<data>\logs\prepare-progress.txt` ([`PROGRESS_FILE`], `<data>`
//!   being `CLANCY_DATA_DIR`), written whole to a temporary name and renamed
//!   over it ([`write_whole`]) about once a second ([`watch`]), and a last
//!   time with `done 1` before the run ends ([`publish_final`]). A rename that
//!   fails (the launcher reading the file at that moment) is tried again at
//!   the next tick.
//! - Stop: a file `<data>\logs\prepare-stop` ([`STOP_FILE`]) asks the run to
//!   stop. It is looked for at each tick, deleted, and the run saves what is
//!   made as at its end, giving the blobs' writer at most [`STOP_FLUSH`], and
//!   leaves with [`EXIT_STOPPED`] (`super::make::preload_stop`).
//! - Status ([`status`]): the listed creations a preload makes, and those of
//!   them without a blob on disk for this PC's card and driver under this
//!   executable, from the files alone: the list (`super::created`), the warm
//!   manifest and its stamp (`super::manifest`), the blob folder's files
//!   (`super::blobs`). The card and its driver come from DXGI alone
//!   (`crate::host::adapter_scopes`): no device is made. The pipelines a
//!   whole preload run left with no blob for good ([`note_unmade`]: left out,
//!   `warm-bad.txt`, not translated, refused, no cached blob from the driver)
//!   are written beside the manifest ([`save_unmade`]) and not counted.
//!   What it cannot see: a change of a `CLANCY_` or `VKD3D_` variable that a
//!   pipeline's description follows (part of the manifest's identity, which
//!   the stamp only repeats), or of the D3D12 runtime's modules (an Agility
//!   SDK update); both are found by the next game, which makes those
//!   pipelines again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The progress file, in the data folder's `logs`.
pub const PROGRESS_FILE: &str = "prepare-progress.txt";
/// The stop request's file, beside it.
pub const STOP_FILE: &str = "prepare-stop";
/// The exit code of a preload run stopped by [`STOP_FILE`] (not 3, `abort()`'s,
/// nor 78, a card without ray tracing).
pub const EXIT_STOPPED: i32 = 79;
/// How long a stopped run waits at most for the blobs' writer: the launcher
/// ends the process 20 s after it asks, and what is left queued is only made
/// again by a later run.
pub(crate) const STOP_FLUSH: Duration = Duration::from_secs(5);
/// How often the progress is written and the stop request looked for.
const TICK: Duration = Duration::from_secs(1);

/// What a preload run is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Starting, up to the title's first pipeline, and while the list is read and queued.
    Listing,
    /// The queue being made.
    Compiling,
    /// Leaving: the list, the manifest and the blobs still queued are written.
    Flushing,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Phase::Listing => "listing",
            Phase::Compiling => "compiling",
            Phase::Flushing => "flushing",
        }
    }
}

/// The phase from where the run is: the hold began (the title's first
/// pipeline), the list is all queued, the run is leaving.
pub(crate) fn phase(held: bool, listed: bool, leaving: bool) -> Phase {
    if leaving {
        Phase::Flushing
    } else if held && listed {
        Phase::Compiling
    } else {
        Phase::Listing
    }
}

/// A preload run's counts (`super::make::progress_now`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    /// Pipelines made (or found on disk, or answered as not made).
    pub(crate) made: u64,
    /// Those and the ones queued: grows while the list is queued.
    pub(crate) total: u64,
    /// Of `made`, those answered as not made.
    pub(crate) failed: u64,
    pub(crate) phase: Phase,
}

/// The progress file's text: `<field>\t<value>` lines in this order.
/// `stopped` is 1 only in the last write of a run a stop request ended.
pub(crate) fn progress_text(p: &Progress, done: bool, stopped: bool) -> String {
    format!(
        "made\t{}\ntotal\t{}\nphase\t{}\ndone\t{}\nfailed\t{}\nstopped\t{}\n",
        p.made,
        p.total.max(p.made),
        p.phase.word(),
        u8::from(done),
        p.failed,
        u8::from(stopped)
    )
}

/// Writes `bytes` to a temporary name beside `path` and renames it over
/// `path`: a reader finds the old file or the new one, never a part of it.
/// The temporary file is removed if anything fails.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let leaf = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy());
    let tmp = path.with_file_name(format!("{leaf}.{}.tmp", std::process::id()));
    let written = std::fs::File::create(&tmp)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// The data folder's `logs`, once a preload run watches it ([`watch`]).
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// One write at a time; set once the last one is written ([`publish_final`]),
/// after which the tick writes nothing.
static WRITING: Mutex<bool> = Mutex::new(false);
/// Whether a failed write was said (once a run).
static WRITE_SAID: AtomicBool = AtomicBool::new(false);

/// In a preload run (`CLANCY_PRELOAD=1`), before the title starts: writes the
/// first progress (`listing`) to `logs` (the data folder's), and starts the
/// thread that writes it again each [`TICK`] and looks for the stop request.
/// Nothing in any other run.
pub fn watch(logs: PathBuf) {
    if !super::make::preload_run() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&logs) {
        tracing::warn!(error = %e, folder = %logs.display(), "preload: no folder for its progress, none is written");
        return;
    }
    let dir = DIR.get_or_init(|| logs);
    tracing::info!(
        progress = %dir.join(PROGRESS_FILE).display(),
        stop = %dir.join(STOP_FILE).display(),
        "preload: its progress written about once a second, stopped by the stop file"
    );
    publish(&super::make::progress_now());
    let spawned = std::thread::Builder::new().name("clancy-prepare".into()).spawn(|| {
        loop {
            std::thread::sleep(TICK);
            if let Some(dir) = DIR.get()
                && stop_asked(dir)
            {
                super::make::preload_stop();
            }
            publish(&super::make::progress_now());
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "preload: no thread for its progress and stop request");
    }
}

/// The stop file was seen: also by a whole run that is already leaving
/// (`super::make::preload_save` then cuts its wait for the blobs' writer).
static STOP_SEEN: AtomicBool = AtomicBool::new(false);

/// Whether a stop was asked for this run ([`STOP_SEEN`]).
pub(crate) fn stop_seen() -> bool {
    STOP_SEEN.load(Ordering::Relaxed)
}

/// The listed pipelines this preload run answered as not made or got no blob
/// for, each with why ([`note_unmade`]); the first reason of a key stays.
static UNMADE: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// In a preload run: the title pipeline with `key` has no blob on disk for
/// good, for `why` (`super::make::finished`, `super::blobs` when the driver
/// gives no cached blob). Nothing for an empty key (a pipeline of ours) or in
/// another run.
pub(crate) fn note_unmade(key: &str, why: &str) {
    if key.is_empty() || !super::make::preload_run() {
        return;
    }
    UNMADE.lock().unwrap_or_else(|e| e.into_inner()).entry(key.to_owned()).or_insert_with(|| why.to_owned());
}

/// At the end of a whole preload run (not a stopped one): writes what
/// [`note_unmade`] took down beside the manifest (`super::manifest::UNMADE`),
/// replacing the last run's, so that `clancy preload-status` does not count
/// those pipelines as still to make.
pub(crate) fn save_unmade() {
    let unmade: Vec<(String, String)> =
        UNMADE.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, w)| (k.clone(), w.clone())).collect();
    match super::manifest::write_unmade(&unmade) {
        Some(Ok(())) => tracing::info!(count = unmade.len(), "preload: the pipelines left with no blob are listed for preload-status"),
        Some(Err(e)) => tracing::warn!(error = %e, "preload: the pipelines left with no blob are not listed; preload-status counts them"),
        None => {}
    }
}

/// Whether the stop file is in `dir`: then it is deleted, so that it stops
/// this run only.
fn stop_asked(dir: &Path) -> bool {
    let file = dir.join(STOP_FILE);
    if !file.exists() {
        return false;
    }
    if let Err(e) = std::fs::remove_file(&file) {
        tracing::debug!(error = %e, "preload: the stop file was not deleted");
    }
    STOP_SEEN.store(true, Ordering::Relaxed);
    true
}

/// Writes `p` as the run's progress, unless the last write is done.
fn publish(p: &Progress) {
    let Some(dir) = DIR.get() else { return };
    let last = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    if *last {
        return;
    }
    if let Err(e) = write_whole(&dir.join(PROGRESS_FILE), progress_text(p, false, false).as_bytes())
        && !WRITE_SAID.swap(true, Ordering::Relaxed)
    {
        tracing::debug!(error = %e, "preload: the progress was not written this time (tried again at the next tick)");
    }
}

/// The run's last progress, `done 1` (`stopped 1` for a stop request): tried
/// for up to a second while a reader holds the file, then no more writes.
pub(crate) fn publish_final(p: Progress, stopped: bool) {
    let Some(dir) = DIR.get() else { return };
    let mut last = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let text = progress_text(&p, true, stopped);
    for _ in 0..20 {
        if write_whole(&dir.join(PROGRESS_FILE), text.as_bytes()).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    *last = true;
}

/// `clancy preload-status`'s answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The listed creations a preload makes.
    pub total: u64,
    /// Of them, those whose blob is not on disk for this card, driver and executable.
    pub pending: u64,
    /// Why `pending` is what it is ([`Reason::word`]).
    pub reason: Reason,
    /// The blob folder looked at (its name), if any.
    pub scope: Option<String>,
    /// Records naming a shader the list's store lacks: never made, not in `total`.
    pub without_shader: u64,
    /// Of `total`, those the last whole preload run left with no blob for good
    /// (`super::manifest::UNMADE`): not in `pending`.
    pub unmade: u64,
}

/// Why `pending` is what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// No list (no game has run with this cache): nothing to make.
    NoList,
    /// Every listed pipeline has its blob, or was left with none for good by the
    /// last whole preload run.
    Ready,
    /// Some have, some have not.
    Partial,
    /// No blob folder of this card with this driver, but one of an older driver.
    NewDriver,
    /// No blob folder of this card at all.
    NewCard,
    /// The blobs were made by another executable (an update), or before the
    /// stamp existed: each pipeline is gone through again, most found on disk
    /// if the translations did not change.
    NewBuild,
    /// DXGI named no hardware card.
    NoAdapter,
    /// Under Wine the blob folder follows vkd3d-proton's build, known only with a device.
    Wine,
}

impl Reason {
    pub fn word(self) -> &'static str {
        match self {
            Reason::NoList => "no-list",
            Reason::Ready => "ready",
            Reason::Partial => "partial",
            Reason::NewDriver => "new-driver",
            Reason::NewCard => "new-card",
            Reason::NewBuild => "new-build",
            Reason::NoAdapter => "no-adapter",
            Reason::Wine => "wine",
        }
    }
}

/// The text `clancy preload-status` prints: `<field>\t<value>` lines.
pub fn status_text(s: &Status) -> String {
    format!(
        "total\t{}\npending\t{}\nreason\t{}\nscope\t{}\nwithout_shader\t{}\nunmade\t{}\n",
        s.total,
        s.pending,
        s.reason.word(),
        s.scope.as_deref().unwrap_or("-"),
        s.without_shader,
        s.unmade
    )
}

/// What a preload run with the pipelines' folder `pipelines` would still
/// make on this PC, for this executable. Under Wine every pipeline counts.
pub fn status(pipelines: &Path) -> io::Result<Status> {
    let exe = super::manifest::exe_hash()?;
    let scopes = if crate::host::on_wine() { None } else { Some(crate::host::adapter_scopes()) };
    status_in(pipelines, scopes.as_deref(), &exe)
}

/// [`status`] with this PC's blob folders' names given (`None`: under Wine),
/// high-performance card first (`crate::host::adapter_scopes`), and the
/// executable's hash.
fn status_in(pipelines: &Path, scopes: Option<&[String]>, exe: &[u8; 32]) -> io::Result<Status> {
    let (creations, without_shader) = super::created::listed_keys(pipelines)?;
    let total = creations.len() as u64;
    let all = |reason, scope: Option<String>| Status { total, pending: total, reason, scope, without_shader, unmade: 0 };
    if total == 0 {
        return Ok(Status { total, pending: 0, reason: Reason::NoList, scope: None, without_shader, unmade: 0 });
    }
    let Some(scopes) = scopes else { return Ok(all(Reason::Wine, None)) };
    let Some(scope) = chosen_scope(pipelines, scopes) else { return Ok(all(Reason::NoAdapter, None)) };
    let dir = pipelines.join(&scope);
    if !dir.is_dir() {
        let same_card = existing_scopes(pipelines).iter().any(|(name, _)| adapter_of(name) == adapter_of(&scope));
        return Ok(all(if same_card { Reason::NewDriver } else { Reason::NewCard }, Some(scope)));
    }
    let Some((identity, entries)) = manifest_of(&dir, exe) else { return Ok(all(Reason::NewBuild, Some(scope))) };
    let left = std::fs::read_to_string(dir.join(super::manifest::UNMADE))
        .ok()
        .and_then(|text| super::manifest::read_unmade(&text, exe, &identity))
        .unwrap_or_default();
    // Of the keys a creation can have, the manifest and the unmade list hold this card's only.
    let names = |keys: &[String]| keys.iter().filter_map(|key| entries.get(key)).map(String::as_str).collect::<Vec<_>>();
    let on_disk = blobs_on_disk(&dir, creations.iter().flat_map(|keys| names(keys)));
    let (mut pending, mut unmade) = (0, 0);
    for keys in &creations {
        if names(keys).iter().any(|name| on_disk.contains(name)) {
            continue;
        }
        if keys.iter().any(|key| left.contains(key)) {
            unmade += 1;
        } else {
            pending += 1;
        }
    }
    let reason = if pending == 0 { Reason::Ready } else { Reason::Partial };
    Ok(Status { total, pending, reason, scope: Some(scope), without_shader, unmade })
}

/// The 64 hex digits of the card in a [`super::blobs::windows_scope`] folder's name.
fn adapter_of(scope: &str) -> Option<&str> {
    scope.strip_prefix(super::blobs::WINDOWS_SCOPE_PREFIX)?.get(..64)
}

/// The plain (not PIX) native folders under `pipelines`, with when each was last written.
fn existing_scopes(pipelines: &Path) -> Vec<(String, std::time::SystemTime)> {
    let Ok(read) = std::fs::read_dir(pipelines) else { return Vec::new() };
    read.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            (adapter_of(&name).is_some() && name.ends_with("-plain")).then_some(())?;
            Some((name, e.metadata().and_then(|m| m.modified()).ok()?))
        })
        .collect()
}

/// The folder a run would use among `scopes` (this PC's cards with their
/// drivers, high-performance first): that of the card of the folder written
/// last (the card the runs used, though it may not be the first DXGI lists,
/// as on a laptop whose first card lacks what the layer needs), else the first.
fn chosen_scope(pipelines: &Path, scopes: &[String]) -> Option<String> {
    let last = existing_scopes(pipelines).into_iter().max_by_key(|(_, at)| *at).map(|(name, _)| name);
    let card = last.as_deref().and_then(adapter_of);
    scopes.iter().find(|s| card.is_some() && adapter_of(s) == card).or(scopes.first()).cloned()
}

/// The warm manifest's identity and entries in `dir` if its stamp says this
/// executable wrote it under the identity the file has; `None` otherwise.
fn manifest_of(dir: &Path, exe: &[u8; 32]) -> Option<([u8; 32], HashMap<String, String>)> {
    let stamp = std::fs::read_to_string(dir.join(super::manifest::STAMP)).ok()?;
    let (stamped_exe, stamped_identity) = super::manifest::read_stamp(&stamp)?;
    let bytes = std::fs::read(dir.join(super::manifest::FILE)).ok()?;
    let (identity, entries) = super::manifest::read_any(&bytes)?;
    (stamped_exe == *exe && stamped_identity == identity).then_some((identity, entries))
}

/// Of `names` (32 hex digits each), those whose entry is in `dir` whole
/// enough to read (past the header, as `super::blobs` takes one): read by
/// folder, a listing each, not a file at a time.
fn blobs_on_disk<'a>(dir: &Path, names: impl Iterator<Item = &'a str>) -> HashSet<&'a str> {
    let mut by_folder: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    for name in names {
        if let (Some(folder), Some(rest)) = (name.get(..2), name.get(2..)) {
            by_folder.entry(folder).or_default().insert(rest, name);
        }
    }
    let mut found = HashSet::new();
    for (folder, wanted) in by_folder {
        let Ok(read) = std::fs::read_dir(dir.join(folder)) else { continue };
        for entry in read.flatten() {
            let leaf = entry.file_name();
            let Some(&name) = leaf.to_str().and_then(|leaf| wanted.get(leaf)) else { continue };
            if entry.metadata().is_ok_and(|m| m.is_file() && m.len() > super::blobs::HEADER as u64) {
                found.insert(name);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = MADE.fetch_add(1, Ordering::Relaxed);
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target")
                .join(format!("prepare-test-{}-{nonce}-{seq}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const EXE: [u8; 32] = [0xE1; 32];
    const IDENTITY: [u8; 32] = [0x1D; 32];

    fn scope(adapter: u8, driver: u64) -> String {
        super::super::blobs::windows_scope(&super::super::WindowsIdentity { adapter: [adapter; 32], driver, pix: false })
    }

    /// The blob's name a test gives the pipeline with `key`.
    fn name_of(key: &str) -> String {
        blake3::hash(key.as_bytes()).to_hex()[..32].to_owned()
    }

    /// A blob folder `scope` holding the manifest (with `stamp` as its stamp)
    /// for `keys` and a whole blob for each of `on_disk` of them.
    fn blobs(pipelines: &Path, scope: &str, keys: &[&str], on_disk: &[&str], stamp: Option<([u8; 32], [u8; 32])>) {
        let dir = pipelines.join(scope);
        std::fs::create_dir_all(&dir).unwrap();
        let names: Vec<(String, String)> = keys.iter().map(|k| ((*k).to_owned(), name_of(k))).collect();
        let entries: Vec<(&str, &str)> = names.iter().map(|(k, n)| (k.as_str(), n.as_str())).collect();
        std::fs::write(dir.join(super::super::manifest::FILE), super::super::manifest::encode_for_test(&IDENTITY, &entries))
            .unwrap();
        if let Some((exe, identity)) = stamp {
            std::fs::write(dir.join(super::super::manifest::STAMP), super::super::manifest::stamp_for_test(&exe, &identity))
                .unwrap();
        }
        for key in on_disk {
            let name = name_of(key);
            let file = dir.join(&name[..2]).join(&name[2..]);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, [7u8; super::super::blobs::HEADER + 4]).unwrap();
        }
    }

    #[test]
    fn the_progress_is_written_whole_and_replaced() {
        let dir = Scratch::new();
        let path = dir.0.join(PROGRESS_FILE);
        let first = Progress { made: 0, total: 0, failed: 0, phase: Phase::Listing };
        write_whole(&path, progress_text(&first, false, false).as_bytes()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "made\t0\ntotal\t0\nphase\tlisting\ndone\t0\nfailed\t0\nstopped\t0\n"
        );
        let later = Progress { made: 1200, total: 85000, failed: 3, phase: Phase::Compiling };
        write_whole(&path, progress_text(&later, false, false).as_bytes()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "made\t1200\ntotal\t85000\nphase\tcompiling\ndone\t0\nfailed\t3\nstopped\t0\n"
        );
        let last = Progress { made: 85000, total: 85000, failed: 3, phase: Phase::Flushing };
        write_whole(&path, progress_text(&last, true, true).as_bytes()).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("phase\tflushing\ndone\t1\nfailed\t3\nstopped\t1\n"));
        // No temporary file is left beside it.
        let left: Vec<_> = std::fs::read_dir(&dir.0).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(PROGRESS_FILE)]);
    }

    #[test]
    fn a_write_that_fails_leaves_the_old_file_and_no_temporary_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Scratch::new();
        let path = dir.0.join(PROGRESS_FILE);
        write_whole(&path, b"made\t5\n").unwrap();
        // Held open without sharing its deletion, as a reader may hold it: the rename fails.
        const FILE_SHARE_READ: u32 = 1;
        let held = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap();
        assert!(write_whole(&path, b"made\t6\n").is_err());
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "made\t5\n");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        write_whole(&path, b"made\t6\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "made\t6\n");
    }

    #[test]
    fn total_is_never_below_made() {
        let p = Progress { made: 10, total: 4, failed: 0, phase: Phase::Compiling };
        assert!(progress_text(&p, false, false).starts_with("made\t10\ntotal\t10\n"));
    }

    #[test]
    fn the_phase_follows_the_run() {
        assert_eq!(phase(false, false, false), Phase::Listing);
        assert_eq!(phase(true, false, false), Phase::Listing);
        assert_eq!(phase(true, true, false), Phase::Compiling);
        assert_eq!(phase(true, true, true), Phase::Flushing);
        // Asked to stop before the title's first pipeline.
        assert_eq!(phase(false, false, true), Phase::Flushing);
    }

    #[test]
    fn the_stop_file_is_seen_once_and_deleted() {
        let dir = Scratch::new();
        assert!(!stop_asked(&dir.0));
        std::fs::write(dir.0.join(STOP_FILE), b"").unwrap();
        assert!(stop_asked(&dir.0));
        assert!(stop_seen());
        assert!(!dir.0.join(STOP_FILE).exists());
        assert!(!stop_asked(&dir.0));
        // Its own exit code, and a stop well inside the launcher's 20 s.
        assert!(![0, 3, 78].contains(&EXIT_STOPPED));
        assert!(TICK + STOP_FLUSH <= Duration::from_secs(10));
    }

    #[test]
    fn without_a_list_there_is_nothing_to_make() {
        let dir = Scratch::new();
        let s = status_in(&dir.0, Some(&[scope(0xA1, 10)]), &EXE).unwrap();
        assert_eq!((s.total, s.pending, s.reason), (0, 0, Reason::NoList));
        assert_eq!(status_text(&s), "total\t0\npending\t0\nreason\tno-list\nscope\t-\nwithout_shader\t0\nunmade\t0\n");
    }

    #[test]
    fn the_status_counts_what_has_no_blob_on_disk() {
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 5, 1);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        let here = scope(0xA1, 10);
        // The manifest names four of the five; three of those blobs are on disk.
        blobs(&dir.0, &here, &k[..4], &k[..3], Some((EXE, IDENTITY)));
        let s = status_in(&dir.0, Some(std::slice::from_ref(&here)), &EXE).unwrap();
        assert_eq!((s.total, s.pending, s.reason, s.without_shader), (5, 2, Reason::Partial, 1));
        assert_eq!(s.scope.as_deref(), Some(here.as_str()));
        assert_eq!(
            status_text(&s),
            format!("total\t5\npending\t2\nreason\tpartial\nscope\t{here}\nwithout_shader\t1\nunmade\t0\n")
        );
        // All on disk: ready.
        blobs(&dir.0, &here, &k, &k, Some((EXE, IDENTITY)));
        let s = status_in(&dir.0, Some(std::slice::from_ref(&here)), &EXE).unwrap();
        assert_eq!((s.total, s.pending, s.reason), (5, 0, Reason::Ready));
    }

    /// A whole preload run left two listed pipelines with no blob (left out on AMD, say): the
    /// status counts nothing still to make, and says them apart.
    #[test]
    fn a_whole_preload_with_pipelines_left_out_is_ready() {
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 5, 0);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        let here = scope(0xA1, 10);
        // Three made with their blob; the last two left out, not in the manifest.
        blobs(&dir.0, &here, &k[..3], &k[..3], Some((EXE, IDENTITY)));
        let scopes = [here.clone()];
        assert_eq!(status_in(&dir.0, Some(&scopes), &EXE).unwrap().pending, 2);
        let unmade = [
            (k[3].to_owned(), "left out: the lamp lens prepass on AMD".to_owned()),
            (k[4].to_owned(), "the driver gave no cached blob".to_owned()),
        ];
        let file = dir.0.join(&here).join(super::super::manifest::UNMADE);
        std::fs::write(&file, super::super::manifest::unmade_for_test(&EXE, &IDENTITY, &unmade)).unwrap();
        let s = status_in(&dir.0, Some(&scopes), &EXE).unwrap();
        assert_eq!((s.total, s.pending, s.unmade, s.reason), (5, 0, 2, Reason::Ready));
        assert!(status_text(&s).ends_with("unmade\t2\n"));
        // A list of another executable's run is not read: they count again.
        std::fs::write(&file, super::super::manifest::unmade_for_test(&[0xE2; 32], &IDENTITY, &unmade)).unwrap();
        let s = status_in(&dir.0, Some(&scopes), &EXE).unwrap();
        assert_eq!((s.pending, s.unmade, s.reason), (2, 0, Reason::Partial));
        // One left out that has its blob since (made by a game) is on disk, not unmade.
        std::fs::write(&file, super::super::manifest::unmade_for_test(&EXE, &IDENTITY, &unmade)).unwrap();
        blobs(&dir.0, &here, &k[..4], &k[..4], Some((EXE, IDENTITY)));
        let s = status_in(&dir.0, Some(&scopes), &EXE).unwrap();
        assert_eq!((s.pending, s.unmade, s.reason), (0, 1, Reason::Ready));
    }

    /// A target in a format some cards refuse (B4G4R4A4, 115; 8-bit RGBA, 28, stands in): the key
    /// follows the card's answer, and the status, which asks no device, takes either.
    #[test]
    fn a_target_format_a_card_may_refuse_is_found_under_either_key() {
        let dir = Scratch::new();
        super::super::created::write_target_list(&dir.0, &[115, 28]);
        let (creations, _) = super::super::created::listed_keys(&dir.0).unwrap();
        let (taken, refused) = match creations.as_slice() {
            [either, plain] => {
                assert_eq!(either.len(), 2);
                // Refused, it is described as the one that names the stand-in itself.
                assert_eq!(plain.as_slice(), &either[1..]);
                (either[0].as_str(), either[1].as_str())
            }
            other => panic!("{other:?}"),
        };
        let here = scope(0xA1, 10);
        let scopes = [here.clone()];
        // A card that takes the format: each creation under its own key.
        blobs(&dir.0, &here, &[taken, refused], &[taken, refused], Some((EXE, IDENTITY)));
        assert_eq!(status_in(&dir.0, Some(&scopes), &EXE).unwrap().reason, Reason::Ready);
        // One that refuses it: both under the stand-in's.
        blobs(&dir.0, &here, &[refused], &[refused], Some((EXE, IDENTITY)));
        let s = status_in(&dir.0, Some(&scopes), &EXE).unwrap();
        assert_eq!((s.total, s.pending, s.reason), (2, 0, Reason::Ready));
    }

    #[test]
    fn a_blob_cut_short_is_not_on_disk() {
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 2, 0);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        let here = scope(0xA1, 10);
        blobs(&dir.0, &here, &k, &k, Some((EXE, IDENTITY)));
        let name = name_of(k[0]);
        std::fs::write(dir.0.join(&here).join(&name[..2]).join(&name[2..]), [7u8; super::super::blobs::HEADER]).unwrap();
        let s = status_in(&dir.0, Some(std::slice::from_ref(&here)), &EXE).unwrap();
        assert_eq!((s.total, s.pending), (2, 1));
    }

    #[test]
    fn another_executable_or_identity_counts_every_pipeline() {
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 3, 0);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        let here = scope(0xA1, 10);
        let scopes = [here.clone()];
        // An update: the stamp names another executable.
        blobs(&dir.0, &here, &k, &k, Some(([0xE2; 32], IDENTITY)));
        let s = status_in(&dir.0, Some(&scopes), &EXE).unwrap();
        assert_eq!((s.total, s.pending, s.reason), (3, 3, Reason::NewBuild));
        // The manifest rewritten under another identity after the stamp (a kill between the two).
        blobs(&dir.0, &here, &k, &k, Some((EXE, [0x2D; 32])));
        assert_eq!(status_in(&dir.0, Some(&scopes), &EXE).unwrap().reason, Reason::NewBuild);
        // No stamp: a cache made before it.
        std::fs::remove_file(dir.0.join(&here).join(super::super::manifest::STAMP)).unwrap();
        assert_eq!(status_in(&dir.0, Some(&scopes), &EXE).unwrap().reason, Reason::NewBuild);
    }

    #[test]
    fn a_new_driver_or_card_counts_every_pipeline() {
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 3, 0);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        blobs(&dir.0, &scope(0xA1, 10), &k, &k, Some((EXE, IDENTITY)));
        // The same card, driver 11 now.
        let s = status_in(&dir.0, Some(&[scope(0xA1, 11)]), &EXE).unwrap();
        assert_eq!((s.pending, s.reason), (3, Reason::NewDriver));
        assert_eq!(s.scope, Some(scope(0xA1, 11)));
        // Another card.
        let s = status_in(&dir.0, Some(&[scope(0xB2, 10)]), &EXE).unwrap();
        assert_eq!((s.pending, s.reason), (3, Reason::NewCard));
        // None, and Wine.
        assert_eq!(status_in(&dir.0, Some(&[]), &EXE).unwrap().reason, Reason::NoAdapter);
        let s = status_in(&dir.0, None, &EXE).unwrap();
        assert_eq!((s.pending, s.reason), (3, Reason::Wine));
    }

    #[test]
    fn the_card_the_runs_used_is_chosen_over_the_first_listed() {
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 2, 0);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        // The runs used the second card DXGI lists (the first lacks what the layer needs).
        blobs(&dir.0, &scope(0xB2, 20), &k, &k, Some((EXE, IDENTITY)));
        let s = status_in(&dir.0, Some(&[scope(0xA1, 10), scope(0xB2, 20)]), &EXE).unwrap();
        assert_eq!((s.pending, s.reason, s.scope), (0, Reason::Ready, Some(scope(0xB2, 20))));
        // Its driver updated since: that card's new folder, not the first card's.
        let s = status_in(&dir.0, Some(&[scope(0xA1, 10), scope(0xB2, 21)]), &EXE).unwrap();
        assert_eq!((s.reason, s.scope), (Reason::NewDriver, Some(scope(0xB2, 21))));
        // No folder of any of them: the first.
        assert_eq!(chosen_scope(&dir.0.join("none"), &[scope(0xA1, 10), scope(0xB2, 20)]), Some(scope(0xA1, 10)));
    }
}
