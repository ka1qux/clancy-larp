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
//!   whole preload run left with no blob are written beside the manifest
//!   ([`save_unmade`]): those no run makes (left out, `warm-bad.txt`, not
//!   translated, an empty cached blob) are not counted, and those that failed
//!   for a reason that can pass (no memory, the compiler's first crash, a
//!   write that failed) are, until [`super::manifest::TRIES`] whole runs of
//!   this executable, card and driver left them so.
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

use super::manifest::Unmade;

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

/// Whether a pipeline left without a blob is so in every run of this
/// executable ([`note_unmade`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lasts {
    /// No run makes it: left out on purpose, `warm-bad.txt`, not translated, no blob to keep.
    Yes,
    /// The next run may: no memory, a crash or a panic, an error.
    No,
}

/// The pipelines this preload run answered as not made or got no blob for,
/// each with why ([`note_unmade`]).
static NOTED: Mutex<BTreeMap<String, (String, Lasts)>> = Mutex::new(BTreeMap::new());

/// In a preload run: the title pipeline with `key` got no blob, for `why`
/// (`super::make::finished`, `super::blobs` when the driver gives none).
/// Nothing for an empty key (a pipeline of ours) or in another run.
pub(crate) fn note_unmade(key: &str, why: &str, lasts: Lasts) {
    if key.is_empty() || !super::make::preload_run() {
        return;
    }
    note_in(&mut NOTED.lock().unwrap_or_else(|e| e.into_inner()), key, why, lasts);
}

/// [`note_unmade`] in `noted`: a key's first reason stays, unless a lasting one
/// comes after one that can pass.
fn note_in(noted: &mut BTreeMap<String, (String, Lasts)>, key: &str, why: &str, lasts: Lasts) {
    match noted.get(key) {
        Some((_, before)) if *before == Lasts::Yes || lasts == Lasts::No => {}
        _ => {
            noted.insert(key.to_owned(), (why.to_owned(), lasts));
        }
    }
}

/// At the end of a whole preload run (not of a stopped one, nor of one whose
/// device was lost): writes what the list still has without a blob on disk
/// beside the manifest (`super::manifest::UNMADE`), so that `clancy
/// preload-status` knows which of it a preload is not to be run for again.
/// Looked up on disk as the status does, not from the notes alone: a blob
/// that was not written has none.
pub(crate) fn save_unmade() {
    let (Some(pipelines), Some(dir)) = (super::blobs::dir(), super::blobs::entries_dir()) else { return };
    let creations = match super::created::listed_keys(pipelines) {
        Ok((creations, _)) => creations,
        Err(e) => {
            tracing::warn!(error = %e, "preload: the list was not read again; preload-status counts what has no blob");
            return;
        }
    };
    let left = without_blob(dir, &creations, super::manifest::expected);
    let noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    // A stop asked for while the writer had blobs left cut it short: no try of theirs.
    let whole = !stop_seen();
    match super::manifest::update_unmade(|before| next_unmade(&left, &noted, &before, whole)) {
        Some(Ok(unmade)) => tracing::info!(
            without_a_blob = left.len(),
            no_run_makes = unmade.lasting.len(),
            to_try_again = left.iter().filter(|keys| !keys.iter().any(|key| unmade.given_up(key))).count(),
            tries = super::manifest::TRIES,
            "preload: the pipelines left with no blob are listed for preload-status"
        ),
        Some(Err(e)) => {
            tracing::warn!(error = %e, "preload: the pipelines left with no blob are not listed; preload-status counts them")
        }
        None => {}
    }
}

