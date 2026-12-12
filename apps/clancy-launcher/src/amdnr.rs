//! AMDNR (<https://github.com/3zwr1/AMD-NR---OptiScaler>): OptiScaler built for AMD Radeon cards,
//! with neural rendering (the Mochi runtime), FSR 4 and XeFG multi-frame generation, installed
//! from the Mods page on AMD cards (docs/frame-generation.md, section 2b).
//!
//! - Its release is not pinned here: AMDNR publishes a build every few days and keeps no older
//!   one at a fixed address. The launcher asks GitHub's API for the repository's releases, takes
//!   the newest one that has the core package (`AMDNR-v<version>.zip`) and, where the same release
//!   has it, the Mochi runtime (`AMDNR-Mochi-<version>.zip`), and checks each download against its
//!   size and the SHA-256 GitHub lists for it (the asset's `digest`, or a `<name>.sha256` asset
//!   beside it). A package without either is not installed.
//! - Every file of the packages goes into `bin` (beside `clancy.exe`) as the package has it, but
//!   `OptiScaler.dll`, which goes in as `dxgi.dll`, and the programs and scripts (`.exe`, `.bat`,
//!   `.cmd`, `.ps1`, ...: AMDNR's own launcher's), which are left out. `OptiScaler.ini` gets the
//!   lines of [`INI_KEYS`] (the FidelityFX calls clancy makes are what it answers; no GPU spoofing,
//!   clancy picks its paths by the card's real maker); the rest stays as shipped.
//! - What was installed, each file with its SHA-256, is kept in `bin\amdnr-installed.txt`:
//!   turning it off removes those files where they are unchanged, nothing else. A file of the
//!   package that the launcher did not put there (another OptiScaler, the launcher's own NVIDIA
//!   OptiScaler, another mod's `dxgi.dll`) is never written over: nothing is installed then.
//!   Clancy's own files and folders (`clancy.exe`, `D3D12\`, `fsr\`, `dlss\`, `streamline\`, ...)
//!   are never written nor removed, whatever a package or the manifest names.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::update::Progress;

pub const REPO: &str = "https://github.com/3zwr1/AMD-NR---OptiScaler";
pub const PAGE: &str = "https://github.com/3zwr1/AMD-NR---OptiScaler/releases/latest";
/// The newest releases, prereleases with them (AMDNR's builds are tagged `Alpha…`).
const RELEASES_API: &str = "https://api.github.com/repos/3zwr1/AMD-NR---OptiScaler/releases?per_page=50";
const MANIFEST: &str = "amdnr-installed.txt";
/// What is said of AMDNR beside its files.
const NOTICE_NAME: &str = "AMDNR-Clancy.txt";
/// The lines of `OptiScaler.ini` set at install (section, key, value); the rest stays as shipped.
pub const INI_KEYS: [(&str, &str, &str); 3] = [
    // clancy's upscaler and frame generation are AMD's FidelityFX API, loaded from `bin\fsr`.
    ("Inputs", "UseFfxInputs", "true"),
    // Spoofing the card as NVIDIA's would send clancy down its DLSS and Streamline paths.
    ("Spoofing", "Dxgi", "false"),
    ("Spoofing", "Vulkan", "false"),
];

/// Extensions never taken from a package: programs and scripts (AMDNR's own launcher's).
const SKIPPED: [&str; 12] = ["exe", "bat", "cmd", "ps1", "psm1", "sh", "vbs", "js", "reg", "lnk", "msi", "scr"];
/// Clancy's own names in `bin`: a package's file there, or a manifest's line naming one, is
/// refused (compared without regard to case; a folder's name ends in `\`).
const RESERVED: [&str; 15] = [
    "clancy.exe",
    "clancy.pdb",
    "D3D12\\",
    "fsr\\",
    "dlss\\",
    "streamline\\",
    "dittosr\\",
    "mfg\\",
    "mods\\",
    "shader-replace\\",
    "optiscaler-licenses\\",
    "optiscaler-installed.txt",
    MANIFEST,
    "launcher.ini",
    "controls.ini",
];

/// The release found: its tag, and the packages taken from it (the core one first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub packages: Vec<Package>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Upper-case hex.
    pub sha: Option<String>,
    /// A `<name>.sha256` asset of the same release, where there is no `digest`.
    pub sha_url: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// GitHub's answer: a JSON reader of just what it needs (the launcher has no JSON library).

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.get(key),
            _ => None,
        }
    }
    fn str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a,
            _ => &[],
        }
    }
    fn truth(&self) -> bool {
        matches!(self, Json::Bool(true))
    }
}

