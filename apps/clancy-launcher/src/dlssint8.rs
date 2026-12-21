//! DLSS INT8, experimental and off by default: a third-party runtime package (MIT, by its author;
//! NVIDIA's signed DLLs and kernels derived from NVIDIA's inside it, under their own terms) that
//! runs DLSS Super Resolution and Ray Reconstruction with INT8 networks on RTX 20 and 30 cards and
//! can give them DLSS frame generation. `clancy.exe` loads it when asked (`CLANCY_DLSS_INT8`,
//! `CLANCY_DLSS_INT8_DIR`, `CLANCY_DLSS_INT8_FG`); the launcher fetches it from the author's pinned
//! release, offered only on an NVIDIA RTX 20 or 30 card whose `clancy.exe` can load it
//! ([`crate::caps::DLSS_INT8`]). Clancy's zip carries none of it.
//!
//! - The release's length is asked first; the zip goes into a new work folder of its own (the
//!   process id and the time in its name) and is checked against its size and SHA-256 before
//!   anything is read from it.
//! - Its central directory is read first: a name outside its folder (`..`, a root, a drive), a
//!   link, or a name under one of the members (`version.dll/x`) anywhere in it refuses the whole
//!   archive (a zip slip), and each of the ten members must be there once, at its size.
//! - Only those ten are unpacked (`tar`), each checked against its size and SHA-256, copied into
//!   `dlss-int8.new` beside `clancy.exe` (`version.dll` as `dlssg_sm86.dll`, a name Windows never
//!   loads by itself), checked again there, with the manifest; that folder then takes the place
//!   of `dlss-int8` by a rename. A failure before it leaves `dlss-int8` as it was.
//! - Turning it off removes the files of the manifest that are still the pinned ones, and the
//!   package's own settings file and logs (`clancy.exe` and the package write them again); a file
//!   changed since is moved to `dlss-int8.bad-<time>`, so that the next install finds its way free.
//!   Nothing is removed or moved through a link or a junction. The folder goes with them unless
//!   something else is in it, which stays.
//! - The window never reads the files itself (some 220 MB): what was checked is kept by size and
//!   time ([`SEEN`]), filled by the install and by a thread of its own ([`warm`]).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, anyhow, bail};

use crate::paths::Layer;
use crate::settings::Settings;
use crate::update::Progress;

pub const VERSION: &str = "0.4.3-bugfix2";
/// The release's zip, from its author's GitHub.
pub const URL: &str = "https://github.com/sdli1995/dlssg_for_sm86/releases/download/0.4.3-bugfix2/dlssg-release-0.4.3-bugfix2-x64.zip";
/// The zip's size and SHA-256.
pub const SIZE: u64 = 145_644_848;
const SHA: &str = "032735C063D372D52961CA4583D449FA2F800BE74D5D6373DA3EE9B574BC0860";
/// The zip's name in the work folder (what the footer shows while it downloads).
const ZIP_NAME: &str = "dlss-int8-0.4.3-bugfix2.zip";

/// The package's folder, beside `clancy.exe` (the one `clancy.exe` takes by default too).
pub const DIR: &str = "dlss-int8";
/// What the launcher put in it, each file with its SHA-256.
pub const MANIFEST: &str = "dlss-int8-installed.txt";
/// The package's settings file, which `clancy.exe` writes, and the folder of its logs.
const INI: &str = "dlssg_sm86.ini";
const LOGS: &str = r"dlssg_sm86\logs";

/// The choices of `launcher.ini`: the switch, the mode and whether the package makes the frames.
pub const KEY: &str = "dlss_int8";
pub const MODE_KEY: &str = "dlss_int8_mode";
pub const FG_KEY: &str = "dlss_int8_fg";
/// The modes `clancy.exe` takes, with the text key of each one's label; the first is the default.
pub const MODES: [(&str, &str); 6] = [
    ("auto-performance", "v_int8_auto_perf"),
    ("auto-precision", "v_int8_auto_prec"),
    ("m-perf", "v_int8_m_perf"),
    ("m-int8", "v_int8_m_prec"),
    ("l-perf", "v_int8_l_perf"),
    ("l-int8", "v_int8_l_prec"),
];
/// The oldest NVIDIA driver the package runs its frame generation and Ray Reconstruction on.
pub const DRIVER_MIN: u32 = 580;

/// A file taken from the zip: its name there (`/` between folders), its name in the package's
/// folder, its size and its SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Member<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub size: u64,
    pub sha: &'a str,
}

/// What a zip must be (its size and SHA-256) and what is taken from it.
#[derive(Clone, Copy, Debug)]
pub struct Pinned<'a> {
    pub size: u64,
    pub sha: &'a str,
    pub members: &'a [Member<'a>],
}

/// The ten files installed; nothing else of the zip (its other proxies, XeSS's kernels, its own
/// settings file, its documents).
pub const MEMBERS: [Member<'static>; 10] = [
    Member { from: "version.dll", to: "dlssg_sm86.dll", size: 881_952, sha: "898190FE1521027CD6B3A2A881A2558A993BE7DBF9C94EC90C6128E36F634A56" },
    Member { from: "dlssg_sm86/backend/sm86_backend.dll", to: r"dlssg_sm86\backend\sm86_backend.dll", size: 2_794_784, sha: "2E73FF16DB16CF75BD9AECFDBE918520C112DB4595572602BAB0BE311E472FDB" },
    Member { from: "dlssg_sm86/kernels/fg_kernels.dll", to: r"dlssg_sm86\kernels\fg_kernels.dll", size: 19_995_936, sha: "1B98A185873EDEFBFAC0FBC2874B1DA85289B84C963D340F87C7CC5E7EAFF7B3" },
    Member { from: "dlssg_sm86/runtime/nvngx_dlssg.dll", to: r"dlssg_sm86\runtime\nvngx_dlssg.dll", size: 7_506_544, sha: "CADEE1AA6DB3907BABDC3285DA2AEBC4553D92B89C38BA3EAE8ABD8BBA1BEA72" },
    Member { from: "dlssg_sm86/sr/nvngx_dlss.dll", to: r"dlssg_sm86\sr\nvngx_dlss.dll", size: 74_187_376, sha: "858CCFF96360C3098DB9264CD6F13D04A027E09B6CE7AD5BBC297570E824B4F2" },
    Member { from: "dlssg_sm86/sr/sr_kernels.dll", to: r"dlssg_sm86\sr\sr_kernels.dll", size: 24_449_824, sha: "DA77FB2EE39137145545511B68A179C85942B32615DDC615DCC4807A9C48801C" },
    Member { from: "dlssg_sm86/rr/nvngx_dlssd.dll", to: r"dlssg_sm86\rr\nvngx_dlssd.dll", size: 79_669_360, sha: "8BE37E0DA7A04852A84E45315F7D231CA59A3C3C71F6B4EA9680E883966B3CBF" },
    Member { from: "dlssg_sm86/rr/rr_kernels.dll", to: r"dlssg_sm86\rr\rr_kernels.dll", size: 7_882_528, sha: "66450C1E516C8341323ADB95EB4B872B8165EE6BEC0EDC0C7919368C94D4CC7A" },
    Member { from: "THIRD_PARTY_NOTICES.txt", to: "THIRD_PARTY_NOTICES.txt", size: 11_299, sha: "4963071AAD4988B4B2323A35EB36AE0FBB23FABA3D50BE03CF0D85313F5206B9" },
    // The MIT licence asks for its notice beside the files.
    Member { from: "LICENSE.md", to: "LICENSE.md", size: 1_065, sha: "7537220F50C6430D953EDA8BFF01F0817014E604CB3607F3B62C786D070D8570" },
];

pub const PINNED: Pinned<'static> = Pinned { size: SIZE, sha: SHA, members: &MEMBERS };

/// The package's author, as the release's address names it (said in the question before the
/// download).
pub fn author() -> &'static str {
    URL.split('/').nth(3).unwrap_or("")
}