/// What [`save_unmade`] writes, of the creations `left` without a blob (the
/// keys each can have): those `noted` as lasting, and the others with one more
/// try than `before` (`whole`: the run was not cut short). What has its blob
/// now is in neither, its tries forgotten.
fn next_unmade(
    left: &[&Vec<String>],
    noted: &BTreeMap<String, (String, Lasts)>,
    before: &Unmade,
    whole: bool,
) -> Unmade {
    let mut unmade = Unmade::default();
    for keys in left {
        // The run knows it by one of its keys; its tries are kept under the first.
        let note = keys.iter().find_map(|key| noted.get(key).map(|note| (key, note)));
        if let Some((key, (why, Lasts::Yes))) = note {
            unmade.lasting.insert(key.clone(), why.clone());
            continue;
        }
        let Some(key) = keys.first() else { continue };
        let times = before.tried.get(key).map_or(0, |(times, _)| *times).saturating_add(u32::from(whole));
        let why = note.map_or("its blob is not on disk", |(_, (why, _))| why.as_str());
        unmade.tried.insert(key.clone(), (times, why.to_owned()));
    }
    unmade
}

/// Of `creations` (the keys each can have), those with no blob on disk in
/// `dir` under the name `name` gives any of its keys.
fn without_blob<'a>(
    dir: &Path,
    creations: &'a [Vec<String>],
    name: impl Fn(&str) -> Option<String>,
) -> Vec<&'a Vec<String>> {
    let names: Vec<Vec<String>> = creations.iter().map(|keys| keys.iter().filter_map(|key| name(key)).collect()).collect();
    let on_disk = blobs_on_disk(dir, names.iter().flatten().map(String::as_str));
    let left = creations.iter().zip(&names).filter(|(_, names)| !names.iter().any(|name| on_disk.contains(name.as_str())));
    left.map(|(keys, _)| keys).collect()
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
    /// Of `total`, those without a blob that a preload is not to be run for
    /// (`super::manifest::Unmade::given_up`): not in `pending`.
    pub unmade: u64,
}

