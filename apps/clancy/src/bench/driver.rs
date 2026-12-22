//! The benchmark's run: the copy of the player's data, the game started with
//! the route and the measuring files, watched until the stretch is measured,
//! ended, and the result written.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use super::result::{self, BenchResult};
use super::stats::{self, Columns, Frame, PhaseRow};

/// `clancy benchmark`'s options.
pub(crate) struct Options {
    /// The measured stretch, s.
    pub seconds: u32,
    /// From the world on screen to the stretch, s.
    pub warmup: u32,
    /// A route's name (`super::ROUTES`) or an input script's file.
    pub route: String,
    pub out: Option<PathBuf>,
    /// The longest wait for the world on screen, s from the start.
    pub timeout: u32,
    /// `key=value` of the settings file, for this run only (in the copy).
    pub set: Vec<String>,
    /// Keep the copy of the data and the run's files (their folder is said).
    pub keep_data: bool,
    /// The scene (`super::scene`, a zip or a folder) whose save the run starts from in place of
    /// the player's; none: the player's own.
    pub scene: Option<PathBuf>,
    /// `clancy run`'s arguments (the title's executable first); none: the
    /// game folder's (`CLANCY_GAME_DIR`).
    pub run_args: Vec<String>,
}

/// How the watch ended.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// The stretch was measured: from, to (the CSV's ms) and the reports of
    /// the card's time from, to.
    Measured { from_ms: f64, to_ms: f64, reports: (u64, u64) },
    /// No world on screen in time.
    NoWorld,
    /// The game ended by itself, with this exit code.
    Exited(Option<i32>),
    /// The game stopped presenting.
    Stalled,
}

/// A file another process appends to, read a whole line at a time.
struct Tail {
    path: PathBuf,
    at: u64,
    partial: Vec<u8>,
}

impl Tail {
    fn new(path: PathBuf) -> Tail {
        Tail { path, at: 0, partial: Vec::new() }
    }

    /// The whole lines written since the last call.
    fn lines(&mut self) -> Vec<String> {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return Vec::new();
        };
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(self.at)).is_err() || file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        self.at += bytes.len() as u64;
        self.partial.extend_from_slice(&bytes);
        let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') else {
            return Vec::new();
        };
        let whole: Vec<u8> = self.partial.drain(..=end).collect();
        String::from_utf8_lossy(&whole).lines().map(str::to_owned).collect()
    }
}

/// The title's id, which names its folder in the data folder: the game
/// folder's manifest says it, else the title's.
fn title_id() -> u32 {
    std::env::var_os("CLANCY_GAME_DIR")
        .and_then(|game| std::fs::read_to_string(PathBuf::from(game).join("MicrosoftGame.config")).ok())
        .map(|manifest| clancy_hle::runtime::Title::from_manifest(&manifest).id)
        .filter(|&id| id != 0)
        .unwrap_or(0x7952_987A)
}

/// The title's folders the run does not need: crash dumps, and earlier results.
const NOT_COPIED: [&str; 2] = ["temp", "benchmarks"];

/// Free space the run's own files (its CSVs, the title's temporary files) may take besides the
/// copy.
const SPARE_BYTES: u64 = 1 << 30;

/// The start of the name of the folder a run plays in, before its process id.
const SCRATCH: &str = "clancy-bench-";
/// In that folder, the game's process id.
const GAME_PID: &str = "game.pid";

/// The folder a run plays in, with its copy of the player's data: gone when this is, however
/// the run ends (an error on the way included), unless it is kept.
struct Scratch {
    path: PathBuf,
    keep: bool,
}

impl Scratch {
    fn new(parent: &Path) -> Result<Scratch> {
        let path = parent.join(format!("{SCRATCH}{}", std::process::id()));
        if path.exists() {
            // An earlier run's of the same process id.
            std::fs::remove_dir_all(&path).with_context(|| format!("removing {}", path.display()))?;
        }
        std::fs::create_dir_all(&path).with_context(|| format!("making {}", path.display()))?;
        Ok(Scratch { path, keep: false })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        // A file may stay held a moment after the game ended (an antivirus looking at it).
        for attempt in 0..5 {
            match std::fs::remove_dir_all(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    if attempt == 4 {
                        eprintln!("the copy of the game's data could not be removed ({e}): delete {}", self.path.display());
                    } else {
                        std::thread::sleep(Duration::from_millis(400));
                    }
                }
                _ => return,
            }
        }
    }
}

/// Why the benchmark did not start, with its code and exit code for the launcher (`error <code>
/// <why>` on standard output).
#[derive(Debug)]
pub(crate) struct Refused {
    pub code: &'static str,
    pub exit: i32,
    pub why: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.why)
    }
}

impl std::error::Error for Refused {}

/// A game is running: the card would be shared, and two games may run the PC out of memory and
/// stop the player's own.
pub(crate) const GAME_RUNNING: i32 = 3;
/// The disk of the temporary folder has no room for the copy.
pub(crate) const NO_SPACE: i32 = 4;
/// The scene cannot be read, or is not one (the launcher downloads it again).
pub(crate) const BAD_SCENE: i32 = 5;

/// The options every run has, over `--set` and the environment: the weather fix off, so that
/// the season and the weather are the save's (the fix moves them to the story chapter's, which
/// would change a scene from one run to another).
const FORCED: [(&str, &str); 1] = [("weather_fix", "off")];