struct Reader<'a> {
    s: &'a [u8],
    at: usize,
    depth: u32,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.at < self.s.len() && matches!(self.s[self.at], b' ' | b'\t' | b'\r' | b'\n') {
            self.at += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        self.ws();
        (self.s.get(self.at) == Some(&c)).then(|| self.at += 1)
    }
    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        self.s[self.at..].starts_with(w.as_bytes()).then(|| {
            self.at += w.len();
            v
        })
    }
    fn value(&mut self) -> Option<Json> {
        self.ws();
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let v = match *self.s.get(self.at)? {
            b'{' => {
                self.at += 1;
                let mut m = BTreeMap::new();
                if self.eat(b'}').is_none() {
                    loop {
                        self.ws();
                        let Json::Str(k) = self.string()? else { return None };
                        self.eat(b':')?;
                        let v = self.value()?;
                        m.insert(k, v);
                        if self.eat(b',').is_some() {
                            continue;
                        }
                        self.eat(b'}')?;
                        break;
                    }
                }
                Json::Obj(m)
            }
            b'[' => {
                self.at += 1;
                let mut a = Vec::new();
                if self.eat(b']').is_none() {
                    loop {
                        a.push(self.value()?);
                        if self.eat(b',').is_some() {
                            continue;
                        }
                        self.eat(b']')?;
                        break;
                    }
                }
                Json::Arr(a)
            }
            b'"' => self.string()?,
            b't' => self.word("true", Json::Bool(true))?,
            b'f' => self.word("false", Json::Bool(false))?,
            b'n' => self.word("null", Json::Null)?,
            _ => {
                let start = self.at;
                while self.at < self.s.len() && matches!(self.s[self.at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.at += 1;
                }
                Json::Num(std::str::from_utf8(&self.s[start..self.at]).ok()?.parse().ok()?)
            }
        };
        self.depth -= 1;
        Some(v)
    }
    fn string(&mut self) -> Option<Json> {
        if self.s.get(self.at) != Some(&b'"') {
            return None;
        }
        self.at += 1;
        let mut out: Vec<u16> = Vec::new();
        let mut bytes: Vec<u8> = Vec::new();
        let flush = |bytes: &mut Vec<u8>, out: &mut Vec<u16>| -> Option<()> {
            out.extend(std::str::from_utf8(bytes).ok()?.encode_utf16());
            bytes.clear();
            Some(())
        };
        loop {
            let c = *self.s.get(self.at)?;
            self.at += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    flush(&mut bytes, &mut out)?;
                    let e = *self.s.get(self.at)?;
                    self.at += 1;
                    match e {
                        b'u' => {
                            let hex = std::str::from_utf8(self.s.get(self.at..self.at + 4)?).ok()?;
                            out.push(u16::from_str_radix(hex, 16).ok()?);
                            self.at += 4;
                        }
                        b'n' => out.push(u16::from(b'\n')),
                        b't' => out.push(u16::from(b'\t')),
                        b'r' => out.push(u16::from(b'\r')),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        other => out.push(u16::from(other)),
                    }
                }
                _ => bytes.push(c),
            }
        }
        flush(&mut bytes, &mut out)?;
        Some(Json::Str(String::from_utf16_lossy(&out)))
    }
}

fn parse_json(text: &str) -> Option<Json> {
    let mut r = Reader { s: text.as_bytes(), at: 0, depth: 0 };
    let v = r.value()?;
    r.ws();
    (r.at == r.s.len()).then_some(v)
}

/// The core package: `AMDNR-v<version>.zip` (`AMDNR-0.3.5.8.31.zip` too).
fn is_core(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let Some(rest) = n.strip_prefix("amdnr-").and_then(|r| r.strip_suffix(".zip")) else { return false };
    let rest = rest.strip_prefix('v').unwrap_or(rest);
    rest.starts_with(|c: char| c.is_ascii_digit()) && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
}

/// The Mochi neural rendering runtime's package: `AMDNR-Mochi-<version>.zip` in AMDNR's README,
/// so any zip with Mochi in its name (`Mochi-0.1.1.zip`, `MochizukiNrRuntime-….zip`).
fn is_mochi(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("mochi") && n.ends_with(".zip")
}

fn package_of(asset: &Json, all: &[Json]) -> Option<Package> {
    let name = asset.get("name")?.str()?.to_owned();
    let url = asset.get("browser_download_url")?.str()?.to_owned();
    if !url.starts_with("https://github.com/") {
        return None;
    }
    let size = match asset.get("size")? {
        Json::Num(n) if *n > 0.0 => *n as u64,
        _ => return None,
    };
    let sha = asset
        .get("digest")
        .and_then(Json::str)
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_uppercase);
    let sha_url = all
        .iter()
        .find(|a| a.get("name").and_then(Json::str).is_some_and(|n| n.eq_ignore_ascii_case(&format!("{name}.sha256"))))
        .and_then(|a| a.get("browser_download_url")?.str())
        .filter(|u| u.starts_with("https://github.com/"))
        .map(str::to_owned);
    Some(Package { name, url, size, sha, sha_url })
}

/// The newest release of the list GitHub gave (`text`, newest first) with a core package, and the
/// newest Mochi package of the list, which need not be in the same release: AMDNR publishes Mochi
/// on its own cadence, and Alpha0.3.5.8.31 came without one (the user, December 2026: the core
/// was installed, no Mochi). Drafts skipped.
fn release_in(text: &str) -> Option<Release> {
    let json = parse_json(text)?;
    let releases: Vec<&Json> = json.arr().iter().filter(|rel| !rel.get("draft").is_some_and(Json::truth)).collect();
    let first = |pick: fn(&str) -> bool| {
        releases.iter().find_map(|rel| {
            let assets = rel.get("assets").map_or(&[][..], Json::arr);
            let pkg = assets.iter().filter(|a| a.get("name").and_then(Json::str).is_some_and(pick)).find_map(|a| package_of(a, assets))?;
            Some((rel.get("tag_name").and_then(Json::str).unwrap_or_default().to_owned(), pkg))
        })
    };
    let (tag, core) = first(is_core)?;
    let mut packages = vec![core];
    packages.extend(first(is_mochi).map(|(_, mochi)| mochi));
    Some(Release { tag, packages })
}

/// The newest AMDNR release with a core package, as GitHub's API lists it.
pub fn latest() -> Result<Release> {
    let text = clancy_net::text(RELEASES_API).context("asking GitHub for AMDNR's releases")?;
    release_in(&text).with_context(|| format!("no AMDNR release with an AMDNR-v….zip package at {REPO}/releases"))
}

// ---------------------------------------------------------------------------------------------
// The manifest and what is in `bin`.