/// Whether the package is offered for a card (its real name, as the launcher reads it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// An NVIDIA RTX 20 or 30 (Turing, Ampere): offered.
    Here,
    /// An NVIDIA RTX 40 or newer (Ada, Blackwell): DLSS and its frame generation run there
    /// natively (a line says so).
    Native,
    /// Any other card (AMD, Intel, an older NVIDIA, unknown): nothing is shown.
    Hidden,
}

pub fn offer(gpu: &str) -> Offer {
    let g = gpu.to_ascii_uppercase();
    let words: Vec<&str> = g.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |w: &str| words.contains(&w);
    if !(has("NVIDIA") || has("GEFORCE") || has("QUADRO")) || !has("RTX") {
        return Offer::Hidden;
    }
    // The workstation cards of Ada and Blackwell are numbered like the older series ("RTX 2000 Ada
    // Generation", "RTX 3500 Ada Generation Laptop GPU", "RTX PRO 6000 Blackwell"): sm_89 and newer.
    if has("ADA") || has("BLACKWELL") || words.windows(2).any(|w| w == ["RTX", "PRO"]) {
        return Offer::Native;
    }
    // An "A" after the number ("GeForce RTX 3050 A Laptop GPU"): an Ada chip (AD106) in an older series.
    if words.windows(3).any(|w| w[0] == "RTX" && w[1].len() == 4 && w[1].bytes().all(|b| b.is_ascii_digit()) && w[2] == "A") {
        return Offer::Native;
    }
    // "Quadro RTX 4000" to 8000: Turing, whatever their number says.
    if words.windows(2).any(|w| w == ["QUADRO", "RTX"]) {
        return Offer::Here;
    }
    match crate::system::rtx_series(gpu) {
        Some(2 | 3) => Offer::Here,
        Some(n) if n >= 4 => Offer::Native,
        _ => Offer::Hidden,
    }
}

/// An NVIDIA driver's version (`580`) from Windows' number for it (`32.0.15.8097`): the last digit
/// of the third part and the fourth part; `None` where it is not of that shape.
pub fn nvidia_driver(version: &str) -> Option<u32> {
    let parts: Vec<&str> = version.trim().split('.').collect();
    let [_, _, third, fourth] = parts.as_slice() else { return None };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(third) || !digits(fourth) || fourth.len() > 4 {
        return None;
    }
    let whole = format!("{}{:0>4}", &third[third.len() - 1..], fourth);
    whole[..3].parse().ok()
}

/// Whether the card's driver is an NVIDIA one older than [`DRIVER_MIN`]; not where it is unknown.
pub fn driver_too_old(hw: &crate::system::Hardware) -> bool {
    hw.driver.as_ref().filter(|d| d.page.contains("nvidia")).and_then(|d| nvidia_driver(&d.version)).is_some_and(|v| v < DRIVER_MIN)
}

/// The mode chosen, if `clancy.exe` takes it; another value (an older one, typed by hand) is the default.
pub fn mode_of(value: &str) -> &'static str {
    MODES.iter().map(|(v, _)| *v).find(|v| *v == value.trim()).unwrap_or(MODES[0].0)
}

/// The package's folder for `layer`.
pub fn folder(layer: &Layer) -> PathBuf {
    layer.bin.join(DIR)
}

/// What PLAY knows for the package, given by the window: the card the game runs on (its real
/// name; `None` before it was read), whether this folder's `clancy.exe` loads the package
/// ([`crate::caps::DLSS_INT8`]), and whether its files were checked ([`installed_cached`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    pub gpu: Option<String>,
    pub cap: bool,
    pub checked: bool,
}

/// Why the switch on gives no variables (a line for the game's log); `None` where it gives them,
/// or is off.
pub fn skipped(s: &Settings, gate: &Gate) -> Option<&'static str> {
    if !s.on(KEY) {
        return None;
    }
    match gate.gpu.as_deref() {
        None => Some("the card the game runs on was not read yet"),
        Some(g) if offer(g) != Offer::Here => Some("the card is not an NVIDIA RTX 20 or 30"),
        _ if !gate.cap => Some("this clancy.exe does not load it"),
        _ if !gate.checked => Some("its files are missing, changed or not checked yet"),
        _ => None,
    }
}

/// The variables the game starts with for the package: the mode, its folder `dir` and whether it
/// makes the frames, only with the switch on and everything of `gate` in place ([`skipped`]).
pub fn variables(s: &Settings, dir: &Path, gate: &Gate) -> Vec<(String, String)> {
    if !s.on(KEY) || skipped(s, gate).is_some() {
        return Vec::new();
    }
    vec![
        ("CLANCY_DLSS_INT8".to_owned(), mode_of(s.get(MODE_KEY)).to_owned()),
        ("CLANCY_DLSS_INT8_DIR".to_owned(), dir.display().to_string()),
        ("CLANCY_DLSS_INT8_FG".to_owned(), if s.on(FG_KEY) { "1" } else { "0" }.to_owned()),
    ]
}

/// Whether the variables `env` have the package make the generated frames.
pub fn makes_frames(env: &[(String, String)]) -> bool {
    env.iter().any(|(k, v)| k.eq_ignore_ascii_case("CLANCY_DLSS_INT8_FG") && v == "1")
}

/// Whether NVIDIA Streamline is to be fetched with the package: its frame generation is asked for
/// (it goes through Streamline) and Streamline is not here.
pub fn needs_streamline(s: &Settings, layer: Option<&Layer>) -> bool {
    s.on(FG_KEY) && !crate::play::has_streamline(layer)
}

/// The SHA-256s read, by file, size and time written (a file that could not be read is not kept:
/// it is read again at the next ask).
/// The window asks many times whether the package is installed, and must never read its 220 MB
/// itself. This is no security control: whoever can write in that folder can change `clancy.exe`
/// beside it as well; it only spares reading again what did not change.
type Seen = (PathBuf, u64, std::time::SystemTime, String);
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

/// `sha` kept for `path` as it is now (its size and time).
fn remember(path: &Path, sha: &str) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    let Ok(time) = meta.modified() else { return };
    if !meta.is_file() {
        return;
    }
    if let Ok(mut seen) = SEEN.lock() {
        seen.retain(|(p, ..)| p != path);
        seen.push((path.to_owned(), meta.len(), time, sha.to_ascii_uppercase()));
    }
}

/// The SHA-256 of the plain file `path` (not a link), read again only where its size or its time
/// changed. Reads the file: never on the window's thread.
fn sha_cached(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    let (len, time) = (meta.len(), meta.modified().ok()?);
    if let Ok(seen) = SEEN.lock()
        && let Some(hit) = seen.iter().find(|(p, l, t, _)| p == path && *l == len && *t == time)
    {
        return Some(hit.3.clone());
    }
    // Not read (in use, blocked): nothing kept, so that it is not taken for a changed file.
    let sha = clancy_net::sha256_file(path).ok()?;
    if let Ok(mut seen) = SEEN.lock() {
        seen.retain(|(p, ..)| p != path);
        seen.push((path.to_owned(), len, time, sha.clone()));
    }
    Some(sha)
}

/// Whether `path` is a plain file of `m`'s size and SHA-256, read now (not from [`SEEN`]).
fn matches_member(path: &Path, m: &Member) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == m.size) && clancy_net::sha256_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(m.sha))
}

/// Whether the package's ten files are in `dir`, each with its size and SHA-256. Reads what was not
/// read yet: for [`warm`]'s thread and the install's, never the window's.
fn installed(dir: &Path) -> bool {
    installed_with(dir, &MEMBERS)
}

fn installed_with(dir: &Path, members: &[Member]) -> bool {
    members.iter().all(|m| {
        let path = dir.join(m.to);
        std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() == m.size) && sha_cached(&path).is_some_and(|s| s.eq_ignore_ascii_case(m.sha))
    })
}