/// `--set`'s pairs with [`FORCED`]'s over them.
fn with_forced(mut set: Vec<(String, String)>) -> Vec<(String, String)> {
    set.retain(|(k, _)| !FORCED.iter().any(|(f, _)| clancy_game::settings::renamed_key(k).unwrap_or(k) == *f));
    set.extend(FORCED.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    set
}

/// The name of the mutex a running game holds ([`mark_game_running`]).
const GAME_MUTEX: &str = "Local\\clancy-game-running";

/// A `clancy.exe` that holds this much private memory is a game, not one of the launcher's
/// short commands (which hold some tens of MB).
const GAME_MEMORY: u64 = 1 << 30;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Held by `clancy run --execute` for the process's life: the mark of a running game.
pub(crate) fn mark_game_running() {
    hold_mutex(GAME_MUTEX);
}

fn hold_mutex(name: &str) {
    let name = wide(name);
    // SAFETY: a NUL-terminated name; the handle is kept open on purpose until the process ends.
    let _ = unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}

/// Whether the mutex `name` exists (a game of this build or a later one holds it).
fn mutex_exists(name: &str) -> bool {
    /// The standard access right to wait on an object.
    const SYNCHRONIZE: u32 = 0x0010_0000;
    use windows_sys::Win32::System::Threading::OpenMutexW;
    let name = wide(name);
    // SAFETY: a NUL-terminated name; the handle, if any, is closed.
    unsafe {
        let h = OpenMutexW(SYNCHRONIZE, 0, name.as_ptr());
        if h.is_null() {
            return false;
        }
        windows_sys::Win32::Foundation::CloseHandle(h);
        true
    }
}

/// The other `clancy.exe` processes, each with its private memory in bytes (0 where Windows does
/// not tell).
fn other_clancy_processes() -> Vec<(u32, u64)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut found = Vec::new();
    // SAFETY: a snapshot of our own walked with a sized entry; each process opened for a query
    // only; every handle closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let pid = entry.th32ProcessID;
            if pid != std::process::id() && String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case("clancy.exe") {
                let mut private = 0;
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !h.is_null() {
                    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
                    if K32GetProcessMemoryInfo(h, &mut c, c.cb) != 0 {
                        private = c.PagefileUsage as u64;
                    }
                    CloseHandle(h);
                }
                found.push((pid, private));
            }
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

/// Whether a game runs: one holds the mark, or another `clancy.exe` holds a game's memory (an
/// older build, without the mark).
fn game_running(marked: bool, others: &[(u32, u64)]) -> bool {
    marked || others.iter().any(|&(_, private)| private >= GAME_MEMORY)
}

/// A job object that ends what is in it when its last handle closes: when the benchmark ends,
/// by any way, a cancel that kills it included, the game goes with it.
struct Job(windows_sys::Win32::Foundation::HANDLE);

impl Job {
    fn new() -> Result<Job> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        // SAFETY: an unnamed job of our own; the limits structure is sized and initialised.
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                bail!("no job object for the game: {}", std::io::Error::last_os_error());
            }
            let job = Job(h);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            if SetInformationJobObject(h, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) == 0 {
                bail!("the game's job object takes no limit: {}", std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    fn add(&self, child: &std::process::Child) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: both handles are open (the child's is the `Child`'s own).
        if unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            bail!("the game could not be put in its job object: {}", std::io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// The game started, ended when this goes: no way out leaves it running (and if the benchmark
/// itself is ended by force, the job's last handle closes with it).
struct Game {
    child: std::process::Child,
    _job: Job,
}

impl Game {
    fn start(cmd: &mut std::process::Command) -> Result<Game> {
        let job = Job::new()?;
        let mut child = cmd.spawn().context("starting the game")?;
        if let Err(e) = job.add(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(Game { child, _job: job })
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The output size the game used, from its log: the size it was given, else the title's own
/// (from its first settings apply). `None` where the log says neither.
fn output_size_in_log(log: &str) -> Option<String> {
    let size = |text: &str| {
        let word = text.split(|c: char| c.is_whitespace() || c == ',').next()?;
        let (w, h) = word.split_once('x')?;
        (w.parse::<u32>().ok()? > 0 && h.parse::<u32>().ok()? > 0).then(|| word.to_owned())
    };
    let given = log.lines().find_map(|l| l.split_once("the title's output size this run: ").and_then(|(_, rest)| size(rest)));
    given.or_else(|| log.lines().find_map(|l| l.split_once("the title's own values: resolution=").and_then(|(_, rest)| size(rest))))
}

/// Whether a process of this id runs (or cannot be told not to).
fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: a query of a process by its id; the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return GetLastError() != ERROR_INVALID_PARAMETER;
        }
        let mut code = 0;
        let told = GetExitCodeProcess(process, &mut code) != 0;
        CloseHandle(process);
        !told || code == STILL_ACTIVE as u32
    }
}

/// Removes the folders of earlier runs that were cut short (the power, the process ended by
/// force): those named as this command names them whose benchmark and game both ended.
fn remove_leftovers(parent: &Path, alive: impl Fn(u32) -> bool) {
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix(SCRATCH)).and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        if pid == std::process::id() || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let game = std::fs::read_to_string(entry.path().join(GAME_PID)).ok().and_then(|p| p.trim().parse::<u32>().ok());
        if !alive(pid) && !game.is_some_and(&alive) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The entries of the folder `from` a run copies: all but [`NOT_COPIED`], and but the saves
/// with `saves` false (a scene's run), whatever they are (a link too: nothing of them is copied).
fn copied_entries(from: &Path, saves: bool) -> impl Iterator<Item = walkdir::Result<walkdir::DirEntry>> {
    walkdir::WalkDir::new(from).min_depth(1).into_iter().filter_entry(move |e| {
        let left = |n: &str| e.file_name().eq_ignore_ascii_case(n);
        let not_copied = e.file_type().is_dir() && NOT_COPIED.iter().any(|n| left(n));
        !(e.depth() == 1 && (not_copied || (!saves && left("saves"))))
    })
}

/// What [`copy_data`] of `from` takes, in bytes.
fn data_size(from: &Path, saves: bool) -> Result<u64> {
    let mut bytes = 0;
    if from.is_dir() {
        for entry in copied_entries(from, saves) {
            let entry = entry?;
            // A link's own data is elsewhere: copied without it, the run would start with no save.
            if entry.path_is_symlink() {
                bail!("{} is a link: its data would not be copied, so the benchmark does not run", entry.path().display());
            }
            if entry.file_type().is_file() {
                bytes += entry.metadata()?.len();
            }
        }
    }
    Ok(bytes)
}

/// Refuses a copy of `bytes` where the disk has `free` (`None`: not told).
fn room_for(bytes: u64, free: Option<u64>, place: &Path) -> Result<()> {
    match free {
        Some(free) if free < bytes + SPARE_BYTES => Err(Refused {
            code: "no_space",
            exit: NO_SPACE,
            why: format!(
                "not enough space in {} for a copy of the game's data: {} MB free, {} MB needed",
                place.display(),
                free >> 20,
                (bytes + SPARE_BYTES) >> 20
            ),
        }
        .into()),
        _ => Ok(()),
    }
}

/// Copies the folder `from` into `to`, [`NOT_COPIED`] left out, and the saves with `saves`
/// false.
fn copy_data(from: &Path, to: &Path, saves: bool) -> Result<u64> {
    let mut bytes = 0;
    std::fs::create_dir_all(to)?;
    if !from.is_dir() {
        return Ok(0);
    }
    for entry in copied_entries(from, saves) {
        let entry = entry?;
        let target = to.join(entry.path().strip_prefix(from)?);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            bytes += std::fs::copy(entry.path(), &target).with_context(|| format!("copying {}", entry.path().display()))?;
        }
    }
    Ok(bytes)
}

/// The containers the title keeps besides the story's saves (their folders' names start so).
const NOT_STORY: [&str; 2] = ["Player~", "SettingsProfileSettings~"];

/// The place's mark: 8 hex digits of a hash of the newest story save's data, the one the start
/// continues; `none` without one.
///
/// A save is a container's folder, a version of it in each `v<N>`: the title's data in the
/// files `0`, `1`..., then `blobs` and `manifest`, which hold names alone and are the same in
/// every version. So the newest version of each container is taken, the container written last,
/// and its data `0`. Cut to 32 bits, the hash does not lead back to a save, a player or an
/// account; the same save gives the same mark.
fn place_of(saves: &Path) -> String {
    let mut newest: std::collections::HashMap<PathBuf, (u64, PathBuf)> = Default::default();
    for entry in walkdir::WalkDir::new(saves).into_iter().filter_map(|e| e.ok()).filter(|e| e.file_type().is_dir()) {
        let version = entry.file_name().to_str().and_then(|n| n.strip_prefix('v')).and_then(|n| n.parse::<u64>().ok());
        let (Some(version), Some(container)) = (version, entry.path().parent()) else {
            continue;
        };
        let name = container.file_name().unwrap_or_default().to_string_lossy();
        if NOT_STORY.iter().any(|n| name.starts_with(n)) || !entry.path().join("0").is_file() {
            continue;
        }
        let kept = newest.entry(container.to_owned()).or_insert_with(|| (version, entry.path().to_owned()));
        if version >= kept.0 {
            *kept = (version, entry.path().to_owned());
        }
    }
    // (By the manifest's time: written with every version, while data that did not change is
    // the older version's file.)
    let written = |dir: &Path| std::fs::metadata(dir.join("manifest")).or_else(|_| std::fs::metadata(dir.join("0"))).and_then(|m| m.modified()).ok();
    let last = newest.into_values().max_by_key(|(version, dir)| (written(dir), *version, dir.clone()));
    let Some(data) = last.and_then(|(_, dir)| std::fs::read(dir.join("0")).ok()) else {
        return "none".to_owned();
    };
    let mut hash = blake3::Hasher::new_derive_key("clancy benchmark place 1");
    hash.update(&data);
    hash.finalize().to_hex()[..8].to_owned()
}

/// `key=value` pairs of `--set`.
fn pairs(set: &[String]) -> Result<Vec<(String, String)>> {
    set.iter()
        .map(|s| {
            let (k, v) = s.split_once('=').with_context(|| format!("--set {s}: not key=value"))?;
            Ok((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect()
}

/// `clancy run`'s arguments for the benchmark: those given (`--execute`
/// added where missing), else the game folder's executable.
fn run_arguments(given: &[String]) -> Result<Vec<String>> {
    let mut args = vec!["run".to_owned()];
    if given.is_empty() {
        let game = std::env::var_os("CLANCY_GAME_DIR").context("no arguments for `clancy run` and CLANCY_GAME_DIR is not set")?;
        args.push(PathBuf::from(game).join("game_scarlett_master.exe").display().to_string());
    } else {
        args.extend(given.iter().cloned());
    }
    if !args.iter().any(|a| a == "--execute") {
        args.push("--execute".to_owned());
    }
    Ok(args)
}

/// The run's lines that do not need the game: the build, the system, the card.
fn system_lines(r: &mut BenchResult) {
    r.set("clancy", crate::header::build_name());
    r.set("commit", crate::header::commit());
    let system = crate::header::system();
    if let Some((name, bytes, vendor, _, _, _, card, _)) = clancy_hle::host_adapter() {
        r.set("card", name);
        r.set("vendor", format!("{vendor:#06x}"));
        r.set("card_vram_mb", bytes >> 20);
        if let Some(driver) = &card.driver {
            r.set("driver", driver);
        }
    }
    if let Some(cpu) = system.cpu.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        r.set("cpu", cpu);
    }
    if let Some(n) = system.logical_processors {
        r.set("threads", n);
    }
    if let Some((physical, _)) = system.memory {
        r.set("ram_mb", physical >> 20);
    }
    if let Some((major, minor, build)) = system.windows {
        r.set("os", format!("Windows {major}.{minor} build {build}"));
    }
    if system.wine.is_some() {
        r.set("wine", "yes");
    }
}

/// The value after `--console` in `clancy run`'s arguments.
fn console_of(args: &[String]) -> Option<&str> {
    args.windows(2).find(|w| w[0] == "--console").map(|w| w[1].as_str())
}

/// Runs the benchmark: the result to `--out` and to standard output.
pub(crate) fn run(o: Options) -> Result<()> {
    let cfg = clancy_core::Config::load()?;
    let id = title_id();
    let folder = format!("{id:08X}");
    let script = if Path::new(&o.route).is_file() {
        std::fs::read_to_string(&o.route).with_context(|| format!("reading the route {}", o.route))?
    } else {
        super::route_script(&o.route, o.timeout + o.warmup + o.seconds)
            .with_context(|| format!("no route {} (routes: {}, or an input script's file)", o.route, super::ROUTES.join(", ")))?
    };
    let route_name = if Path::new(&o.route).is_file() { "file" } else { o.route.as_str() };
    let out = match o.out.clone() {
        Some(out) => out,
        None => {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            cfg.data_dir.join(&folder).join("benchmarks").join(format!("bench-{stamp}.txt"))
        }
    };
    // The log and the frames' CSV go beside the result, by its name.
    if out.extension().is_some_and(|e| ["log", "csv"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
        bail!("--out {}: the game's log and the frames' CSV take .log and .csv beside the result; give it another ending", out.display());
    }
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
    }
    let set = pairs(&o.set)?;
    clancy_hle::settings::check_values(&set).map_err(|e| anyhow::anyhow!("--set: {e}"))?;
    let set = with_forced(set);
    let args = run_arguments(&o.run_args)?;
    // The scene, read whole and checked before anything is copied or started.
    let scene = match &o.scene {
        Some(path) => Some(super::scene::read(path, id).map_err(|why| Refused { code: "bad_scene", exit: BAD_SCENE, why: format!("the scene: {why}") })?),
        None => None,
    };

    // Not with a game open: the card shared, the figures are not the PC's, and two games may run
    // it out of memory and stop the player's own.
    if game_running(mutex_exists(GAME_MUTEX), &other_clancy_processes()) {
        return Err(Refused { code: "game_running", exit: GAME_RUNNING, why: "the game is running: close it first".to_owned() }.into());
    }
    // The copy of the player's data the run plays on, removed however this ends.
    let temp = std::env::temp_dir();
    remove_leftovers(&temp, alive);
    let from = cfg.data_dir.join(&folder);
    // With a scene, the player's saves stay where they are: the scene's save takes their place.
    let own_saves = scene.is_none();
    let scene_bytes = scene.as_ref().map_or(0, super::scene::Scene::bytes);
    room_for(data_size(&from, own_saves)? + scene_bytes, clancy_hle::modules::storage::disk_free(&temp), &temp)?;
    let mut scratch = Scratch::new(&temp)?;
    scratch.keep = o.keep_data;
    let data = scratch.path.join("data");
    let title = data.join(&folder);
    let mut copied = copy_data(&from, &title, own_saves)?;
    // Whose options of the title's menus the scene's run has: the player's, or none (the title's
    // own defaults).
    let mut scene_options = "none";
    if let Some(scene) = &scene {
        // The player's own options of the title's menus beside the scene's save.
        let options = super::scene::player_options(&from, id);
        scene_options = if options.is_some() { "player" } else { "none" };
        copied += super::scene::install(scene, &title.join("saves"), options.as_deref(), id).context("placing the scene's save in the copy")?;
        for (entry, why) in &scene.skipped {
            tracing::info!(entry = %entry, why = %why, "benchmark: a scene's entry passed over");
        }
    }
    let tomls = [Some(cfg.data_dir.join("clancy.toml")), cfg.data_dir.parent().map(|p| p.join("clancy.toml"))];
    if let Some(toml) = tomls.into_iter().flatten().find(|t| t.is_file()) {
        std::fs::copy(&toml, data.join("clancy.toml"))?;
    }
    let settings = title.join("settings.ini");
    clancy_hle::settings::write_values(&settings, &set).map_err(|e| anyhow::anyhow!("--set: {e}"))?;
    let place = scene.as_ref().map_or_else(|| place_of(&title.join("saves")), super::scene::Scene::place);
    let route = scratch.path.join("route.script");
    std::fs::write(&route, script)?;
    let (metrics, phases) = (scratch.path.join("metrics.csv"), scratch.path.join("phases.csv"));

    let mut r = BenchResult::new();
    system_lines(&mut r);
    r.set("status", "running");
    r.set("route", route_name);
    r.set("seconds", o.seconds);
    r.set("warmup_s", o.warmup);
    r.set("place", &place);
    if let Some(scene) = &scene {
        r.set("scene_sha256", scene.sha256_hex());
        r.set("scene_options", scene_options);
    }

    let log = out.with_extension("log");
    let log_file = std::fs::File::create(&log).with_context(|| format!("making {}", log.display()))?;
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.args(&args)
        .env("CLANCY_DATA_DIR", &data)
        .env("CLANCY_METRICS", &metrics)
        .env("CLANCY_CARD_TIMES", "1")
        .env("CLANCY_CARD_PHASES_CSV", &phases)
        .env("CLANCY_INPUT_SCRIPT", &route)
        .stdin(std::process::Stdio::null())
        .stdout(log_file.try_clone()?)
        .stderr(log_file);
    // A variable wins over the file: one that fixes an option of `--set` is not passed on, and
    // what the others say is what the run had.
    let mut by_variable = clancy_hle::settings::fixed_by_variables(&|name| std::env::var(name).ok());
    by_variable.retain(|(key, name, _)| {
        let asked = set.iter().any(|(k, _)| clancy_game::settings::renamed_key(k).unwrap_or(k) == *key);
        if asked {
            cmd.env_remove(name);
            if *key == "resolution" {
                cmd.env_remove("CLANCY_NATIVE_OUTPUT").env_remove("CLANCY_NATIVE_SIZE");
            }
        }
        !asked
    });
    // The forced options' variables say what the file says (theirs were taken off above).
    cmd.env("CLANCY_WEATHER_FIX", "0");
    tracing::info!(copied_mb = copied >> 20, "benchmark: starting the game on a copy of the data");
    let started = Instant::now();
    let mut game = Game::start(&mut cmd)?;
    let _ = std::fs::write(scratch.path.join(GAME_PID), game.child.id().to_string());
    let watched = watch(&mut game.child, &metrics, &phases, &o, started);
    drop(game);
    let (outcome, frames, rows) = watched;

    // The settings the run had (the copy's, as the game left them).
    let mut config = clancy_hle::settings::kept_values(&settings);
    if !by_variable.is_empty() {
        let list: Vec<String> = by_variable.iter().map(|(key, var, _)| format!("{key}={var}")).collect();
        r.set("by_variable", list.join(","));
    }
    for (key, _, value) in by_variable {
        if let Some(line) = config.iter_mut().find(|(k, _)| *k == key) {
            line.1 = value;
        }
    }
    let console = console_of(&args).map(str::to_owned).or_else(|| clancy_hle::settings::menu_value(&settings, "console"));
    r.set("console", console.as_deref().unwrap_or("default"));
    // The size the game drew at, as its log says; the settings' only where it does not.
    let logged = std::fs::read(&log).ok().and_then(|bytes| output_size_in_log(&String::from_utf8_lossy(&bytes)));
    let resolution_from = if logged.is_some() { "game" } else { "settings" };
    let resolution = logged.unwrap_or_else(|| config.iter().find(|(k, _)| *k == "resolution").map_or("default", |(_, v)| v.as_str()).to_owned());
    r.set("resolution", resolution);
    r.set("resolution_from", resolution_from);
    for (key, value) in &config {
        r.set(&format!("config.{key}"), value);
    }
    let world = stats::world_at(&frames);
    if let Some(w) = world {
        r.set("world_s", format!("{:.1}", w / 1000.0));
    }
    let status = fill(&mut r, &outcome, &frames, &rows);
    r.set("status", status);
    if status == "ok" {
        r.set("share_code", result::share_code(&r));
    }
    std::fs::write(&out, r.text()).with_context(|| format!("writing {}", out.display()))?;
    let _ = std::fs::copy(&metrics, out.with_extension("csv"));
    print!("{}", r.text());
    println!("result\t{}", out.display());
    if o.keep_data {
        println!("kept\t{}", scratch.path.display());
    }
    if status != "ok" {
        bail!("the benchmark did not finish: {status} (the game's log: {})", log.display());
    }
    Ok(())
}

/// The figures of the outcome into `r`; its status.
fn fill(r: &mut BenchResult, outcome: &Outcome, frames: &[Frame], rows: &[PhaseRow]) -> &'static str {
    let (from_ms, to_ms, (first, last)) = match *outcome {
        Outcome::Measured { from_ms, to_ms, reports } => (from_ms, to_ms, reports),
        Outcome::NoWorld => return "no_world",
        Outcome::Exited(code) => {
            r.set("exit_code", code.map_or_else(|| "-".to_owned(), |c| c.to_string()));
            return "exited";
        }
        Outcome::Stalled => return "stalled",
    };
    let Some(s) = stats::stats(frames, from_ms, to_ms) else {
        return "no_frames";
    };
    r.set("fps_of", "title_frames");
    r.set("frames", s.frames);
    r.set("fps_avg", format!("{:.1}", s.fps_avg));
    r.set("fps_p1_low", format!("{:.1}", s.fps_p1_low));
    r.set("frame_ms_avg", format!("{:.2}", s.ms_avg));
    r.set("frame_ms_p50", format!("{:.2}", s.ms_p50));
    r.set("frame_ms_p99", format!("{:.2}", s.ms_p99));
    r.set("hitches_50ms", s.hitches);
    // The reports inside the stretch; with none (a stretch under a report's 5 s), the last one.
    let card = stats::card(rows, first + 1, last).or_else(|| stats::card(rows, last, last));
    if let Some(c) = card {
        r.set("card_ms_avg", format!("{:.2}", c.graphics_ms));
        r.set("compute_ms_avg", format!("{:.2}", c.compute_ms));
        r.set("card_reports", c.reports);
        for (i, (name, ms)) in c.phases.iter().take(5).enumerate() {
            r.set(&format!("phase.{}", i + 1), format!("{ms:.2} {name}"));
        }
    }
    r.set("draws_p50", s.draws_p50);
    r.set("vram_used_max_mb", s.vram_used_max_mb);
    r.set("vram_budget_mb", s.vram_budget_mb);
    r.set("ram_commit_max_mb", s.ram_commit_max_mb);
    "ok"
}

/// Watches the run until the stretch is measured, or it cannot be.
fn watch(
    child: &mut std::process::Child,
    metrics: &Path,
    phases: &Path,
    o: &Options,
    started: Instant,
) -> (Outcome, Vec<Frame>, Vec<PhaseRow>) {
    let (mut metrics, mut phases) = (Tail::new(metrics.to_owned()), Tail::new(phases.to_owned()));
    let (mut frames, mut rows) = (Vec::<Frame>::new(), Vec::<PhaseRow>::new());
    let mut columns: Option<Columns> = None;
    let mut first_report = None;
    let mut grew = Instant::now();
    let stall = Duration::from_secs(120);
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if let Ok(Some(status)) = child.try_wait() {
            return (Outcome::Exited(status.code()), frames, rows);
        }
        let before = frames.len();
        for line in metrics.lines() {
            match &columns {
                None => columns = Columns::from_header(&line),
                Some(c) => frames.extend(c.frame(&line)),
            }
        }
        rows.extend(phases.lines().iter().filter_map(|l| stats::phase_row(l)));
        let reports = rows.last().map_or(0, |r| r.report);
        if frames.len() > before {
            grew = Instant::now();
        } else if grew.elapsed() > stall && !frames.is_empty() {
            return (Outcome::Stalled, frames, rows);
        }
        let Some(world) = stats::world_at(&frames) else {
            if started.elapsed() > Duration::from_secs(o.timeout.into()) {
                return (Outcome::NoWorld, frames, rows);
            }
            continue;
        };
        let from_ms = world + f64::from(o.warmup) * 1000.0;
        let to_ms = from_ms + f64::from(o.seconds) * 1000.0;
        let last = frames.last().map_or(0.0, |f| f.time_ms);
        if last >= from_ms && first_report.is_none() {
            first_report = Some(reports);
        }
        if last >= to_ms {
            return (Outcome::Measured { from_ms, to_ms, reports: (first_report.unwrap_or(reports), reports) }, frames, rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-bench-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_data_is_copied_without_its_temp_folder() {
        let d = dir("copy");
        let from = d.join("from");
        std::fs::create_dir_all(from.join("saves").join("u1")).unwrap();
        std::fs::create_dir_all(from.join("TEMP")).unwrap();
        std::fs::write(from.join("settings.ini"), "[picture]\n").unwrap();
        std::fs::write(from.join("saves").join("u1").join("a.sav"), b"old").unwrap();
        std::fs::write(from.join("TEMP").join("crash.dmp"), b"dump").unwrap();
        let to = d.join("to");
        assert_eq!(copy_data(&from, &to, true).unwrap(), 13);
        assert!(to.join("settings.ini").is_file() && to.join("saves").join("u1").join("a.sav").is_file());
        assert!(!to.join("TEMP").exists());
        assert_eq!(data_size(&from, true).unwrap(), 13);
        assert_eq!(copy_data(&d.join("missing"), &d.join("to2"), true).unwrap(), 0);
        // A scene's run: the player's saves stay out of the copy, their settings come along.
        let scene_copy = d.join("to3");
        assert_eq!(copy_data(&from, &scene_copy, false).unwrap(), 10);
        assert!(scene_copy.join("settings.ini").is_file() && !scene_copy.join("saves").exists());
        assert_eq!(data_size(&from, false).unwrap(), 10);
        // Saves in a junction elsewhere: the player's run refuses them, a scene's leaves them out.
        let elsewhere = d.join("elsewhere");
        std::fs::rename(from.join("saves"), &elsewhere).unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(from.join("saves")).arg(&elsewhere).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        assert!(data_size(&from, true).is_err());
        assert_eq!(data_size(&from, false).unwrap(), 10);
        assert_eq!(copy_data(&from, &d.join("to4"), false).unwrap(), 10);
        assert!(!d.join("to4").join("saves").exists());
        std::fs::remove_dir(from.join("saves")).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_weather_fix_is_off_in_every_run_over_what_was_asked() {
        let forced = with_forced(vec![("upscaler_mode".into(), "quality".into()), ("weather_fix".into(), "on".into())]);
        assert_eq!(forced, [("upscaler_mode".to_owned(), "quality".to_owned()), ("weather_fix".to_owned(), "off".to_owned())]);
        assert_eq!(with_forced(Vec::new()), [("weather_fix".to_owned(), "off".to_owned())]);
        // Values the settings file takes.
        clancy_hle::settings::check_values(&with_forced(Vec::new())).unwrap();
        let d = dir("forced");
        let settings = d.join("settings.ini");
        std::fs::write(&settings, "[picture]\nweather_fix = on\n").unwrap();
        clancy_hle::settings::write_values(&settings, &with_forced(Vec::new())).unwrap();
        let kept = clancy_hle::settings::kept_values(&settings);
        assert_eq!(kept.iter().find(|(k, _)| *k == "weather_fix").map(|(_, v)| v.as_str()), Some("off"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A save as the title's containers are written: version `v` of `container` with its data,
    /// the manifest last.
    fn save(saves: &Path, container: &str, v: u64, data: &[u8]) {
        let dir = saves.join("0009000000000001").join("00000000-0000-0000-0000-00007952987a").join(container).join(format!("v{v}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0"), data).unwrap();
        std::fs::write(dir.join("1"), b"same in every version").unwrap();
        std::fs::write(dir.join("blobs"), 2u32.to_le_bytes()).unwrap();
        std::fs::write(dir.join("manifest"), container.as_bytes()).unwrap();
        // Each written later than the one before, whatever the clock's steps.
        std::thread::sleep(Duration::from_millis(30));
    }

    #[test]
    fn two_saves_of_one_slot_are_two_places_and_the_same_save_is_one() {
        let d = dir("place");
        let saves = d.join("saves");
        assert_eq!(place_of(&saves), "none");
        save(&saves, "SARC0015~f3ad35e1a05a7da0", 24, b"in the city");
        let city = place_of(&saves);
        assert_eq!((city.len(), city == "none"), (8, false));
        assert_eq!(place_of(&saves), city);
        // The same slot saved elsewhere: only the data differs, the manifest is the same.
        save(&saves, "SARC0015~f3ad35e1a05a7da0", 25, b"on the beach");
        let beach = place_of(&saves);
        assert_ne!(beach, city);
        // The profile and the settings, written last, are no place.
        save(&saves, "Player~333dc56ddffd8ea0", 7, b"profile");
        save(&saves, "SettingsProfileSettings~0b4e25fca06268d0", 2, b"settings");
        assert_eq!(place_of(&saves), beach);
        // Another slot saved after: the start continues it. By number, not by name: v9 is before v25.
        save(&saves, "SARC0000~f3a9b4e1a0576c96", 9, b"in the hills");
        save(&saves, "SARC0000~f3a9b4e1a0576c96", 10, b"by the river");
        let river = place_of(&saves);
        assert!(river != beach && river != city);
        // A copy of the saves is the same place.
        let copy = d.join("copy");
        copy_data(&saves, &copy, true).unwrap();
        assert_eq!(place_of(&copy), river);
        // Not the plain hash of the file, which others could look for.
        assert_ne!(river, blake3::hash(b"by the river").to_hex()[..8].to_owned());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_copy_goes_whatever_stops_the_run() {
        let d = dir("scratch");
        let stopped = || -> Result<()> {
            let scratch = Scratch::new(&d)?;
            std::fs::create_dir_all(scratch.path.join("data"))?;
            std::fs::write(scratch.path.join("data").join("save"), b"copied")?;
            bail!("the disk is full")
        };
        assert!(stopped().is_err());
        let path = d.join(format!("{SCRATCH}{}", std::process::id()));
        assert!(!path.exists());
        let mut kept = Scratch::new(&d).unwrap();
        kept.keep = true;
        drop(kept);
        assert!(path.is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn leftovers_go_only_when_their_benchmark_and_game_ended() {
        let d = dir("left");
        for (name, game) in [("clancy-bench-10", None), ("clancy-bench-11", Some("21")), ("clancy-bench-12", Some("22")), ("clancy-bench-13", None), ("clancy-bench-mine", None)] {
            std::fs::create_dir_all(d.join(name).join("data")).unwrap();
            if let Some(game) = game {
                std::fs::write(d.join(name).join(GAME_PID), game).unwrap();
            }
        }
        // 13 still runs; 12's game was left open.
        remove_leftovers(&d, |pid| [13, 22].contains(&pid));
        let left = |name: &str| d.join(name).is_dir();
        assert!(!left("clancy-bench-10") && !left("clancy-bench-11"));
        assert!(left("clancy-bench-12") && left("clancy-bench-13") && left("clancy-bench-mine"));
        assert!(alive(std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_running_game_is_told_by_its_mark_or_its_memory() {
        assert!(!game_running(false, &[]));
        // The launcher's short commands hold little.
        assert!(!game_running(false, &[(10, 40 << 20), (11, 300 << 20)]));
        assert!(game_running(false, &[(10, 40 << 20), (12, 9 << 30)]));
        assert!(game_running(true, &[]));
        // The mark, under a name of the test's own.
        let name = format!("Local\\clancy-bench-test-{}", std::process::id());
        assert!(!mutex_exists(&name));
        hold_mutex(&name);
        assert!(mutex_exists(&name));
        // This process is never counted among the others.
        assert!(other_clancy_processes().iter().all(|(pid, _)| *pid != std::process::id()));
    }

    #[test]
    fn the_game_ends_when_the_benchmark_is_ended_by_force() {
        // A process of the system's that waits half a minute, in a job; the job's handle closed as
        // a killed benchmark's would be.
        let job = Job::new().unwrap();
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/c", "ping", "-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null());
        let mut child = cmd.spawn().unwrap();
        job.add(&child).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the process outlived its job");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn the_output_size_is_the_games_own() {
        let given = "settings       x: 9 of 123 options set\nresolution     the title's output size this run: 2560x1440 from C:\\d\\settings.ini\nsettings       the title's own values: resolution=3840x2160, frame_rate=30\n";
        assert_eq!(output_size_in_log(given).as_deref(), Some("2560x1440"));
        let own = "resolution     the title's output size this run: the title's own, its saved setting\nsettings       the title's own values: resolution=1920x1080, frame_rate=30\n";
        assert_eq!(output_size_in_log(own).as_deref(), Some("1920x1080"));
        let variable = "resolution     the title's output size this run: 3440x1440 from CLANCY_RESOLUTION\n";
        assert_eq!(output_size_in_log(variable).as_deref(), Some("3440x1440"));
        assert_eq!(output_size_in_log("nothing here\n"), None);
    }

    #[test]
    fn a_copy_that_does_not_fit_is_refused_before_it_starts() {
        let place = Path::new("T:/temp");
        let refused = room_for(40 << 20, Some(SPARE_BYTES), place).unwrap_err();
        assert!(refused.to_string().contains("not enough space"));
        let refused = refused.downcast::<Refused>().unwrap();
        assert_eq!((refused.code, refused.exit), ("no_space", NO_SPACE));
        assert!(room_for(40 << 20, Some(SPARE_BYTES + (40 << 20)), place).is_ok());
        assert!(room_for(40 << 20, None, place).is_ok());
    }

    #[test]
    fn a_tail_gives_whole_lines_as_they_come() {
        let d = dir("tail");
        let path = d.join("m.csv");
        let mut tail = Tail::new(path.clone());
        assert!(tail.lines().is_empty());
        std::fs::write(&path, "a,b\n1,2\n3,").unwrap();
        assert_eq!(tail.lines(), ["a,b", "1,2"]);
        std::fs::write(&path, "a,b\n1,2\n3,4\n").unwrap();
        assert_eq!(tail.lines(), ["3,4"]);
        assert!(tail.lines().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_run_arguments_always_execute_and_set_pairs_are_read() {
        let args = run_arguments(&["G:\\game\\game_scarlett_master.exe".into(), "--console".into(), "series-s".into()]).unwrap();
        assert_eq!(args, ["run", "G:\\game\\game_scarlett_master.exe", "--console", "series-s", "--execute"]);
        assert_eq!(console_of(&args), Some("series-s"));
        let args = run_arguments(&["g.exe".into(), "--execute".into()]).unwrap();
        assert_eq!(args.iter().filter(|a| *a == "--execute").count(), 1);
        assert_eq!(pairs(&["upscaler_mode = quality".into()]).unwrap(), [("upscaler_mode".to_owned(), "quality".to_owned())]);
        assert!(pairs(&["upscaler_mode".into()]).is_err());
    }

    #[test]
    fn the_figures_go_in_only_for_a_measured_stretch() {
        let frames: Vec<Frame> = (1..=200)
            .map(|i| Frame { time_ms: i as f64 * 20.0, frame_ms: 20.0, draws: 3000, ram_commit_mb: 1, vram_used_mb: 2, vram_budget_mb: 3 })
            .collect();
        let rows = vec![
            stats::phase_row("1,50,queue,18.0,0,0,\"graphics\"").unwrap(),
            stats::phase_row("2,50,queue,19.0,0,0,\"graphics\"").unwrap(),
            stats::phase_row("2,50,phase,9.0,1,1,\"lighting\"").unwrap(),
        ];
        let mut r = BenchResult::new();
        let measured = Outcome::Measured { from_ms: 1000.0, to_ms: 3000.0, reports: (1, 2) };
        assert_eq!(fill(&mut r, &measured, &frames, &rows), "ok");
        assert_eq!(r.get("fps_avg"), Some("50.0"));
        assert_eq!(r.get("frames"), Some("100"));
        assert_eq!(r.get("card_ms_avg"), Some("19.00"));
        assert_eq!(r.get("phase.1"), Some("9.00 lighting"));
        assert_eq!(r.get("draws_p50"), Some("3000"));
        let mut r = BenchResult::new();
        assert_eq!(fill(&mut r, &Outcome::Exited(Some(3)), &frames, &rows), "exited");
        assert_eq!(r.get("exit_code"), Some("3"));
        assert!(r.get("fps_avg").is_none());
    }
}