/// Whether `name` (relative to `bin`, `\` between folders) is a plain path below it that is none
/// of Clancy's own.
fn allowed(name: &str) -> bool {
    let n = name.replace('/', "\\");
    let plain = !n.is_empty() && !n.starts_with('\\') && !n.contains(':') && n.split('\\').all(|p| !p.is_empty() && p != "." && p != "..");
    plain
        && !RESERVED.iter().any(|r| {
            if r.ends_with('\\') {
                n.len() >= r.len() && n[..r.len()].eq_ignore_ascii_case(r)
            } else {
                n.eq_ignore_ascii_case(r)
            }
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub sha: String,
}

/// `bin\amdnr-installed.txt`: the release installed and each file with its SHA-256.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub version: Option<String>,
    pub files: Vec<Entry>,
}

impl Manifest {
    pub fn parse(text: &str) -> Manifest {
        let mut m = Manifest::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "amdnr" if !value.is_empty() => m.version = Some(value.to_owned()),
                "file" => {
                    let Some((sha, name)) = value.split_once(' ') else { continue };
                    let name = name.trim();
                    if sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && allowed(name) {
                        m.files.push(Entry { name: name.to_owned(), sha: sha.to_ascii_uppercase() });
                    }
                }
                _ => {}
            }
        }
        m
    }

    pub fn text(&self) -> String {
        let mut out = String::from(
            "# Written by the Clancy launcher: what it installed of AMDNR (OptiScaler for AMD Radeon).\r\n\
             # Turning it off on the Mods page removes these files where they are unchanged.\r\n",
        );
        if let Some(v) = &self.version {
            out.push_str(&format!("amdnr = {v}\r\n"));
        }
        for e in &self.files {
            out.push_str(&format!("file = {} {}\r\n", e.sha, e.name));
        }
        out
    }

    pub fn load(bin: &Path) -> Manifest {
        std::fs::read_to_string(bin.join(MANIFEST)).map(|t| Manifest::parse(&t)).unwrap_or_default()
    }

    fn save(&self, bin: &Path) -> std::io::Result<()> {
        let path = bin.join(MANIFEST);
        if self.version.is_none() && self.files.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::write(path, self.text())
    }

    fn has(&self, name: &str) -> bool {
        self.files.iter().any(|e| e.name.eq_ignore_ascii_case(name))
    }
}

fn sha_of(path: &Path) -> Option<String> {
    path.is_file().then(|| clancy_net::sha256_file(path).ok()).flatten()
}

/// The proxy names OptiScaler goes by; one of them in `bin` that is not the launcher's AMDNR blocks
/// an install (two OptiScalers in one process do not work).
pub const PROXIES: [&str; 3] = ["dxgi.dll", "OptiScaler.ini", "OptiScaler.dll"];

/// Whether AMDNR is in `bin`, whoever put it there (this launcher, AMDNR's own launcher, by
/// hand): a `dxgi.dll` that is AMDNR's. Any one sign will do, since AMDNR's files and its
/// `OptiScaler.ini` change between alpha builds: AMDNR's name in the DLL's version resource
/// (UTF-16, as Windows keeps it; `ProductName` `AMDNR`), one of its runtimes beside it
/// (Mochi's `MochizukiNrRuntime.dll`, Daniel's `neuralhub_host.dll`), or an `OptiScaler.ini`
/// with AMDNR's neural rendering section `[DlssNr]`, which upstream OptiScaler's has not.
pub fn neural_in(bin: &Path) -> bool {
    let dxgi = bin.join("dxgi.dll");
    if !dxgi.is_file() {
        return false;
    }
    let ini = || std::fs::read(bin.join("OptiScaler.ini")).is_ok_and(|b| String::from_utf8_lossy(&b).lines().any(|l| l.trim().eq_ignore_ascii_case("[dlssnr]")));
    let runtime = || RUNTIMES.iter().any(|name| bin.join(name).is_file());
    let named = || std::fs::read(&dxgi).is_ok_and(|b| {
        let wide: Vec<u8> = "AMDNR".encode_utf16().flat_map(u16::to_le_bytes).collect();
        b.windows(wide.len()).any(|w| w == wide.as_slice())
    });
    ini() || runtime() || named()
}

/// A key's value in a section of `OptiScaler.ini` text, as AMDNR's menu writes it (`Key = value`).
fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix('[').and_then(|l| l.split(']').next()) {
            current = name.trim().to_owned();
        } else if current.eq_ignore_ascii_case(section)
            && let Some((k, v)) = t.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

/// AMDNR's own frame-rate overlay as a bar along the top of the screen (OptiScaler's `[Menu]`
/// settings: shown, laid out in a row, top left), a slim line clancy's F9 panel cannot be made
/// into: clancy's own overlay is drawn by `clancy.exe`, which the launcher does not change.
pub const BAR_ON: [(&str, &str, &str); 3] = [("Menu", "ShowFps", "true"), ("Menu", "FpsOverlayHorizontal", "true"), ("Menu", "FpsOverlayPos", "0")];
pub const BAR_OFF: [(&str, &str, &str); 1] = [("Menu", "ShowFps", "false")];

/// Whether `bin`'s `OptiScaler.ini` has AMDNR's overlay on as the top bar.
pub fn bar_on(bin: &Path) -> bool {
    let Ok(bytes) = std::fs::read(bin.join("OptiScaler.ini")) else { return false };
    let text = String::from_utf8_lossy(&bytes);
    let yes = |key| ini_value(&text, "Menu", key).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    yes("ShowFps") && yes("FpsOverlayHorizontal")
}

/// `keys` set in `bin`'s `OptiScaler.ini`, the rest of it as it is.
pub fn set_ini(bin: &Path, keys: &[(&str, &str, &str)]) -> Result<()> {
    let path = bin.join("OptiScaler.ini");
    let text = String::from_utf8_lossy(&std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?).into_owned();
    std::fs::write(&path, crate::optiscaler::set_keys(&text, keys)).with_context(|| format!("writing {}", path.display()))
}