/// Whether the package's ten files are in `dir` with their SHA-256, from what was read: `None`
/// where a file was not read as it is now (then [`warm`] reads it). Reads no file: for the window.
pub fn installed_cached(dir: &Path) -> Option<bool> {
    installed_cached_with(dir, &MEMBERS)
}

fn installed_cached_with(dir: &Path, members: &[Member]) -> Option<bool> {
    let seen = SEEN.lock().ok()?;
    for m in members {
        let path = dir.join(m.to);
        let Ok(meta) = std::fs::symlink_metadata(&path) else { return Some(false) };
        if !meta.is_file() || meta.len() != m.size {
            return Some(false);
        }
        let time = meta.modified().ok()?;
        let hit = seen.iter().find(|(p, l, t, _)| *p == path && *l == meta.len() && *t == time)?;
        if !hit.3.eq_ignore_ascii_case(m.sha) {
            return Some(false);
        }
    }
    Some(true)
}

/// A check of the package's files under way ([`warm`]).
static WARMING: AtomicBool = AtomicBool::new(false);

/// Whether a check of the package's files is under way: once it has ended, a file still not known
/// ([`installed_cached`] `None`) could not be read, and PLAY goes on without the package.
pub fn warming() -> bool {
    WARMING.load(Ordering::Acquire)
}

/// The package's files in `dir` read on a thread of their own, once at a time, so that
/// [`installed_cached`] can answer.
pub fn warm(dir: PathBuf) {
    if WARMING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("dlss-int8-check".to_owned()).spawn(move || {
        let _ = installed(&dir);
        WARMING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        WARMING.store(false, Ordering::Release);
    }
}

/// A file the launcher installed, by its name in the package's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    sha: String,
}

/// The manifest: the version installed and each file with its SHA-256.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Manifest {
    version: Option<String>,
    files: Vec<Entry>,
}

impl Manifest {
    /// A name that is not one of `members`' is dropped: a changed manifest never has another file removed.
    fn parse(text: &str, members: &[Member]) -> Manifest {
        let mut m = Manifest::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "version" if !value.is_empty() => m.version = Some(value.to_owned()),
                "file" => {
                    let Some((sha, name)) = value.split_once(' ') else { continue };
                    let name = name.trim();
                    if sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && members.iter().any(|x| x.to.eq_ignore_ascii_case(name)) {
                        m.files.push(Entry { name: name.to_owned(), sha: sha.to_ascii_uppercase() });
                    }
                }
                _ => {}
            }
        }
        m
    }

    fn text(&self) -> String {
        let mut out = String::from(
            "# Written by the Clancy launcher: the DLSS INT8 package it installed here.\r\n\
             # Turning it off on the Mods page removes these files where they are unchanged.\r\n",
        );
        if let Some(v) = &self.version {
            out.push_str(&format!("version = {v}\r\n"));
        }
        for e in &self.files {
            out.push_str(&format!("file = {} {}\r\n", e.sha, e.name));
        }
        out
    }

    fn load(dir: &Path, members: &[Member]) -> Manifest {
        std::fs::read_to_string(dir.join(MANIFEST)).map(|t| Manifest::parse(&t, members)).unwrap_or_default()
    }

    fn has(&self, name: &str) -> bool {
        self.files.iter().any(|e| e.name.eq_ignore_ascii_case(name))
    }
}

/// Whether `path` is a link or a junction (any reparse point).
fn is_reparse(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0)
}

/// Whether `dir`, or a folder or file on the way from it to `rel`, is a link or a junction: nothing
/// is removed or moved through one.
fn through_link(dir: &Path, rel: &str) -> bool {
    let mut at = dir.to_path_buf();
    if is_reparse(&at) {
        return true;
    }
    for part in Path::new(rel).components() {
        at.push(part);
        if is_reparse(&at) {
            return true;
        }
    }
    false
}

/// A new folder in `parent`, made here (not one that was there): the process id and the time in
/// its name; never a link.
fn fresh_dir(parent: &Path, prefix: &str) -> Result<PathBuf> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    for n in 0..16u32 {
        let dir = parent.join(format!("{prefix}-{}-{nanos}-{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) if is_reparse(&dir) => bail!("{} is a link", dir.display()),
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
        }
    }
    bail!("no new folder could be made in {}", parent.display())
}

/// The files under `root` (from it, `\` between folders), each with whether it is a link (not
/// followed).
fn walk(root: &Path, rel: &str, out: &mut Vec<(String, bool)>) {
    let at = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
    let Ok(list) = std::fs::read_dir(at) else { return };
    for e in list.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name } else { format!("{rel}\\{name}") };
        match std::fs::symlink_metadata(e.path()) {
            Ok(m) if m.file_type().is_symlink() => out.push((r, true)),
            Ok(m) if m.is_dir() => walk(root, &r, out),
            Ok(_) => out.push((r, false)),
            Err(_) => {}
        }
    }
}

/// What is in the package's folder `dir` that is neither the launcher's (its manifest) nor the
/// package's own (its settings file, its logs): another copy of the package, someone's files. A
/// link is never the launcher's; `dir` that is no folder is all foreign.
fn foreign_files(dir: &Path, members: &[Member]) -> Vec<String> {
    match std::fs::symlink_metadata(dir) {
        Err(_) => return Vec::new(),
        Ok(m) if !m.is_dir() => return vec![DIR.to_owned()],
        Ok(_) => {}
    }
    let manifest = Manifest::load(dir, members);
    let logs = format!("{LOGS}\\").to_ascii_lowercase();
    let mut files = Vec::new();
    walk(dir, "", &mut files);
    files
        .into_iter()
        .filter(|(rel, link)| {
            let ours = rel.eq_ignore_ascii_case(MANIFEST) || rel.eq_ignore_ascii_case(INI) || rel.to_ascii_lowercase().starts_with(&logs) || manifest.has(rel);
            *link || !ours
        })
        .map(|(rel, _)| rel)
        .collect()
}

/// What is in `bin` of the package now, as the window may know it without reading the files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The ten files with their SHA-256; `None` while they are being checked ([`warm`]).
    pub installed: Option<bool>,
    /// Files there that the launcher did not install ([`foreign_files`]): nothing is installed over them.
    pub foreign: Vec<String>,
}

/// The package's state in `bin`; where its files were not checked as they are, a check is started.
pub fn state(bin: &Path) -> State {
    let dir = bin.join(DIR);
    if std::fs::symlink_metadata(&dir).is_err() {
        return State { installed: Some(false), foreign: Vec::new() };
    }
    let installed = installed_cached(&dir);
    if installed.is_none() {
        warm(dir.clone());
    }
    State { installed, foreign: foreign_files(&dir, &MEMBERS) }
}

/// An entry of a zip's central directory: its name as the zip has it, its size unpacked, whether
/// it is a folder and whether it is a link.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ZipEntry {
    name: String,
    size: u64,
    dir: bool,
    link: bool,
}