/// Why `pending` is what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// No list (no game has run with this cache): nothing to make.
    NoList,
    /// Every listed pipeline has its blob, or is one a preload does not make
    /// ([`Status::unmade`]).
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
    let known = std::fs::read_to_string(dir.join(super::manifest::UNMADE))
        .ok()
        .and_then(|text| super::manifest::read_unmade(&text, exe, &identity))
        .unwrap_or_default();
    // Of the keys a creation can have, the manifest and the unmade list hold this card's only.
    let left = without_blob(&dir, &creations, |key| entries.get(key).cloned());
    let unmade = left.iter().filter(|keys| keys.iter().any(|key| known.given_up(key))).count() as u64;
    let pending = left.len() as u64 - unmade;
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
        let unmade = Unmade {
            lasting: BTreeMap::from([
                (k[3].to_owned(), "left out: the lamp lens prepass on AMD".to_owned()),
                (k[4].to_owned(), "the driver gave an empty cached blob".to_owned()),
            ]),
            tried: BTreeMap::new(),
        };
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

    /// The end of a whole preload run on the files alone, as [`save_unmade`] does it: `noted` is
    /// what the run said of its pipelines.
    fn end_of_preload(dir: &Path, noted: &[(&str, &str, Lasts)], whole: bool) {
        let (creations, _) = super::super::created::listed_keys(dir.parent().unwrap()).unwrap();
        let (_, entries) = manifest_of(dir, &EXE).unwrap();
        let left = without_blob(dir, &creations, |key| entries.get(key).cloned());
        let mut notes = BTreeMap::new();
        for (key, why, lasts) in noted {
            note_in(&mut notes, key, why, *lasts);
        }
        let file = dir.join(super::super::manifest::UNMADE);
        let before = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| super::super::manifest::read_unmade(&text, &EXE, &IDENTITY))
            .unwrap_or_default();
        let next = next_unmade(&left, &notes, &before, whole);
        std::fs::write(&file, super::super::manifest::unmade_for_test(&EXE, &IDENTITY, &next)).unwrap();
    }

    /// A pipeline that failed for want of memory stays to make for the next preload, one left out
    /// on purpose does not; after [`super::super::manifest::TRIES`] whole runs neither does.
    #[test]
    fn a_failure_that_can_pass_is_tried_again_a_few_times() {
        const TRIES: u32 = super::super::manifest::TRIES;
        let dir = Scratch::new();
        let keys = super::super::created::write_test_list(&dir.0, 4, 0);
        let k: Vec<&str> = keys.iter().map(String::as_str).collect();
        let here = scope(0xA1, 10);
        let folder = dir.0.join(&here);
        let status = || {
            let s = status_in(&dir.0, Some(std::slice::from_ref(&here)), &EXE).unwrap();
            (s.pending, s.unmade, s.reason)
        };
        // One made; one the manifest names whose blob was not written (a full disk), which
        // nothing notes; one refused for want of memory; one left out.
        blobs(&dir.0, &here, &k[..2], &k[..1], Some((EXE, IDENTITY)));
        let noted =
            [(k[2], "the host refused it, or its making panicked", Lasts::No), (k[3], "left out: a rule", Lasts::Yes)];
        for run in 1..=TRIES {
            end_of_preload(&folder, &noted, true);
            let expected = if run < TRIES { (2, 1, Reason::Partial) } else { (0, 3, Reason::Ready) };
            assert_eq!(status(), expected, "after run {run}");
        }
        // Made since (by a game, or with memory again): on disk, and its tries are forgotten.
        blobs(&dir.0, &here, &k[..3], &k[..3], Some((EXE, IDENTITY)));
        assert_eq!(status(), (0, 1, Reason::Ready));
        end_of_preload(&folder, &noted[1..], true);
        std::fs::remove_file(folder.join(&name_of(k[2])[..2]).join(&name_of(k[2])[2..])).unwrap();
        assert_eq!(status(), (1, 1, Reason::Partial));
        // Another driver or executable begins at no tries: its folder or stamp is another.
        end_of_preload(&folder, &noted, true);
        end_of_preload(&folder, &noted, true);
        end_of_preload(&folder, &noted, true);
        assert_eq!(status(), (0, 2, Reason::Ready));
        blobs(&dir.0, &here, &k[..3], &k[..2], Some(([0xE2; 32], IDENTITY)));
        let other = status_in(&dir.0, Some(std::slice::from_ref(&here)), &[0xE2; 32]).unwrap();
        assert_eq!((other.pending, other.unmade), (2, 0));
    }

    /// A run whose end was cut by a stop counts no try.
    #[test]
    fn a_run_cut_short_counts_no_try() {
        let key = vec!["a".to_owned()];
        let before = Unmade { lasting: BTreeMap::new(), tried: BTreeMap::from([("a".to_owned(), (1, "x".to_owned()))]) };
        let next = |whole| next_unmade(&[&key], &BTreeMap::new(), &before, whole).tried["a"].0;
        assert_eq!((next(false), next(true)), (1, 2));
    }

    #[test]
    fn a_lasting_reason_wins_over_one_that_can_pass() {
        let mut noted = BTreeMap::new();
        note_in(&mut noted, "a", "no memory", Lasts::No);
        note_in(&mut noted, "a", "a panic", Lasts::No);
        assert_eq!(noted["a"], ("no memory".to_owned(), Lasts::No));
        note_in(&mut noted, "a", "left out", Lasts::Yes);
        note_in(&mut noted, "a", "no memory", Lasts::No);
        assert_eq!(noted["a"], ("left out".to_owned(), Lasts::Yes));
    }

    /// The whole status, the card's names from DXGI included, asks for no device: one made here
    /// costs the launcher a second and prints its card line into the answer (it did, by the
    /// target formats a card may refuse). Every subobject type, and every format as a target.
    #[test]
    fn the_status_asks_for_no_device() {
        let dir = Scratch::new();
        let formats: Vec<u32> = (0..=191).collect();
        super::super::created::write_target_list(&dir.0, &formats);
        let before = crate::host::device_asked::times();
        let s = status(&dir.0).unwrap();
        assert!(s.total > 100, "{s:?}");
        // The rest of the way too, past a folder of this card.
        let here = scope(0xA1, 10);
        let (creations, _) = super::super::created::listed_keys(&dir.0).unwrap();
        let keys: Vec<&str> = creations.iter().map(|keys| keys[0].as_str()).collect();
        blobs(&dir.0, &here, &keys, &keys[1..], Some((EXE, IDENTITY)));
        assert_eq!(status_in(&dir.0, Some(&[here]), &EXE).unwrap().pending, 1);
        assert_eq!(crate::host::device_asked::times(), before, "the status asked for the host device");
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