/// Experimental: DLSS on AMD. Clancy keeps asking for FSR; AMDNR takes the FidelityFX call and
/// runs NVIDIA's DLSS upscaler on the Radeon through Daniel Blanco's NeuralHub, which needs a
/// DLSS upscaler file (`nvngx_dlss.dll`, the player's own, from a game of theirs) imported into
/// it. OptiScaler's own settings: the DirectX 12 upscaler DLSS, its DLSS input on, and AMDNR's
/// NeuralHub bridge on. Not tried with clancy; off puts the three back to AMDNR's choice.
pub const DLSS_ON: [(&str, &str, &str); 3] = [("Upscalers", "Dx12Upscaler", "dlss"), ("DLSS", "Enabled", "true"), ("DLSS", "NeuralHubEnabled", "true")];
pub const DLSS_OFF: [(&str, &str, &str); 3] = [("Upscalers", "Dx12Upscaler", "auto"), ("DLSS", "Enabled", "auto"), ("DLSS", "NeuralHubEnabled", "false")];

/// NeuralHub's folder below `%LOCALAPPDATA%` (its runtime is `runtime\v0.9.0` there).
const NEURALHUB: &str = r"Danielblnc\NeuralHub";

fn dlss_in(text: &str) -> bool {
    ini_value(text, "Upscalers", "Dx12Upscaler").is_some_and(|v| v.eq_ignore_ascii_case("dlss")) && ini_value(text, "DLSS", "NeuralHubEnabled").is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

/// Whether a file named `name` is in `dir` or its folders, `depth` levels down at most.
fn holds(dir: &Path, name: &str, depth: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            depth > 0 && holds(&path, name, depth - 1)
        } else {
            e.file_name().to_string_lossy().eq_ignore_ascii_case(name)
        }
    })
}

/// AMDNR's neural rendering runtimes' own DLLs, as they sit beside `dxgi.dll`.
const RUNTIMES: [&str; 2] = ["MochizukiNrRuntime.dll", "neuralhub_host.dll"];

/// What is in `bin` now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub manifest: Manifest,
    /// The launcher's files that are gone or changed since (`OptiScaler.ini` once AMDNR's menu
    /// saved it).
    pub changed: Vec<String>,
    /// An OptiScaler there that the launcher's AMDNR did not install.
    pub foreign: Vec<String>,
    /// AMDNR is there, put by another program (AMDNR's own launcher): [`neural_in`] without
    /// the launcher's manifest.
    pub other: bool,
    /// The experimental DLSS on AMD is on in `OptiScaler.ini` ([`DLSS_ON`]).
    pub dlss: bool,
    /// NeuralHub on this PC holds a DLSS upscaler file (`nvngx_dlss.dll`) it was given.
    pub hub_dlss: bool,
}

pub fn state(bin: &Path) -> State {
    let manifest = Manifest::load(bin);
    let changed = manifest.files.iter().filter(|e| sha_of(&bin.join(&e.name)).as_deref() != Some(e.sha.as_str())).map(|e| e.name.clone()).collect();
    let foreign = PROXIES.iter().filter(|n| bin.join(n).exists() && !manifest.has(n)).map(|n| (*n).to_owned()).collect();
    let other = manifest.version.is_none() && neural_in(bin);
    let dlss = std::fs::read(bin.join("OptiScaler.ini")).is_ok_and(|b| dlss_in(&String::from_utf8_lossy(&b)));
    let hub_dlss = std::env::var_os("LOCALAPPDATA").is_some_and(|l| holds(&PathBuf::from(l).join(NEURALHUB), "nvngx_dlss.dll", 4));
    State { manifest, changed, foreign, other, dlss, hub_dlss }
}

// ---------------------------------------------------------------------------------------------
// Install and remove.