fn le16(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The entries of `zip`'s central directory, read before anything is unpacked. A zip64 archive is
/// not read (the package's is not one).
fn zip_entries(zip: &Path) -> Result<Vec<ZipEntry>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(zip).with_context(|| format!("opening {}", zip.display()))?;
    let len = file.metadata()?.len();
    let tail_len = len.min(22 + 0xFFFF);
    file.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    file.read_exact(&mut tail)?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|&i| tail[i..i + 4] == *b"PK\x05\x06").with_context(|| format!("{} is not a zip", zip.display()))?;
    let eocd = &tail[end..];
    let (count, cd_size, cd_at) = (le16(eocd, 10), le32(eocd, 12), le32(eocd, 16));
    if count == 0xFFFF || cd_size == u32::MAX || cd_at == u32::MAX {
        bail!("{} is a zip64 archive, which is not read here", zip.display());
    }
    if u64::from(cd_at) + u64::from(cd_size) > len {
        bail!("{}: its central directory is outside the file", zip.display());
    }
    file.seek(SeekFrom::Start(u64::from(cd_at)))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)?;
    let mut out = Vec::with_capacity(count);
    let mut at = 0usize;
    for _ in 0..count {
        if at + 46 > cd.len() || le32(&cd, at) != 0x0201_4B50 {
            bail!("{}: its central directory is damaged", zip.display());
        }
        let size = le32(&cd, at + 24);
        let (n, extra, comment) = (le16(&cd, at + 28), le16(&cd, at + 30), le16(&cd, at + 32));
        let attrs = le32(&cd, at + 38);
        let name_end = at + 46 + n;
        if name_end > cd.len() || size == u32::MAX {
            bail!("{}: its central directory is damaged", zip.display());
        }
        let name = String::from_utf8_lossy(&cd[at + 46..name_end]).into_owned();
        // A Unix mode of a link, or Windows' reparse point (a link or a junction).
        let link = (attrs >> 16) & 0o170_000 == 0o120_000 || attrs & 0x400 != 0;
        let dir = name.ends_with('/') || name.ends_with('\\');
        out.push(ZipEntry { name, size: u64::from(size), dir, link });
        at = name_end + extra + comment;
    }
    Ok(out)
}

/// Whether a zip with `entries` may be unpacked: no name outside its folder, no link and no name
/// under one of `members` (which `tar` would take with it) anywhere in it (a zip slip refuses the
/// whole archive), and each of `members` there once (whatever the case of its name), a file of
/// its size.
fn check_entries(entries: &[ZipEntry], members: &[Member]) -> Result<()> {
    for e in entries {
        let bare = if e.dir { &e.name[..e.name.len() - 1] } else { e.name.as_str() };
        if e.link || !crate::optiscaler::safe_name(bare) {
            bail!("the archive has {:?}, a name outside its folder or a link: nothing was installed", e.name);
        }
        let name = e.name.replace('\\', "/").to_ascii_lowercase();
        if let Some(m) = members.iter().find(|m| name.starts_with(&format!("{}/", m.from.to_ascii_lowercase()))) {
            bail!("the archive has {:?}, a name under {}: nothing was installed", e.name, m.from);
        }
    }
    for m in members {
        let same: Vec<&ZipEntry> = entries.iter().filter(|e| e.name.replace('\\', "/").eq_ignore_ascii_case(m.from)).collect();
        match same.as_slice() {
            [one] if !one.dir && one.size == m.size => {}
            [] => bail!("{} is not in the archive", m.from),
            [one] => bail!("{} in the archive is not the file expected ({} bytes)", m.from, one.size),
            _ => bail!("{} is in the archive more than once", m.from),
        }
    }
    Ok(())
}

/// Whether `zip` is the archive of `pinned`: its size, its SHA-256 and its entries ([`check_entries`]).
fn check_zip(zip: &Path, pinned: &Pinned) -> Result<()> {
    let len = std::fs::metadata(zip).with_context(|| format!("reading {}", zip.display()))?.len();
    let sha = clancy_net::sha256_file(zip)?;
    if len != pinned.size || !sha.eq_ignore_ascii_case(pinned.sha) {
        bail!("the archive is not the one expected (SHA-256 {sha}, {len} bytes): nothing was installed");
    }
    check_entries(&zip_entries(zip)?, pinned.members)
}

/// Why an install failed: the download (not reached, not the file expected) or this PC (a folder
/// not written, a file blocked by an antivirus, someone's files in the way). The window says the
/// two differently.
#[derive(Debug)]
pub enum Failed {
    Download(anyhow::Error),
    Local(anyhow::Error),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Download(e) | Failed::Local(e) => write!(f, "{e:#}"),
        }
    }
}

/// The members of `zip` unpacked into `x` (a new folder; only those, the zip checked first), each
/// checked against its size and SHA-256; their paths, in `members`' order.
fn unpack(zip: &Path, x: &Path, pinned: &Pinned, say: &dyn Fn(String)) -> std::result::Result<Vec<PathBuf>, Failed> {
    say("DLSS INT8: unpacking".to_owned());
    let names: Vec<String> = pinned.members.iter().map(|m| m.from.to_owned()).collect();
    clancy_net::unzip(zip, x, &names).map_err(Failed::Local)?;
    let mut got = Vec::with_capacity(pinned.members.len());
    for m in pinned.members {
        let path = x.join(m.from.replace('/', "\\"));
        // The archive passed its pinned SHA-256: a member that is not as pinned was changed here
        // (an antivirus, a disk), not by the download.
        if !matches_member(&path, m) {
            return Err(Failed::Local(anyhow!("{} failed its size or SHA-256 check once unpacked: nothing was installed", m.from)));
        }
        got.push(path);
    }
    Ok(got)
}

/// The members `got` (unpacked and checked) copied into `new` (made here) under their names, each
/// checked again there, and the manifest written last.
fn stage(new: &Path, pinned: &Pinned, got: &[PathBuf]) -> Result<()> {
    let _ = std::fs::remove_dir_all(new);
    std::fs::create_dir(new).with_context(|| format!("creating {}", new.display()))?;
    let mut manifest = Manifest { version: Some(VERSION.to_owned()), files: Vec::new() };
    for (m, from) in pinned.members.iter().zip(got) {
        let to = new.join(m.to);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(from, &to).with_context(|| format!("copying {} to {}", m.from, to.display()))?;
        if !matches_member(&to, m) {
            bail!("{} failed its SHA-256 check once copied (an antivirus may have changed or removed it)", m.to);
        }
        manifest.files.push(Entry { name: m.to.to_owned(), sha: m.sha.to_ascii_uppercase() });
    }
    std::fs::write(new.join(MANIFEST), manifest.text()).with_context(|| format!("writing {}", new.join(MANIFEST).display()))?;
    Ok(())
}