/// Every file below `dir`, by its path relative to it (`\` between folders).
fn files_below(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).with_context(|| format!("reading {}", d.display()))? {
            let e = e?;
            let ty = e.file_type()?;
            if ty.is_symlink() {
                continue;
            }
            if ty.is_dir() {
                todo.push(e.path());
            } else if ty.is_file() {
                let rel = e.path().strip_prefix(dir).map_err(anyhow::Error::msg)?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("\\");
                out.push((rel, e.path()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The files of an unpacked package as they go into `bin`: (name in `bin`, file). A package
/// holding all in one folder is taken from inside it; `OptiScaler.dll` is named `dxgi.dll`;
/// programs and scripts are left out.
fn plan_files(found: Vec<(String, PathBuf)>) -> Vec<(String, PathBuf)> {
    let top = |n: &str| n.split('\\').next().unwrap_or_default().to_ascii_lowercase();
    let strip = found.first().map(|(n, _)| top(n)).filter(|t| found.iter().all(|(n, _)| n.contains('\\') && top(n) == *t));
    found
        .into_iter()
        .map(|(n, p)| match &strip {
            Some(t) => (n[t.len() + 1..].to_owned(), p),
            None => (n, p),
        })
        .filter(|(n, _)| {
            let ext = n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            !SKIPPED.contains(&ext.as_str())
        })
        .map(|(n, p)| if n.eq_ignore_ascii_case("OptiScaler.dll") { ("dxgi.dll".to_owned(), p) } else { (n, p) })
        .collect()
}

/// `pkg` downloaded into `to`, checked against its size and the SHA-256 its release lists.
fn fetch(pkg: &Package, to: &Path, say: &dyn Fn(String)) -> Result<()> {
    let want = match (&pkg.sha, &pkg.sha_url) {
        (Some(s), _) => s.clone(),
        (None, Some(u)) => {
            let t = clancy_net::text(u).with_context(|| format!("download of {u}"))?;
            t.split_whitespace().next().unwrap_or_default().to_ascii_uppercase()
        }
        (None, None) => bail!("{} has no SHA-256 on its release (GitHub's digest or a .sha256 file): not installed", pkg.name),
    };
    if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{}: its SHA-256 on the release cannot be read", pkg.name);
    }
    clancy_net::download(&pkg.url, to, |done, total| {
        say(match total {
            Some(t) if t > 0 => format!("{}: {} / {} MB", pkg.name, done >> 20, (t >> 20).max(1)),
            _ => format!("{}: {} MB", pkg.name, done >> 20),
        })
    })
    .with_context(|| format!("download of {}", pkg.url))?;
    let len = std::fs::metadata(to)?.len();
    let got = clancy_net::sha256_file(to)?;
    if len != pkg.size || got != want {
        let _ = std::fs::remove_file(to);
        bail!("{} is not the file the release lists (SHA-256 {got}, {len} bytes; listed {want}, {} bytes): not installed", pkg.name, pkg.size);
    }
    Ok(())
}

/// Files placed into `bin`, the manifest written after each; on a failure the ones of this
/// install are taken away again and the manifest put back as it was.
struct Placing<'a> {
    bin: &'a Path,
    before: Manifest,
    now: Manifest,
    placed: Vec<PathBuf>,
}

impl<'a> Placing<'a> {
    fn new(bin: &'a Path, manifest: Manifest) -> Self {
        Placing { bin, before: manifest.clone(), now: manifest, placed: Vec::new() }
    }

    fn put(&mut self, from: &Path, name: &str) -> Result<()> {
        if !allowed(name) {
            bail!("{name}: not a name the launcher writes in {}", self.bin.display());
        }
        let to = self.bin.join(name);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if to.exists() && !self.now.has(name) {
            bail!("{} is already there and was not put there by the launcher", to.display());
        }
        std::fs::copy(from, &to).with_context(|| format!("copying to {}", to.display()))?;
        self.placed.push(to.clone());
        let sha = clancy_net::sha256_file(&to)?;
        self.now.files.retain(|e| !e.name.eq_ignore_ascii_case(name));
        self.now.files.push(Entry { name: name.to_owned(), sha });
        self.now.save(self.bin)?;
        Ok(())
    }

    fn undo(self) {
        for p in self.placed.iter().rev() {
            let _ = std::fs::remove_file(p);
            remove_empty_parents(self.bin, p);
        }
        let _ = self.before.save(self.bin);
    }
}

/// The folders of `path` below `bin` that are empty now, removed.
fn remove_empty_parents(bin: &Path, path: &Path) {
    let mut d = path.parent();
    while let Some(dir) = d {
        if dir == bin || !dir.starts_with(bin) || std::fs::remove_dir(dir).is_err() {
            break;
        }
        d = dir.parent();
    }
}

/// Installs AMDNR's newest release into `bin` (the folder of `clancy.exe`); the lines of what
/// was done, the version first.
pub fn install(bin: &Path, progress: &Progress) -> Result<Vec<String>> {
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    let st = state(bin);
    if !st.foreign.is_empty() {
        bail!("{} in {} were not put there by the launcher's AMDNR (another OptiScaler, or the NVIDIA one of this page): nothing was installed", st.foreign.join(", "), bin.display());
    }
    if let Some(v) = &st.manifest.version {
        return Ok(vec![format!("AMDNR {v}: already in {}", bin.display())]);
    }
    say("AMDNR: GitHub".to_owned());
    let release = latest()?;
    let temp = std::env::temp_dir().join("clancy-amdnr");
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp)?;
    let mut placing = Placing::new(bin, st.manifest);
    let result = install_release(&release, &temp, &mut placing, &say);
    let _ = std::fs::remove_dir_all(&temp);
    match result {
        Ok(lines) => Ok(lines),
        Err(e) => {
            placing.undo();
            Err(e)
        }
    }
}

fn install_release(release: &Release, temp: &Path, placing: &mut Placing, say: &dyn Fn(String)) -> Result<Vec<String>> {
    // Every package unpacked and its files listed before one is placed: a clash is known first.
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for (i, pkg) in release.packages.iter().enumerate() {
        let zip = temp.join(format!("{i}.zip"));
        fetch(pkg, &zip, say)?;
        say(format!("AMDNR: unpacking {}", pkg.name));
        let x = temp.join(format!("x{i}"));
        clancy_net::unzip(&zip, &x, &[])?;
        let _ = std::fs::remove_file(&zip);
        for (name, path) in plan_files(files_below(&x)?) {
            files.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
            files.push((name, path));
        }
    }
    if !files.iter().any(|(n, _)| n.eq_ignore_ascii_case("dxgi.dll")) {
        bail!("{} has no OptiScaler.dll: not an AMDNR package the launcher knows", release.packages[0].name);
    }
    let refused: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).filter(|n| !allowed(n)).collect();
    if !refused.is_empty() {
        bail!("the package would write over Clancy's own files ({}): not installed", refused.join(", "));
    }
    let clash: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).filter(|n| placing.bin.join(n).exists() && !placing.now.has(n)).collect();
    if !clash.is_empty() {
        bail!("{} in {} were not put there by the launcher: nothing was installed", clash.join(", "), placing.bin.display());
    }
    // `OptiScaler.ini` with the lines clancy needs: the one already there that the launcher put
    // and AMDNR's menu saved since (its settings kept across turning the switch off and on), else
    // the package's own, else one of just those lines.
    let shipped = files.iter().position(|(n, _)| n.eq_ignore_ascii_case("OptiScaler.ini")).map(|i| files.remove(i).1);
    let kept = placing.bin.join("OptiScaler.ini");
    let ini_text = match shipped {
        _ if placing.now.has("OptiScaler.ini") && kept.is_file() => String::from_utf8_lossy(&std::fs::read(&kept)?).into_owned(),
        Some(path) => String::from_utf8_lossy(&std::fs::read(path)?).into_owned(),
        None => String::new(),
    };
    let ini = temp.join("OptiScaler.ini");
    std::fs::write(&ini, crate::optiscaler::set_keys(&ini_text, &INI_KEYS))?;
    let notice = temp.join("notice.txt");
    let packages: Vec<&str> = release.packages.iter().map(|p| p.name.as_str()).collect();
    std::fs::write(
        &notice,
        format!(
            "AMDNR {tag} ({packages}) was downloaded by the Clancy launcher (Mods page) from {REPO}/releases/tag/{tag}\r\n\
             and checked against the SHA-256 the release lists. Clancy does not ship it.\r\n\
             AMDNR is built on OptiScaler (GPL-3.0); its parts are under their own licences (its Licenses folder, and\r\n\
             {REPO}/tree/main/Licenses). OptiScaler.dll of the package is dxgi.dll here.\r\n\
             Turning it off on the Mods page removes what amdnr-installed.txt lists, where unchanged.\r\n",
            tag = release.tag,
            packages = packages.join(", ")
        ),
    )?;
    say("AMDNR: copying".to_owned());
    for (name, path) in &files {
        placing.put(path, name)?;
    }
    placing.put(&ini, "OptiScaler.ini")?;
    placing.put(&notice, NOTICE_NAME)?;
    placing.now.version = Some(release.tag.clone());
    placing.now.save(placing.bin)?;
    Ok(vec![
        release.tag.clone(),
        format!("AMDNR {}: {} files installed in {} ({}; SHA-256 checked)", release.tag, files.len() + 2, placing.bin.display(), packages.join(", ")),
    ])
}