/// `new` in the place of `dest`: an install of before is moved aside first (its settings file
/// carried over, the player's lines in it kept), put back if the rename fails, then removed.
fn swap(new: &Path, dest: &Path) -> Result<()> {
    let old = dest.with_file_name(format!("{DIR}.old"));
    let _ = std::fs::remove_dir_all(&old);
    let had = std::fs::symlink_metadata(dest).is_ok();
    if had {
        let ini = dest.join(INI);
        if std::fs::symlink_metadata(&ini).is_ok_and(|m| m.is_file()) {
            let _ = std::fs::copy(&ini, new.join(INI));
        }
        if let Err(e) = std::fs::rename(dest, &old) {
            let _ = std::fs::remove_dir_all(new);
            return Err(e).with_context(|| format!("moving {} aside (is the game running?)", dest.display()));
        }
    }
    if let Err(e) = std::fs::rename(new, dest) {
        if had {
            let _ = std::fs::rename(&old, dest);
        }
        let _ = std::fs::remove_dir_all(new);
        return Err(e).with_context(|| format!("renaming {} to {}", new.display(), dest.display()));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Downloads the pinned release into a new work folder and installs it beside `clancy.exe` (`bin`);
/// the lines of what was done. The work folder is removed whatever happens. The release's length
/// is asked first and another one is not downloaded; the download itself cannot be cut at
/// [`SIZE`] (`clancy_net::download` has no way to stop it), its size and SHA-256 are checked after.
pub fn install(bin: &Path, progress: &Progress) -> std::result::Result<Vec<String>, Failed> {
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    if let Ok(len) = clancy_net::size(URL)
        && len != SIZE
    {
        return Err(Failed::Download(anyhow!("{URL} is {len} bytes, not {SIZE}: not downloaded")));
    }
    let work = fresh_dir(&std::env::temp_dir(), "clancy-dlss-int8").map_err(Failed::Local)?;
    let zip = work.join(ZIP_NAME);
    let result = crate::deps::save_checked_at_most(URL, &zip, SHA, SIZE, &say).map_err(Failed::Download).and_then(|()| install_zip(bin, &zip, &work, &PINNED, &say));
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// Installs the package from `zip` (checked against `pinned` first) into `bin\dlss-int8`, by way of
/// `bin\dlss-int8.new` and a rename; what is unpacked goes into a new folder in `work`. Nothing is
/// installed over files the launcher did not put there; on any failure `bin\dlss-int8` is as it
/// was. The files' SHA-256s, checked here, are kept for the window ([`installed_cached`]).
pub fn install_zip(bin: &Path, zip: &Path, work: &Path, pinned: &Pinned, say: &dyn Fn(String)) -> std::result::Result<Vec<String>, Failed> {
    let dest = bin.join(DIR);
    let foreign = foreign_files(&dest, pinned.members);
    if !foreign.is_empty() {
        return Err(Failed::Local(anyhow!("{} in {} were not put there by the launcher: nothing was installed", foreign.join(", "), dest.display())));
    }
    say("DLSS INT8: checking".to_owned());
    check_zip(zip, pinned).map_err(Failed::Download)?;
    let x = fresh_dir(work, "x").map_err(Failed::Local)?;
    let got = unpack(zip, &x, pinned, say)?;
    say("DLSS INT8: copying".to_owned());
    let new = bin.join(format!("{DIR}.new"));
    if let Err(e) = stage(&new, pinned, &got) {
        let _ = std::fs::remove_dir_all(&new);
        return Err(Failed::Local(e));
    }
    swap(&new, &dest).map_err(Failed::Local)?;
    // Just checked, then moved by a rename (which keeps their size and time).
    for m in pinned.members {
        remember(&dest.join(m.to), m.sha);
    }
    Ok(vec![format!("DLSS INT8 {VERSION}: installed in {} (the archive's SHA-256 and each file's checked)", dest.display())])
}

/// What turning it off did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub removed: Vec<String>,
    /// Changed since they were installed: moved to [`Removed::aside`], out of the next install's way.
    pub moved: Vec<String>,
    pub aside: Option<PathBuf>,
    /// Left where they are: not the launcher's, behind a link, or not movable.
    pub kept: Vec<String>,
}

/// Removes the package from `bin` ([`Removed`]): the files of its manifest that are still the
/// pinned ones; those changed since moved to a new `dlss-int8.bad-<process>-<time>` folder; the
/// package's settings file and logs; then the folders left empty, the package's own with them where
/// nothing else is in it. A file that cannot be read stays where it is. Reads the files: not on the
/// window's thread.
pub fn remove(bin: &Path) -> Result<Removed> {
    remove_with(&bin.join(DIR), &MEMBERS)
}

fn remove_with(dir: &Path, members: &[Member]) -> Result<Removed> {
    match std::fs::symlink_metadata(dir) {
        Err(_) => return Ok(Removed::default()),
        Ok(m) if !m.is_dir() || is_reparse(dir) => return Ok(Removed { kept: vec![DIR.to_owned()], ..Removed::default() }),
        Ok(_) => {}
    }
    // Made at the first file to move, new each time: a remove never writes into one of before.
    let mut aside: Option<PathBuf> = None;
    let mut manifest = Manifest::load(dir, members);
    let mut done = Removed::default();
    let mut files = std::mem::take(&mut manifest.files).into_iter();
    while let Some(e) = files.next() {
        let Some(m) = members.iter().find(|m| m.to.eq_ignore_ascii_case(&e.name)) else { continue };
        let path = dir.join(m.to);
        if std::fs::symlink_metadata(&path).is_err() {
            continue;
        }
        if through_link(dir, m.to) {
            done.kept.push(e.name);
            continue;
        }
        // The pinned file, not what the manifest says (a manifest can be written by anyone); one
        // that cannot be read is left alone.
        let Some(sha) = sha_cached(&path) else {
            done.kept.push(e.name);
            continue;
        };
        if sha.eq_ignore_ascii_case(m.sha) {
            if let Err(err) = std::fs::remove_file(&path) {
                // Still the launcher's, in the manifest: removed at the next try.
                manifest.files.push(e);
                manifest.files.extend(files.by_ref());
                let _ = std::fs::write(dir.join(MANIFEST), manifest.text());
                return Err(err).with_context(|| format!("removing {} (is the game running?)", path.display()));
            }
            done.removed.push(e.name);
        } else {
            if aside.is_none() {
                aside = dir.parent().and_then(|bin| fresh_dir(bin, &format!("{DIR}.bad")).ok());
            }
            let moved = aside.as_ref().is_some_and(|to| {
                let to = to.join(m.to);
                to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(&path, &to)).is_ok()
            });
            if moved {
                done.aside.clone_from(&aside);
                done.moved.push(e.name);
            } else {
                done.kept.push(e.name);
            }
        }
    }
    if !through_link(dir, INI) {
        let _ = std::fs::remove_file(dir.join(INI));
    }
    if through_link(dir, LOGS) {
        done.kept.push(LOGS.to_owned());
    } else {
        let _ = std::fs::remove_dir_all(dir.join(LOGS));
    }
    let _ = std::fs::remove_file(dir.join(MANIFEST));
    prune(dir);
    for name in foreign_files(dir, members) {
        if !done.kept.contains(&name) {
            done.kept.push(name);
        }
    }
    Ok(done)
}

/// The empty folders under `dir`, the deepest first, and `dir` itself if it is empty then.
fn prune(dir: &Path) {
    if let Ok(list) = std::fs::read_dir(dir) {
        for e in list.flatten() {
            if std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir()) {
                prune(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-launcher-int8-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    /// A zip of `entries` (name, bytes, a link), stored: as a release's tool writes it (a Windows
    /// file's mode, 0o100666), a link with a Unix link's mode.
    fn zip_of(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut out, mut cd) = (Vec::new(), Vec::new());
        let p16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let p32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        for (name, data, link) in entries {
            let at = out.len() as u32;
            let (crc, len) = (crc32(data), data.len() as u32);
            p32(&mut out, 0x0403_4B50);
            for x in [20u16, 0, 0, 0, 0x21] {
                p16(&mut out, x);
            }
            for x in [crc, len, len] {
                p32(&mut out, x);
            }
            p16(&mut out, name.len() as u16);
            p16(&mut out, 0);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            p32(&mut cd, 0x0201_4B50);
            let made_by: u16 = if *link { (3 << 8) | 20 } else { 20 };
            for x in [made_by, 20, 0, 0, 0, 0x21] {
                p16(&mut cd, x);
            }
            for x in [crc, len, len] {
                p32(&mut cd, x);
            }
            for x in [name.len() as u16, 0, 0, 0, 0] {
                p16(&mut cd, x);
            }
            p32(&mut cd, if *link { 0o120_777 << 16 } else { 0x81B6_0000 });
            p32(&mut cd, at);
            cd.extend_from_slice(name.as_bytes());
        }
        let cd_at = out.len() as u32;
        out.extend_from_slice(&cd);
        p32(&mut out, 0x0605_4B50);
        for x in [0u16, 0, entries.len() as u16, entries.len() as u16] {
            p16(&mut out, x);
        }
        p32(&mut out, cd.len() as u32);
        p32(&mut out, cd_at);
        p16(&mut out, 0);
        out
    }

    fn sha_of_bytes(dir: &Path, bytes: &[u8]) -> String {
        let p = dir.join("sha-of-bytes");
        std::fs::write(&p, bytes).unwrap();
        let sha = clancy_net::sha256_file(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        sha
    }

    /// A release of the package as a test makes it: the ten members under their names in the zip,
    /// each with bytes of its own, beside what a release also has (the other proxies, XeSS's
    /// kernels, its settings file, its documents) and `extra`.
    struct Fake {
        root: PathBuf,
        bin: PathBuf,
        work: PathBuf,
        zip: PathBuf,
        contents: Vec<Vec<u8>>,
        shas: Vec<String>,
    }

    impl Fake {
        fn new(name: &str, extra: &[(&str, &[u8], bool)]) -> Fake {
            let root = scratch(name);
            let (bin, work) = (root.join("bin"), root.join("work"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            let contents: Vec<Vec<u8>> = MEMBERS.iter().map(|m| format!("{} of the package, as a test has it", m.from).into_bytes()).collect();
            let shas = contents.iter().map(|c| sha_of_bytes(&root, c)).collect();
            let mut entries: Vec<(&str, &[u8], bool)> = vec![
                ("README.md", b"docs".as_slice(), false),
                ("alternatives/winmm.dll", b"another proxy".as_slice(), false),
                ("dlssg_sm86/xefg/xefg_kernels.dll", b"xefg".as_slice(), false),
                ("dlssg_sm86.ini", b"[General]\r\nEnabled=1\r\n".as_slice(), false),
            ];
            entries.extend(MEMBERS.iter().zip(&contents).map(|(m, c)| (m.from, c.as_slice(), false)));
            entries.extend_from_slice(extra);
            let zip = work.join("package.zip");
            std::fs::write(&zip, zip_of(&entries)).unwrap();
            Fake { root, bin, work, zip, contents, shas }
        }

        fn members(&self) -> Vec<Member<'_>> {
            MEMBERS.iter().zip(&self.shas).zip(&self.contents).map(|((m, sha), c)| Member { from: m.from, to: m.to, size: c.len() as u64, sha: sha.as_str() }).collect()
        }

        fn zip_sha(&self) -> (u64, String) {
            (std::fs::metadata(&self.zip).unwrap().len(), clancy_net::sha256_file(&self.zip).unwrap())
        }

        fn install(&self, members: &[Member]) -> std::result::Result<Vec<String>, Failed> {
            let (size, sha) = self.zip_sha();
            install_zip(&self.bin, &self.zip, &self.work, &Pinned { size, sha: &sha, members }, &|_| {})
        }

        fn dir(&self) -> PathBuf {
            self.bin.join(DIR)
        }

        /// Nothing of an install in `bin`: no package's folder, no folder of one under way.
        fn nothing_installed(&self) -> bool {
            std::fs::read_dir(&self.bin).unwrap().count() == 0
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_ten_members_are_installed_under_their_names_and_nothing_else() {
        let f = Fake::new("install", &[]);
        let members = f.members();
        let lines = f.install(&members).unwrap();
        assert!(lines[0].contains("installed"), "{lines:?}");
        let dir = f.dir();
        for (m, c) in members.iter().zip(&f.contents) {
            assert_eq!(std::fs::read(dir.join(m.to)).unwrap(), *c, "{}", m.to);
        }
        // The proxy under its private name, never as version.dll; none of the rest of the zip.
        assert_eq!(std::fs::read(dir.join("dlssg_sm86.dll")).unwrap(), f.contents[0]);
        for not in ["version.dll", "alternatives", "README.md", INI, r"dlssg_sm86\xefg"] {
            assert!(!dir.join(not).exists(), "{not}");
        }
        let mut files = Vec::new();
        walk(&dir, "", &mut files);
        assert_eq!(files.len(), 11, "the ten and the manifest: {files:?}");
        let manifest = Manifest::load(&dir, &members);
        assert_eq!((manifest.version.as_deref(), manifest.files.len()), (Some(VERSION), 10));
        // Known to the window at once, with no file read again.
        assert_eq!(installed_cached_with(&dir, &members), Some(true));
        assert!(installed_with(&dir, &members));
        assert!(foreign_files(&dir, &members).is_empty());
        // Nothing left beside it: no folder of the install, no folder of before.
        assert_eq!(std::fs::read_dir(&f.bin).unwrap().count(), 1);
        // The real table does not take these files.
        assert!(!installed(&dir));
        assert_eq!(installed_cached(&dir), Some(false));
    }

    #[test]
    fn an_archive_or_a_member_not_the_one_expected_installs_nothing() {
        let f = Fake::new("wrong-sha", &[]);
        let members = f.members();
        let (size, _) = f.zip_sha();
        let other = "00".repeat(32);
        let e = install_zip(&f.bin, &f.zip, &f.work, &Pinned { size, sha: &other, members: &members }, &|_| {}).unwrap_err();
        assert!(matches!(e, Failed::Download(_)) && format!("{e:#}").contains("not the one expected"), "{e:#}");
        assert!(f.nothing_installed());
        // The pinned archive's own SHA-256 does not take this zip either.
        assert!(matches!(install_zip(&f.bin, &f.zip, &f.work, &PINNED, &|_| {}), Err(Failed::Download(_))));
        assert!(f.nothing_installed());
        // The zip as expected, one member not.
        let mut wrong = members.clone();
        let bad = "AB".repeat(32);
        wrong[3].sha = &bad;
        // The archive passed its SHA-256: a member not as pinned was changed here, not downloaded so.
        let e = f.install(&wrong).unwrap_err();
        assert!(matches!(e, Failed::Local(_)) && format!("{e:#}").contains(MEMBERS[3].from), "{e:#}");
        assert!(f.nothing_installed());
        // A member of another size is refused before anything is unpacked.
        let mut wrong = members.clone();
        wrong[1].size += 1;
        assert!(matches!(f.install(&wrong), Err(Failed::Download(_))));
        assert!(f.nothing_installed());
    }

    #[test]
    fn a_name_outside_the_folder_or_a_link_refuses_the_whole_archive() {
        let slips = [("../evil.dll", false), ("/evil.dll", false), ("C:/evil.dll", false), ("dlssg_sm86/../../evil.dll", false), (r"..\evil.dll", false), ("dlssg_sm86/runtime/link.dll", true)];
        for (n, (name, link)) in slips.into_iter().enumerate() {
            let f = Fake::new(&format!("slip-{n}"), &[(name, b"evil".as_slice(), link)]);
            let e = f.install(&f.members()).unwrap_err();
            assert!(format!("{e:#}").contains("outside its folder or a link"), "{name}: {e:#}");
            assert!(f.nothing_installed(), "{name}");
            // Not unpacked at all: the work folder holds the zip alone, nothing beside it.
            assert_eq!(std::fs::read_dir(&f.work).unwrap().count(), 1, "{name}");
            assert!(!f.root.join("evil.dll").exists(), "{name}");
        }
        // A name under a member, which tar would take with it.
        let f = Fake::new("slip-under", &[("version.dll/evil.dll", b"evil".as_slice(), false)]);
        let e = f.install(&f.members()).unwrap_err();
        assert!(format!("{e:#}").contains("a name under version.dll"), "{e:#}");
        assert!(f.nothing_installed());
        drop(f);
        // The check alone: a folder's entry is fine, a member twice (any case), missing, of another
        // size, or with a name under it, is not.
        let e = |name: &str, size: u64| ZipEntry { name: name.into(), size, dir: name.ends_with('/'), link: false };
        let m = [Member { from: "a/b.dll", to: r"a\b.dll", size: 3, sha: "" }];
        assert!(check_entries(&[e("a/", 0), e("a/b.dll", 3)], &m).is_ok());
        assert!(check_entries(&[e("a/b.dll", 3), e("A/B.DLL", 3)], &m).is_err());
        assert!(check_entries(&[e("a/c.dll", 3)], &m).is_err());
        assert!(check_entries(&[e("a/b.dll", 4)], &m).is_err());
        assert!(check_entries(&[e("a/b.dll", 3), e("", 0)], &m).is_err());
        assert!(check_entries(&[e("a/b.dll", 3), e("A/B.dll/", 0)], &m).is_err());
        assert!(check_entries(&[e("a/b.dll", 3), e(r"a\b.dll\x", 1)], &m).is_err());
    }

    #[test]
    fn a_failed_install_leaves_the_one_before_as_it_was() {
        let f = Fake::new("atomic", &[]);
        let members = f.members();
        f.install(&members).unwrap();
        let dir = f.dir();
        std::fs::write(dir.join(INI), b"[General]\r\nmine=1\r\n").unwrap();
        // A member not as expected: the install of before stays whole, nothing of this one is left.
        let mut wrong = members.clone();
        let bad = "CD".repeat(32);
        wrong[9].sha = &bad;
        assert!(f.install(&wrong).is_err());
        assert!(installed_with(&dir, &members));
        assert_eq!(std::fs::read_dir(&f.bin).unwrap().count(), 1, "no .new, no .old");
        // A folder of an install under way that cannot be made (a file in its place): the same,
        // and said as this PC's failure, not the download's.
        let new = f.bin.join(format!("{DIR}.new"));
        std::fs::write(&new, b"in the way").unwrap();
        assert!(matches!(f.install(&members), Err(Failed::Local(_))));
        assert!(installed_with(&dir, &members));
        std::fs::remove_file(&new).unwrap();
        // Installed again over itself: the player's settings file goes on.
        f.install(&members).unwrap();
        assert_eq!(std::fs::read(dir.join(INI)).unwrap(), b"[General]\r\nmine=1\r\n");
        assert_eq!(std::fs::read_dir(&f.bin).unwrap().count(), 1);
        // The rename that fails puts the folder of before back.
        let gone = f.bin.join("never-made");
        assert!(swap(&gone, &dir).is_err());
        assert!(installed_with(&dir, &members) && !f.bin.join(format!("{DIR}.old")).exists());
    }

    #[test]
    fn files_the_launcher_did_not_put_there_block_the_install() {
        let f = Fake::new("foreign", &[]);
        let members = f.members();
        let dir = f.dir();
        std::fs::create_dir_all(dir.join("dlssg_sm86")).unwrap();
        std::fs::write(dir.join("dlssg_sm86.dll"), b"another copy").unwrap();
        let e = f.install(&members).unwrap_err();
        assert!(matches!(e, Failed::Local(_)) && format!("{e:#}").contains("not put there by the launcher"), "{e:#}");
        assert_eq!(std::fs::read(dir.join("dlssg_sm86.dll")).unwrap(), b"another copy");
        // The package's settings file and logs alone are its own, not someone's.
        std::fs::remove_file(dir.join("dlssg_sm86.dll")).unwrap();
        std::fs::create_dir_all(dir.join(LOGS)).unwrap();
        std::fs::write(dir.join(LOGS).join("dlssg_sm86.log"), b"log").unwrap();
        std::fs::write(dir.join(INI), b"ini").unwrap();
        assert!(foreign_files(&dir, &members).is_empty());
        f.install(&members).unwrap();
        assert!(installed_with(&dir, &members));
    }

    #[test]
    fn a_changed_file_is_no_longer_installed() {
        let f = Fake::new("changed", &[]);
        let members = f.members();
        f.install(&members).unwrap();
        let dir = f.dir();
        assert_eq!(installed_cached_with(&dir, &members), Some(true));
        // Another size: known at once, nothing read.
        std::fs::write(dir.join(r"dlssg_sm86\sr\nvngx_dlss.dll"), b"changed by someone, and longer than before it").unwrap();
        assert_eq!(installed_cached_with(&dir, &members), Some(false));
        assert!(!installed_with(&dir, &members));
        // The same size, other bytes: not known until it is read again (off the window's thread).
        let same = vec![b'x'; members[2].size as usize];
        std::fs::write(dir.join(members[2].to), &same).unwrap();
        std::fs::write(dir.join(r"dlssg_sm86\sr\nvngx_dlss.dll"), &f.contents[4]).unwrap();
        assert_eq!(installed_cached_with(&dir, &members), None);
        assert!(!installed_with(&dir, &members));
        assert_eq!(installed_cached_with(&dir, &members), Some(false));
        std::fs::remove_file(dir.join(members[2].to)).unwrap();
        assert_eq!(installed_cached_with(&dir, &members), Some(false));
    }

    #[test]
    fn turning_off_removes_the_launchers_files_and_moves_the_changed_ones_aside() {
        let f = Fake::new("remove", &[]);
        let members = f.members();
        f.install(&members).unwrap();
        let dir = f.dir();
        // What clancy.exe and the package write there.
        std::fs::write(dir.join(INI), b"[General]\r\nEnabled=1\r\n").unwrap();
        std::fs::create_dir_all(dir.join(LOGS)).unwrap();
        std::fs::write(dir.join(LOGS).join("dlssg_sm86.log"), b"install").unwrap();
        let r = remove_with(&dir, &members).unwrap();
        assert_eq!((r.removed.len(), r.moved.len(), r.kept.len()), (10, 0, 0), "{r:?}");
        assert!(!dir.exists(), "the folder goes with them");
        // Again: nothing to do.
        assert_eq!(remove_with(&dir, &members).unwrap(), Removed::default());
        // Someone's file stays, with the folder; a file changed since is moved aside, so that the
        // next install is not held by it; the rest goes.
        f.install(&members).unwrap();
        std::fs::write(dir.join("mine.txt"), b"mine").unwrap();
        std::fs::write(dir.join("LICENSE.md"), b"edited").unwrap();
        std::fs::write(dir.join(INI), b"ini").unwrap();
        let r = remove_with(&dir, &members).unwrap();
        let aside = r.aside.clone().expect("a folder for what was moved");
        assert_eq!((r.removed.len(), r.moved.clone(), r.kept.clone()), (9, vec!["LICENSE.md".to_owned()], vec!["mine.txt".to_owned()]));
        assert!(aside.parent() == Some(f.bin.as_path()) && aside.file_name().unwrap().to_string_lossy().starts_with(&format!("{DIR}.bad-")), "{}", aside.display());
        assert_eq!(std::fs::read(aside.join("LICENSE.md")).unwrap(), b"edited");
        let mut left = Vec::new();
        walk(&dir, "", &mut left);
        assert_eq!(left, [("mine.txt".to_owned(), false)]);
        // A manifest that names a file outside the table is not followed.
        std::fs::write(dir.join(MANIFEST), format!("file = {} ..\\..\\clancy.exe\r\n", "AB".repeat(32))).unwrap();
        assert!(Manifest::load(&dir, &members).files.is_empty());
        // One whose SHA-256 is someone's: what counts is the pinned file's.
        std::fs::remove_file(dir.join("mine.txt")).unwrap();
        std::fs::remove_file(dir.join(MANIFEST)).unwrap();
        f.install(&members).unwrap();
        let lie = Manifest { version: Some(VERSION.into()), files: members.iter().map(|m| Entry { name: m.to.into(), sha: "EF".repeat(32) }).collect() };
        std::fs::write(dir.join(MANIFEST), lie.text()).unwrap();
        let r = remove_with(&dir, &members).unwrap();
        assert_eq!((r.removed.len(), r.moved.len()), (10, 0), "{r:?}");
        assert!(!dir.exists());
    }

    /// Two removes one after the other, each with a file changed: each goes into a folder of its
    /// own, and the first one's is not written over.
    #[test]
    fn each_remove_moves_into_a_new_folder() {
        let f = Fake::new("aside-twice", &[]);
        let members = f.members();
        let mut asides = Vec::new();
        for text in [b"first edit".as_slice(), b"second edit".as_slice()] {
            f.install(&members).unwrap();
            std::fs::write(f.dir().join("LICENSE.md"), text).unwrap();
            let r = remove_with(&f.dir(), &members).unwrap();
            assert_eq!(r.moved, ["LICENSE.md"], "{r:?}");
            asides.push(r.aside.unwrap());
        }
        assert_ne!(asides[0], asides[1]);
        assert_eq!(std::fs::read(asides[0].join("LICENSE.md")).unwrap(), b"first edit");
        assert_eq!(std::fs::read(asides[1].join("LICENSE.md")).unwrap(), b"second edit");
    }

    /// A file that cannot be read (held by another program) is no changed file: nothing about it
    /// is kept for the window, and a remove leaves it where it is.
    #[test]
    fn a_file_that_cannot_be_read_is_neither_kept_as_changed_nor_moved() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = Fake::new("unreadable", &[]);
        let members = f.members();
        f.install(&members).unwrap();
        let dir = f.dir();
        let held = dir.join(members[4].to);
        // A newer time than the one the install kept: read again.
        std::fs::write(&held, &f.contents[4]).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
        assert!(!installed_with(&dir, &members));
        assert_ne!(installed_cached_with(&dir, &members), Some(true));
        let r = remove_with(&dir, &members).unwrap();
        assert!(!r.moved.contains(&members[4].to.to_owned()), "{r:?}");
        assert!(held.is_file(), "left where it is");
        drop(lock);
        // Free again: read, and as pinned (nothing of the failure was kept).
        assert_eq!(sha_cached(&held).as_deref(), Some(members[4].sha));
    }

    #[test]
    fn nothing_is_a_link_where_none_was_made_and_work_folders_are_new() {
        let root = scratch("links");
        std::fs::create_dir_all(root.join(r"a\b")).unwrap();
        std::fs::write(root.join(r"a\b\c.dll"), b"c").unwrap();
        assert!(!through_link(&root, r"a\b\c.dll") && !through_link(&root, r"a\missing.dll"));
        let one = fresh_dir(&root, "w").unwrap();
        let two = fresh_dir(&root, "w").unwrap();
        assert!(one != two && one.is_dir() && two.is_dir());
        assert!(one.file_name().unwrap().to_string_lossy().starts_with(&format!("w-{}-", std::process::id())));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn offered_on_nvidia_rtx_20_and_30_said_on_40_and_50_and_hidden_elsewhere() {
        for gpu in [
            "NVIDIA GeForce RTX 3060",
            "NVIDIA GeForce RTX 2080 Ti",
            "NVIDIA GeForce RTX 3080 Laptop GPU",
            // Turing's workstation cards, whatever their number says.
            "Quadro RTX 4000",
            "NVIDIA Quadro RTX 5000",
            "Quadro RTX 6000",
            "NVIDIA Quadro RTX 8000",
            "Quadro RTX 5000 with Max-Q Design",
        ] {
            assert_eq!(offer(gpu), Offer::Here, "{gpu}");
        }
        for gpu in [
            "NVIDIA GeForce RTX 4070",
            "NVIDIA GeForce RTX 5090",
            // Ada and Blackwell, numbered like the older series.
            "NVIDIA RTX 2000 Ada Generation",
            "NVIDIA RTX 2000E Ada Generation",
            "NVIDIA RTX 3000 Ada Generation Laptop GPU",
            "NVIDIA RTX 3500 Ada Generation Laptop GPU",
            "NVIDIA RTX 6000 Ada Generation",
            "NVIDIA RTX PRO 6000 Blackwell Workstation Edition",
            "NVIDIA RTX PRO 2000 Blackwell",
            "NVIDIA RTX PRO 3000 Blackwell Generation Laptop GPU",
            // An Ada chip (AD106) in the 30 series.
            "NVIDIA GeForce RTX 3050 A Laptop GPU",
        ] {
            assert_eq!(offer(gpu), Offer::Native, "{gpu}");
        }
        for gpu in ["AMD Radeon RX 7900 XTX", "Intel(R) Arc(TM) A770 Graphics", "NVIDIA GeForce GTX 1080", "NVIDIA RTX A4000", "Quadro P4000", "?", ""] {
            assert_eq!(offer(gpu), Offer::Hidden, "{gpu}");
        }
    }

    #[test]
    fn the_variables_go_only_with_the_switch_on_the_card_the_command_and_the_files_checked() {
        let dir = Path::new(r"C:\Clancy\bin\dlss-int8");
        let gate = Gate { gpu: Some("NVIDIA GeForce RTX 3070".into()), cap: true, checked: true };
        let mut s = Settings::default();
        assert_eq!((s.get(KEY), s.get(MODE_KEY), s.get(FG_KEY)), ("off", "auto-performance", "off"));
        assert!(variables(&s, dir, &gate).is_empty(), "off by default");
        assert_eq!(skipped(&s, &gate), None);
        s.set(KEY, "on");
        let v = variables(&s, dir, &gate);
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(v, [pair("CLANCY_DLSS_INT8", "auto-performance"), pair("CLANCY_DLSS_INT8_DIR", r"C:\Clancy\bin\dlss-int8"), pair("CLANCY_DLSS_INT8_FG", "0")]);
        assert!(!makes_frames(&v));
        for other in [
            Gate { checked: false, ..gate.clone() },
            Gate { cap: false, ..gate.clone() },
            Gate { gpu: None, ..gate.clone() },
            Gate { gpu: Some("NVIDIA GeForce RTX 4090".into()), ..gate.clone() },
            Gate { gpu: Some("NVIDIA RTX 2000 Ada Generation".into()), ..gate.clone() },
            Gate { gpu: Some("AMD Radeon RX 6800".into()), ..gate.clone() },
            Gate { gpu: Some("Intel(R) Arc(TM) B580".into()), ..gate.clone() },
        ] {
            assert!(variables(&s, dir, &other).is_empty(), "{other:?}");
            assert!(skipped(&s, &other).is_some(), "{other:?}");
        }
        s.set(MODE_KEY, "l-int8");
        s.set(FG_KEY, "on");
        let v = variables(&s, dir, &gate);
        assert_eq!((v[0].1.as_str(), v[2].1.as_str()), ("l-int8", "1"));
        assert!(makes_frames(&v));
        s.set(MODE_KEY, "turbo");
        assert_eq!(variables(&s, dir, &gate)[0].1, "auto-performance", "an unknown mode is the default");
        // The first mode is the default of launcher.ini.
        assert_eq!(MODES[0].0, crate::settings::default_of(MODE_KEY).unwrap());
    }

    #[test]
    fn streamline_is_asked_for_with_the_packages_frame_generation() {
        let root = scratch("streamline");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let layer = Layer { exe: bin.join("clancy.exe"), bin: bin.clone(), replace: None, home: root.clone(), data: root.join("data") };
        let mut s = Settings::default();
        s.set(KEY, "on");
        assert!(!needs_streamline(&s, Some(&layer)));
        s.set(FG_KEY, "on");
        assert!(needs_streamline(&s, Some(&layer)));
        std::fs::create_dir_all(bin.join("streamline")).unwrap();
        std::fs::write(bin.join("streamline").join("sl.interposer.dll"), b"sl").unwrap();
        assert!(!needs_streamline(&s, Some(&layer)), "already here");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_nvidia_driver_is_read_from_windows_number() {
        assert_eq!(nvidia_driver("32.0.15.8097"), Some(580));
        assert_eq!(nvidia_driver("31.0.15.6636"), Some(566));
        assert_eq!(nvidia_driver("32.0.15.9186"), Some(591));
        assert_eq!(nvidia_driver("27.21.14.5671"), Some(456));
        for odd in ["", "580.97", "1.2.3", "32.0.15.x", "32.0.15.123456"] {
            assert_eq!(nvidia_driver(odd), None, "{odd}");
        }
        assert!(!author().is_empty() && URL.ends_with(".zip") && URL.contains(VERSION));
    }

    /// The pinned zip, installed as the window installs it, from where it was downloaded by hand
    /// (`CLANCY_DLSS_INT8_ZIP`); skipped otherwise. Nothing is downloaded.
    #[test]
    fn the_pinned_zip_installs_its_ten_files() {
        let Some(zip) = std::env::var_os("CLANCY_DLSS_INT8_ZIP").map(PathBuf::from) else { return };
        let root = scratch("pinned");
        let (bin, work) = (root.join("bin"), root.join("work"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        install_zip(&bin, &zip, &work, &PINNED, &|_| {}).unwrap();
        assert!(installed(&bin.join(DIR)));
        assert_eq!(installed_cached(&bin.join(DIR)), Some(true));
        let r = remove(&bin).unwrap();
        assert_eq!((r.removed.len(), r.kept.len()), (10, 0));
        assert!(!bin.join(DIR).exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