/// What turning it off did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub removed: Vec<String>,
    /// Changed since they were installed: left where they are (and no longer the launcher's).
    pub kept: Vec<String>,
}

/// Removes from `bin` each file the manifest names, where unchanged.
pub fn remove(bin: &Path) -> Result<Removed> {
    let mut m = Manifest::load(bin);
    let mut done = Removed::default();
    let mut files = std::mem::take(&mut m.files).into_iter();
    while let Some(e) = files.next() {
        let path = bin.join(&e.name);
        match sha_of(&path) {
            None if !path.exists() => {}
            Some(sha) if sha == e.sha => {
                if let Err(err) = std::fs::remove_file(&path) {
                    // Kept in the manifest: still the launcher's, to be removed later.
                    m.files.push(e);
                    m.files.extend(files);
                    m.save(bin)?;
                    return Err(err).with_context(|| format!("removing {}", path.display()));
                }
                remove_empty_parents(bin, &path);
                done.removed.push(e.name);
            }
            // Changed since (an `OptiScaler.ini` saved from AMDNR's menu): left, and still the
            // launcher's, so that turning the switch on again does not take it for another mod's.
            _ => {
                done.kept.push(e.name.clone());
                m.files.push(e);
            }
        }
    }
    m.version = None;
    m.save(bin)?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-launcher-amdnr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const RELEASES: &str = r#"[
      {"tag_name":"Alpha0.3.5.9-draft","draft":true,"assets":[{"name":"AMDNR-v0.3.5.9.zip","size":5,"digest":"sha256:00","browser_download_url":"https://github.com/x/y/releases/download/a/AMDNR-v0.3.5.9.zip"}]},
      {"tag_name":"linux-alpha5","draft":false,"prerelease":true,"assets":[{"name":"AMDNR-Linux.tar.gz","size":9,"browser_download_url":"https://github.com/x/y/releases/download/l/AMDNR-Linux.tar.gz"}]},
      {"tag_name":"Alpha0.3.5.8.31","draft":false,"prerelease":true,"body":"Fix \"quotes\" é \\ ok","assets":[
        {"name":"AMDNR-Launcher.exe","size":100,"browser_download_url":"https://github.com/x/y/releases/download/t/AMDNR-Launcher.exe"},
        {"name":"AMDNR-lmxxf-0.4.6.2.zip","size":7,"browser_download_url":"https://github.com/x/y/releases/download/t/AMDNR-lmxxf-0.4.6.2.zip"},
        {"name":"AMDNR-Mochi-0.1.1.zip","size":2048,"digest":"sha256:abababababababababababababababababababababababababababababababab","browser_download_url":"https://github.com/x/y/releases/download/t/AMDNR-Mochi-0.1.1.zip"},
        {"name":"AMDNR-v0.3.5.8.31.zip","size":1048576,"digest":null,"uploader":{"login":"z","id":1},"browser_download_url":"https://github.com/x/y/releases/download/t/AMDNR-v0.3.5.8.31.zip"},
        {"name":"AMDNR-v0.3.5.8.31.zip.sha256","size":90,"browser_download_url":"https://github.com/x/y/releases/download/t/AMDNR-v0.3.5.8.31.zip.sha256"}
      ]}
    ]"#;

    #[test]
    fn the_newest_release_with_a_core_package_is_taken_with_its_mochi_runtime() {
        let r = release_in(RELEASES).unwrap();
        assert_eq!(r.tag, "Alpha0.3.5.8.31");
        assert_eq!(r.packages.len(), 2);
        let (core, mochi) = (&r.packages[0], &r.packages[1]);
        assert_eq!((core.name.as_str(), core.size, core.sha.as_deref()), ("AMDNR-v0.3.5.8.31.zip", 1_048_576, None));
        assert_eq!(core.sha_url.as_deref(), Some("https://github.com/x/y/releases/download/t/AMDNR-v0.3.5.8.31.zip.sha256"));
        assert_eq!(mochi.sha.as_deref(), Some("AB".repeat(32).as_str()));
        assert_eq!(release_in("[]"), None);
        // Mochi from an older release when the newest has none; the newest of them when several do.
        let split = r#"[
          {"tag_name":"Alpha0.3.5.8.32","assets":[{"name":"AMDNR-v0.3.5.8.32.zip","size":5,"digest":"sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd","browser_download_url":"https://github.com/x/y/releases/download/n/AMDNR-v0.3.5.8.32.zip"}]},
          {"tag_name":"Mochi-0.1.2","assets":[{"name":"Mochi-0.1.2.zip","size":6,"browser_download_url":"https://github.com/x/y/releases/download/m/Mochi-0.1.2.zip"}]},
          {"tag_name":"Alpha0.3.5.8.31","assets":[{"name":"AMDNR-Mochi-0.1.1.zip","size":7,"browser_download_url":"https://github.com/x/y/releases/download/o/AMDNR-Mochi-0.1.1.zip"}]}
        ]"#;
        let r = release_in(split).unwrap();
        assert_eq!(r.tag, "Alpha0.3.5.8.32");
        assert_eq!(r.packages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["AMDNR-v0.3.5.8.32.zip", "Mochi-0.1.2.zip"]);
        assert_eq!(release_in("{not json"), None);
    }

    #[test]
    fn package_names() {
        for good in ["AMDNR-v0.3.5.8.31.zip", "amdnr-0.3.5.8.31.zip", "AMDNR-v0.3.5.8R23.zip"] {
            assert!(is_core(good), "{good}");
        }
        for bad in ["AMDNR-Mochi-0.1.1.zip", "AMDNR-lmxxf-0.4.6.2.zip", "AMDNR-Launcher.zip", "AMDNR-v0.3.zip.sha256", "OptiScaler.zip"] {
            assert!(!is_core(bad), "{bad}");
        }
        assert!(is_mochi("AMDNR-Mochi-0.1.1.zip") && is_mochi("MochizukiNrRuntime-0.1.1.zip") && !is_mochi("AMDNR-v0.3.5.8.31.zip") && !is_mochi("AMDNR-Mochi-0.1.1.zip.sha256"));
    }

    #[test]
    fn json_strings_and_numbers() {
        let j = parse_json(r#"{"a":"x\"y\\zé😀","b":[1,2.5,-3e2],"c":{"d":true,"e":null}}"#).unwrap();
        assert_eq!(j.get("a").and_then(Json::str), Some("x\"y\\zé😀"));
        assert_eq!(j.get("b").unwrap().arr(), [Json::Num(1.0), Json::Num(2.5), Json::Num(-300.0)]);
        assert!(j.get("c").unwrap().get("d").unwrap().truth());
        assert_eq!(parse_json("[1,]"), None);
        assert_eq!(parse_json(&"[".repeat(100)), None);
    }

    #[test]
    fn clancys_own_files_are_never_a_packages_or_a_manifests() {
        for good in ["dxgi.dll", "OptiScaler.ini", r"D3D12_Optiscaler\D3D12Core.dll", r"Licenses\XeSS_LICENSE.txt", "MochizukiNrRuntime.dll", "fsr_models.bin"] {
            assert!(allowed(good), "{good}");
        }
        for bad in ["", "clancy.exe", "CLANCY.EXE", r"D3D12\D3D12Core.dll", r"fsr\amd_fidelityfx_loader_dx12.dll", r"dlss/nvngx_dlss.dll", r"streamline\sl.common.dll", r"..\x.dll", r"\x.dll", "C:x.dll", r"a\\b", "amdnr-installed.txt", "optiscaler-installed.txt"] {
            assert!(!allowed(bad), "{bad}");
        }
        let sha = "CD".repeat(32);
        let m = Manifest::parse(&format!("amdnr = Alpha1\nfile = {sha} dxgi.dll\nfile = {sha} clancy.exe\nfile = {sha} ..\\..\\Windows\\x.dll\nfile = 12 a.dll\n"));
        assert_eq!(m, Manifest { version: Some("Alpha1".into()), files: vec![Entry { name: "dxgi.dll".into(), sha }] });
        assert_eq!(Manifest::parse(&m.text()), m);
    }

    #[test]
    fn a_packages_files_lose_their_one_folder_and_its_programs() {
        let p = |n: &str| (n.to_owned(), PathBuf::from(n));
        let names = |v: Vec<(String, PathBuf)>| v.into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        let inside = vec![p(r"AMDNR\OptiScaler.dll"), p(r"AMDNR\OptiScaler.ini"), p(r"AMDNR\setup_windows.bat"), p(r"AMDNR\Licenses\a.txt"), p(r"AMDNR\tool.EXE")];
        assert_eq!(names(plan_files(inside)), ["dxgi.dll", "OptiScaler.ini", r"Licenses\a.txt"]);
        let flat = vec![p("OptiScaler.dll"), p(r"Licenses\a.txt")];
        assert_eq!(names(plan_files(flat)), ["dxgi.dll", r"Licenses\a.txt"]);
    }

    #[test]
    fn the_ini_gets_clancys_lines() {
        let out = crate::optiscaler::set_keys("[Inputs]\r\nUseFfxInputs=auto\r\n[Spoofing]\r\nDxgi=auto\r\n", &INI_KEYS);
        assert_eq!(out, "[Inputs]\r\nUseFfxInputs=true\r\n[Spoofing]\r\nDxgi=false\r\nVulkan=false\r\n");
        assert!(crate::optiscaler::set_keys("", &INI_KEYS).contains("[Spoofing]\nDxgi=false\nVulkan=false"));
    }

    fn put(dir: &Path, name: &str, bytes: &[u8]) -> Entry {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        Entry { name: name.into(), sha: clancy_net::sha256_file(&p).unwrap() }
    }

    #[test]
    fn another_optiscaler_is_foreign_and_turning_off_removes_only_unchanged_files() {
        let bin = scratch("remove");
        std::fs::write(bin.join("dxgi.dll"), b"the NVIDIA OptiScaler").unwrap();
        assert_eq!(state(&bin).foreign, ["dxgi.dll"]);
        std::fs::remove_file(bin.join("dxgi.dll")).unwrap();
        let a = put(&bin, "dxgi.dll", b"amdnr");
        let b = put(&bin, "OptiScaler.ini", b"ini");
        let c = put(&bin, r"Licenses\x.txt", b"licence");
        let m = Manifest { version: Some("Alpha1".into()), files: vec![a, b, c] };
        m.save(&bin).unwrap();
        let st = state(&bin);
        assert!(st.foreign.is_empty() && st.changed.is_empty(), "{st:?}");
        std::fs::write(bin.join("OptiScaler.ini"), b"saved by AMDNR's menu").unwrap();
        assert_eq!(state(&bin).changed, ["OptiScaler.ini"]);
        let r = remove(&bin).unwrap();
        assert_eq!(r.removed, ["dxgi.dll", r"Licenses\x.txt"]);
        assert_eq!(r.kept, ["OptiScaler.ini"]);
        assert!(!bin.join("Licenses").exists() && bin.join("OptiScaler.ini").is_file());
        // The saved ini stays the launcher's: turning the switch on again is not refused over it.
        let st = state(&bin);
        assert!(st.manifest.version.is_none() && st.foreign.is_empty() && st.manifest.has("OptiScaler.ini"), "{st:?}");
        std::fs::remove_file(bin.join("OptiScaler.ini")).unwrap();
        assert!(remove(&bin).unwrap().kept.is_empty());
        assert!(!bin.join(MANIFEST).exists());
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[test]
    fn dlss_on_amd_is_three_lines_and_a_file_found_in_neuralhub() {
        let text = crate::optiscaler::set_keys("[Upscalers]\r\nDx12Upscaler = auto\r\n\r\n[DLSS]\r\nEnabled = auto\r\nNeuralHubEnabled = false\r\n", &DLSS_ON);
        assert!(dlss_in(&text), "{text}");
        assert!(!dlss_in(&crate::optiscaler::set_keys(&text, &DLSS_OFF)));
        let dir = scratch("hub");
        let sr = dir.join("store").join("sr");
        std::fs::create_dir_all(&sr).unwrap();
        assert!(!holds(&dir, "nvngx_dlss.dll", 4));
        std::fs::write(sr.join("NVNGX_DLSS.dll"), b"x").unwrap();
        assert!(holds(&dir, "nvngx_dlss.dll", 4) && !holds(&dir, "nvngx_dlss.dll", 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_top_bar_is_set_in_the_ini_as_amdnrs_menu_writes_it() {
        let bin = scratch("bar");
        assert!(!bar_on(&bin) && set_ini(&bin, &BAR_ON).is_err(), "no ini, nothing written");
        std::fs::write(bin.join("OptiScaler.ini"), "[Menu]\r\nLanguage = en\r\nShowFps = false\r\nFpsOverlayHorizontal = true\r\nFpsOverlayPos = auto\r\n\r\n[Hooks]\r\nEarlyHooking = auto\r\n").unwrap();
        assert!(!bar_on(&bin));
        set_ini(&bin, &BAR_ON).unwrap();
        assert!(bar_on(&bin));
        let text = std::fs::read_to_string(bin.join("OptiScaler.ini")).unwrap();
        assert_eq!(ini_value(&text, "Menu", "FpsOverlayPos").as_deref(), Some("0"));
        assert_eq!(ini_value(&text, "Hooks", "EarlyHooking").as_deref(), Some("auto"));
        assert!(text.contains("Language = en\r\n"), "{text}");
        set_ini(&bin, &BAR_OFF).unwrap();
        assert!(!bar_on(&bin));
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[test]
    fn amdnr_is_known_whoever_installed_it() {
        let bin = scratch("neural");
        assert!(!neural_in(&bin));
        std::fs::write(bin.join("dxgi.dll"), b"x").unwrap();
        std::fs::write(bin.join("OptiScaler.ini"), "[Upscalers]\r\nDx12Upscaler=auto\r\n").unwrap();
        assert!(!neural_in(&bin), "upstream OptiScaler");
        std::fs::write(bin.join("OptiScaler.ini"), "[Upscalers]\r\n [DlssNr] \r\nAmdPlacement=0\r\n").unwrap();
        assert!(neural_in(&bin));
        std::fs::remove_file(bin.join("dxgi.dll")).unwrap();
        assert!(!neural_in(&bin), "an ini left alone");
        std::fs::write(bin.join("OptiScaler.ini"), "[Upscalers]\r\n").unwrap();
        let wide: Vec<u8> = "ProductName\0AMDNR\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(bin.join("dxgi.dll"), [b"MZ".as_slice(), &wide].concat()).unwrap();
        assert!(neural_in(&bin), "AMDNR's name in the DLL");
        std::fs::write(bin.join("dxgi.dll"), b"MZ AMDNR").unwrap();
        assert!(!neural_in(&bin), "only UTF-16, as the version resource keeps it");
        std::fs::write(bin.join("MochizukiNrRuntime.dll"), b"x").unwrap();
        assert!(neural_in(&bin), "Mochi's runtime beside it");
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[test]
    fn a_failed_install_takes_its_files_away_again() {
        let bin = scratch("undo");
        let src = scratch("undo-src");
        std::fs::write(src.join("a"), b"a").unwrap();
        std::fs::write(bin.join("user.dll"), b"user's").unwrap();
        let mut p = Placing::new(&bin, Manifest::default());
        p.put(&src.join("a"), r"sub\dxgi.dll").unwrap();
        assert!(p.put(&src.join("a"), "user.dll").is_err());
        assert!(p.put(&src.join("a"), r"fsr\x.dll").is_err());
        p.undo();
        assert!(!bin.join("sub").exists() && !bin.join(MANIFEST).exists() && bin.join("user.dll").is_file());
        let _ = std::fs::remove_dir_all(&bin);
        let _ = std::fs::remove_dir_all(&src);
    }
}
