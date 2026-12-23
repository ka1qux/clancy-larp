//! Neural rendering on AMD RX 7000 and RX 9000 cards (experimental, third party, off by default): the
//! runtime library and its kernels fetched from a pinned release into `bin\nr`, and the network's
//! model made on this PC by our own reader (`clancy_nrmodel`) from the player's own copy of NVIDIA's
//! `nvngx_dlssnr.dll`, found in the games installed here or picked by the player.
//!
//! What is never done: NVIDIA's file is never downloaded (it has no official source), never loaded
//! nor copied (only read); no program of the release is unpacked or run (its model extractor, its
//! benchmark); nothing goes into `bin\nr` for a player who did not turn the option on.
//!
//! The contract with the runtime (`clancy_gpu::nrnet`): `bin\nr\neural_amd.dll` (the release's library,
//! renamed; the runtime checks its SHA-256 again before loading it), `bin\nr\dlssnr-amd\` (its
//! kernels, and the model files made here in it).

use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};

/// The runtime's archive, an asset of our own release (its authors credited in NOTICE; its source
/// beside it). Nothing in it is signed: only its SHA-256 is trusted.
pub const URL: &str = "https://github.com/ka1qux/clancy-larp/releases/download/v2.0.0/clancy-nr-runtime-2.0.0.zip";
pub const ZIP_SIZE: u64 = 119_200_796;
pub const ZIP_SHA: &str = "80D6C7E83BE50C2E1344A1A900407667E34902FA1B38AF4E2B0B23E7FE3428A8";
/// The runtime library, as the runtime loads it (`clancy_gpu::nrnet::{LIBRARY, LIBRARY_SHA256}`).
pub const LIBRARY: &str = "neural_amd.dll";
pub const LIBRARY_SIZE: u64 = 7_335_246;
pub const LIBRARY_SHA: &str = "1E33EE940B99813D2D5749AF0D3095300B45666B810E378F3F5F5AB2C4378C94";
/// `bin\nr`, and the kernels' and models' folder in it.
pub const FOLDER: &str = "nr";
pub const KERNELS: &str = "dlssnr-amd";
/// The archive's folders taken whole (the kernels, the licences); its library is the one `.dll` of
/// [`LIBRARY_SIZE`] at the top of `nr/`.
const TAKEN: [&str; 2] = ["nr/dlssnr-amd", "nr/licenses"];
/// Two of the kernels checked once unpacked (the release's own, for RDNA 3 and RDNA 4).
const KERNEL_SHAS: [(&str, &str); 2] = [
    (r"aco\rdna3\d3d12_outer.nra", "F8E6528C257ACAB359CE399BEEE5FB84B1FE7C24D33F5FA09CA066668CD2D5EF"),
    (r"aco\rdna4\d3d12_outer.nra", "49DF65455C46328DC501D9EF702DA9563C6F0B2059971E0DA1322760AB1B9051"),
];
/// The model files the runtime takes (either is enough).
pub const MODELS: [&str; 2] = ["CC_SMALL_FP8.bin", "CC_SILVER_AARDWOLD.bin"];
/// NVIDIA's file, as games ship it.
pub const NVIDIA_FILE: &str = "nvngx_dlssnr.dll";
/// What a task says when no NVIDIA file was found here (the window offers to pick one), and when
/// the file picked is not one taken.
pub const NO_FILE: &str = "\u{1}neural: no NVIDIA file";
pub const BAD_FILE: &str = "\u{1}neural: not NVIDIA's file";
/// What a task says when the runtime's archive could not be fetched (an address gone, refused, no
/// network): the player is told only that its source is not available, the details go to the log.
pub const NO_SOURCE: &str = "\u{1}neural: the runtime's source is not available";

/// The fetch of the runtime's archive that failed, as the context of its error (found again with
/// `downcast_ref`).
#[derive(Debug)]
struct SourceGone;

impl std::fmt::Display for SourceGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the runtime's archive could not be fetched")
    }
}
/// How deep a game's folder is looked into, and how many folders at most in all.
const DEPTH: usize = 6;
const MOST_FOLDERS: usize = 400_000;

/// Whether `gpu` is an AMD RX 7000 or RX 9000 card (RDNA 3 or 4), the only ones it runs on.
pub fn card_takes(gpu: &str) -> bool {
    let g = gpu.to_ascii_uppercase();
    let rx7000 = g.match_indices("RX 7").any(|(at, _)| {
        let rest = &g.as_bytes()[at + 4..];
        rest.len() >= 3 && rest[..3].iter().all(u8::is_ascii_digit) && rest.get(3).is_none_or(|b| !b.is_ascii_digit())
    });
    crate::system::amd(gpu) && (rx7000 || crate::system::rdna4(gpu))
}

/// What is here: the runtime (its library as pinned, its kernels) and a model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub runtime: bool,
    pub model: bool,
    /// Anything of it in `bin\nr` (offered to be removed).
    pub any: bool,
}

/// [`State`] of `bin`: reads the library (7 MB) and the models' headers and lengths. Not on the
/// window's thread.
pub fn state(bin: &Path) -> State {
    let nr = bin.join(FOLDER);
    let any = std::fs::symlink_metadata(&nr).is_ok();
    let lib = nr.join(LIBRARY);
    let runtime = plain(&nr) && file_is(&lib, LIBRARY_SIZE, LIBRARY_SHA) && nr.join(KERNELS).is_dir();
    let model = MODELS.iter().any(|m| model_ok(&nr.join(KERNELS).join(m)));
    State { runtime, model, any }
}

fn model_ok(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| clancy_nrmodel::is_model_file(&b))
}

/// A folder (or file) that is not a link nor a junction.
fn plain(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const REPARSE: u32 = 0x400;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & REPARSE == 0)
}

fn file_is(path: &Path, size: u64, sha: &str) -> bool {
    plain(path) && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size) && clancy_net::sha256_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(sha))
}

/// A name of the archive that is safe to unpack: under `nr/`, no `..`, no drive nor stream, nothing
/// Windows writes as another name.
fn safe_name(name: &str) -> bool {
    let name = name.trim_end_matches('/');
    name.starts_with("nr/")
        && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        && name.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.ends_with(['.', ' ']) && !p.starts_with(['-', '@']))
}

/// From the archive's index: the library's name (the one `.dll` of [`LIBRARY_SIZE`] at the top of
/// `nr/`), every name under the folders taken checked first. Nothing else of the archive is unpacked.
pub fn pick_members(members: &[crate::modstore::Member]) -> Result<String> {
    let taken: Vec<&crate::modstore::Member> = members.iter().filter(|m| TAKEN.iter().any(|t| m.name.starts_with(&format!("{t}/")))).collect();
    if let Some(bad) = taken.iter().find(|m| !safe_name(&m.name)) {
        bail!("the archive has a file whose name the launcher does not take: {:?}", bad.name);
    }
    for t in TAKEN {
        if !taken.iter().any(|m| m.name.starts_with(&format!("{t}/"))) {
            bail!("the archive has no {t}/");
        }
    }
    let libs: Vec<&crate::modstore::Member> = members
        .iter()
        .filter(|m| m.name.strip_prefix("nr/").is_some_and(|rest| !rest.contains('/') && rest.to_ascii_lowercase().ends_with(".dll")) && m.size == LIBRARY_SIZE)
        .collect();
    match libs.as_slice() {
        [one] if safe_name(&one.name) => Ok(one.name.clone()),
        _ => bail!("the archive does not have its one library of {LIBRARY_SIZE} bytes"),
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    for e in std::fs::read_dir(from)?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let kind = e.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).with_context(|| format!("copying {}", src.display()))?;
        }
    }
    Ok(())
}

/// Downloads the pinned archive from `url` ([`URL`]; the tests' own) and installs the runtime into
/// `bin\nr` (by way of `bin\nr.new` and a rename; model files of before kept). The lines of what was
/// done. Nothing is installed unless the archive's SHA-256, the library's and two kernels' check.
/// The fetch failing is a [`SourceGone`]; the disk failing meanwhile is said as it is.
fn install_runtime(bin: &Path, url: &str, say: &dyn Fn(String)) -> Result<Vec<String>> {
    let nr = bin.join(FOLDER);
    if std::fs::symlink_metadata(&nr).is_ok() && !plain(&nr) {
        bail!("{} is a link: nothing was installed", nr.display());
    }
    let work = std::env::temp_dir().join(format!("clancy-nr-{}-{}", std::process::id(), crate::paths::stamp_now().replace([' ', ':'], "")));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).with_context(|| format!("creating {}", work.display()))?;
    let result = (|| -> Result<Vec<String>> {
        let zip = work.join("nr.zip");
        crate::deps::save_checked_at_most(url, &zip, ZIP_SHA, ZIP_SIZE, say).map_err(|e| if of_this_pc(&e) { e } else { e.context(SourceGone) })?;
        say("Neural rendering: checking".to_owned());
        let bytes = std::fs::read(&zip)?;
        // About 2,900 files (its kernels); a link in it refuses the whole archive.
        let members = crate::modstore::zip_members_at_most(&bytes, 10_000).ok_or_else(|| anyhow!("the archive's index could not be read"))?;
        drop(bytes);
        let lib = pick_members(&members)?;
        say("Neural rendering: unpacking".to_owned());
        let x = work.join("x");
        let mut names = vec![lib.clone()];
        names.extend(TAKEN.iter().map(|t| (*t).to_owned()));
        clancy_net::unzip(&zip, &x, &names)?;
        let lib_at = x.join(lib.replace('/', "\\"));
        if !file_is(&lib_at, LIBRARY_SIZE, LIBRARY_SHA) {
            bail!("the library failed its SHA-256 check once unpacked: nothing was installed");
        }
        let kernels = x.join("nr").join(KERNELS);
        for (rel, sha) in KERNEL_SHAS {
            let p = kernels.join(rel);
            if !clancy_net::sha256_file(&p).is_ok_and(|s| s.eq_ignore_ascii_case(sha)) {
                bail!("{rel} failed its SHA-256 check once unpacked: nothing was installed");
            }
        }
        say("Neural rendering: copying".to_owned());
        let new = bin.join(format!("{FOLDER}.new"));
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir(&new).with_context(|| format!("creating {}", new.display()))?;
        std::fs::copy(&lib_at, new.join(LIBRARY))?;
        if !file_is(&new.join(LIBRARY), LIBRARY_SIZE, LIBRARY_SHA) {
            bail!("{LIBRARY} failed its SHA-256 check once copied (an antivirus may have changed or removed it)");
        }
        copy_tree(&kernels, &new.join(KERNELS))?;
        copy_tree(&x.join("nr").join("licenses"), &new.join("licenses"))?;
        // The models made before (from the player's file) stay.
        for m in MODELS {
            let old = nr.join(KERNELS).join(m);
            if plain(&old) && old.is_file() {
                let _ = std::fs::copy(&old, new.join(KERNELS).join(m));
            }
        }
        let old = bin.join(format!("{FOLDER}.old"));
        let _ = std::fs::remove_dir_all(&old);
        let had = std::fs::symlink_metadata(&nr).is_ok();
        if had && let Err(e) = std::fs::rename(&nr, &old) {
            let _ = std::fs::remove_dir_all(&new);
            return Err(e).with_context(|| format!("moving {} aside (is the game running?)", nr.display()));
        }
        if let Err(e) = std::fs::rename(&new, &nr) {
            if had {
                let _ = std::fs::rename(&old, &nr);
            }
            let _ = std::fs::remove_dir_all(&new);
            return Err(e).with_context(|| format!("renaming {} to {}", new.display(), nr.display()));
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(vec![format!("Neural rendering: the runtime installed in {} (the archive's SHA-256, the library's and its kernels' checked)", nr.display())])
    })();
    let _ = std::fs::remove_dir_all(&work);
    if result.is_err() {
        // A copy stopped half way.
        let _ = std::fs::remove_dir_all(bin.join(format!("{FOLDER}.new")));
    }
    result
}

/// Whether a download failed on this PC's side (its disk full, a file in use or refused) and not
/// the network's, whose errors are `clancy_net`'s own.
fn of_this_pc(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<std::io::Error>())
}

/// Whether `path` is NVIDIA's file of a version taken: one of the two SHA-256s, and signed by NVIDIA
/// Corporation (a valid signature). Read, never loaded.
///
/// `clancy_net::signer` checks the signature with no revocation check (`WTD_REVOKE_NONE`, cached
/// URLs only): it would go to the network, and offline it would fail the check. Not needed here: the
/// file must also be one of two pinned SHA-256s, so a revoked certificate cannot bring in another file.
pub fn nvidia_file_ok(path: &Path) -> bool {
    plain(path)
        && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < 1 << 30)
        && clancy_net::sha256_file(path).is_ok_and(|s| clancy_nrmodel::DllVersion::of_sha256(&s).is_some())
        && clancy_net::signer(path).is_ok_and(|s| s.contains("NVIDIA Corporation"))
}

/// Whether `path` is a file of that name taken by what it holds: not [`nvidia_file_ok`] (another SHA-256,
/// or no valid signature), and the model it makes is the tested one, entry by entry and whole
/// (`clancy_nrmodel::models_by_content`). Read, never loaded; about 1 GB of memory for a moment.
pub fn model_file_ok(path: &Path) -> bool {
    plain(path)
        && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < 1 << 30)
        && std::fs::read(path).is_ok_and(|d| clancy_nrmodel::models_by_content(&d).is_ok_and(|m| !m.is_empty()))
}

/// Whether `path` is taken: [`nvidia_file_ok`], else [`model_file_ok`].
pub fn file_taken(path: &Path) -> bool {
    nvidia_file_ok(path) || model_file_ok(path)
}

/// Whether `path`'s file is 310.9.16 (both networks), else 310.8.0.
fn newest(path: &Path) -> bool {
    clancy_net::sha256_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(clancy_nrmodel::DLL_310_9_16_SHA256))
}

/// The folders of the games installed here: Steam's libraries, Epic's games, the Xbox app's
/// `XboxGames` on each drive, and NVIDIA's own model cache.
pub fn game_folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(steam) = steam_path() {
        let vdf = crate::options::read_text(&steam.join("steamapps").join("libraryfolders.vdf"));
        let mut libs = vec![steam.clone()];
        libs.extend(vdf_paths(&vdf));
        for lib in libs {
            out.push(lib.join("steamapps").join("common"));
        }
    }
    if let Some(data) = std::env::var_os("ProgramData").map(PathBuf::from) {
        if let Ok(items) = std::fs::read_dir(data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests")) {
            for item in items.flatten().filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item"))) {
                if let Some(at) = json_string(&crate::options::read_text(&item.path()), "InstallLocation") {
                    out.push(PathBuf::from(at));
                }
            }
        }
        out.push(data.join("NVIDIA").join("NGX").join("models"));
    }
    for d in b'C'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\XboxGames", char::from(d)));
        if root.is_dir() {
            out.push(root);
        }
    }
    out.sort();
    out.dedup();
    out
}

fn steam_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let key: Vec<u16> = r"Software\Valve\Steam".encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = "SteamPath".encode_utf16().chain(Some(0)).collect();
    let mut buf = [0u16; 520];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: terminated strings, a buffer and its length in bytes.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    if r != 0 {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    (!s.is_empty()).then(|| PathBuf::from(s.replace('/', "\\")))
}

/// The `"path"` values of Steam's `libraryfolders.vdf` (its `\\` read as `\`).
pub fn vdf_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("\"path\"")?.trim();
            let v = rest.strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(v.replace("\\\\", "\\")))
        })
        .collect()
}

/// A string value of `key` in a JSON text (Epic's manifests), its `\\` read as `\`.
pub fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(match chars.next()? {
                '/' => '/',
                'n' => '\n',
                c => c,
            }),
            c => out.push(c),
        }
    }
    None
}

/// NVIDIA's file in `roots` ([`DEPTH`] folders down each, links and junctions not followed): the
/// first of 310.9.16 taken, else the first of 310.8.0; each checked ([`nvidia_file_ok`]). Where none
/// is, the first of the others of that name ([`MOST_UNSIGNED`] at most) whose model is the tested one
/// ([`model_file_ok`]).
pub fn find_nvidia_file(roots: &[PathBuf], say: &dyn Fn(String)) -> Option<PathBuf> {
    let mut others = Vec::new();
    let found = find_signed(roots, say, &mut others);
    found.or_else(|| others.into_iter().find(|p| model_file_ok(p)))
}

/// How many files of that name not signed are read for their model, at most.
const MOST_UNSIGNED: usize = 4;

fn find_signed(roots: &[PathBuf], say: &dyn Fn(String), others: &mut Vec<PathBuf>) -> Option<PathBuf> {
    let mut seen = 0usize;
    let mut older = None;
    for root in roots {
        say(format!("Neural rendering: looking in {}", root.display()));
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            seen += 1;
            if seen > MOST_FOLDERS {
                return older;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let Ok(kind) = e.file_type() else { continue };
                let path = e.path();
                if kind.is_dir() && !kind.is_symlink() && plain(&path) {
                    if depth < DEPTH {
                        stack.push((path, depth + 1));
                    }
                } else if kind.is_file() && e.file_name().to_string_lossy().eq_ignore_ascii_case(NVIDIA_FILE) {
                    if !nvidia_file_ok(&path) {
                        if others.len() < MOST_UNSIGNED {
                            others.push(path);
                        }
                        continue;
                    }
                    if newest(&path) {
                        return Some(path);
                    }
                    older.get_or_insert(path);
                }
            }
        }
    }
    older
}

/// The model made in `bin\nr\dlssnr-amd` from NVIDIA's file at `dll` (checked first), by our reader;
/// the lines of what was done.
/// A file signed by NVIDIA of a pinned SHA-256 is read as before; any other is taken only when the
/// model it makes is the tested one, whole (`clancy_nrmodel::make_models_by_content`).
pub fn make_model(bin: &Path, dll: &Path) -> Result<Vec<String>> {
    let signed = nvidia_file_ok(dll);
    if !signed && !(plain(dll) && dll.is_file()) {
        bail!("{} is not {NVIDIA_FILE}: not used", dll.display());
    }
    let out = bin.join(FOLDER).join(KERNELS);
    if !plain(&bin.join(FOLDER)) || !out.is_dir() || !plain(&out) {
        bail!("{} is not here: the runtime first", out.display());
    }
    let made = if signed {
        clancy_nrmodel::make_models(dll, &out)
    } else {
        clancy_nrmodel::make_models_by_content(dll, &out)
    }
    .map_err(|e| anyhow!("{} is not {NVIDIA_FILE} 310.9.16 or 310.8.0 signed by NVIDIA, nor a copy holding the tested model: {e}", dll.display()))?;
    Ok(made.iter().map(|p| format!("Neural rendering: the model {} made from {}", p.display(), dll.display())).collect())
}

/// What the window's button does, on a thread: the runtime where it is not here, then the model
/// from `dll` (the player's pick) or from the file found in the games here. [`NO_FILE`] where
/// none was found, [`NO_SOURCE`] where the runtime could not be fetched. Every failure is a line
/// given to `log` (`logs\launcher.log`), with its details: the address, the answer, the error.
pub fn prepare(bin: &Path, dll: Option<&Path>, say: &dyn Fn(String), log: &dyn Fn(&str)) -> std::result::Result<Vec<String>, String> {
    prepare_from(bin, dll, URL, say, log)
}

/// [`prepare`] with the runtime fetched from `url`.
fn prepare_from(bin: &Path, dll: Option<&Path>, url: &str, say: &dyn Fn(String), log: &dyn Fn(&str)) -> std::result::Result<Vec<String>, String> {
    said_whatever_happens(|| prepared(bin, dll, url, say)).map_err(|(shown, detail)| {
        log(&format!("neural rendering was not prepared: {detail}"));
        shown
    })
}

/// What `work` answers; where it panics, a failure like any other, with the panic's words (its
/// thread would end without a line in the log).
fn said_whatever_happens<T>(work: impl FnOnce() -> std::result::Result<T, (String, String)>) -> std::result::Result<T, (String, String)> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|p| {
        let words = p.downcast_ref::<String>().map(String::as_str).or_else(|| p.downcast_ref::<&str>().copied()).unwrap_or("no words");
        let text = format!("the launcher failed while preparing it: {words}");
        Err((text.clone(), text))
    })
}

/// [`prepare_from`]'s work; a failure is what the player is shown and what the log is given.
fn prepared(bin: &Path, dll: Option<&Path>, url: &str, say: &dyn Fn(String)) -> std::result::Result<Vec<String>, (String, String)> {
    // The file picked checked first: not NVIDIA's, nothing is downloaded for it.
    if let Some(d) = dll.filter(|d| !file_taken(d)) {
        return Err((BAD_FILE.to_owned(), format!("{} is not NVIDIA's file of a version taken, nor a copy holding the tested model", d.display())));
    }
    let mut lines = Vec::new();
    if !state(bin).runtime {
        lines.extend(install_runtime(bin, url, say).map_err(|e| {
            let shown = if e.downcast_ref::<SourceGone>().is_some() { NO_SOURCE.to_owned() } else { format!("{e:#}") };
            (shown, format!("{e:#}"))
        })?);
    }
    if dll.is_none() && state(bin).model {
        return Ok(lines);
    }
    let found;
    let dll = match dll {
        Some(d) => d,
        None => {
            found = find_nvidia_file(&game_folders(), say).ok_or_else(|| (NO_FILE.to_owned(), "no NVIDIA file of a version taken was found in the games here".to_owned()))?;
            &found
        }
    };
    say("Neural rendering: making the model".to_owned());
    lines.extend(make_model(bin, dll).map_err(|e| (format!("{e:#}"), format!("{e:#}")))?);
    Ok(lines)
}

/// `bin\nr` removed (the runtime, its kernels and the models made here), and what an install that
/// did not end left beside it. Not a link's target.
pub fn remove(bin: &Path) -> Result<()> {
    for left in ["new", "old"] {
        let left = bin.join(format!("{FOLDER}.{left}"));
        if std::fs::symlink_metadata(&left).is_ok() {
            std::fs::remove_dir_all(&left).with_context(|| format!("removing {}", left.display()))?;
        }
    }
    let nr = bin.join(FOLDER);
    match std::fs::symlink_metadata(&nr) {
        Err(_) => Ok(()),
        Ok(_) if !plain(&nr) => std::fs::remove_dir(&nr).with_context(|| format!("removing the link {}", nr.display())),
        Ok(_) => std::fs::remove_dir_all(&nr).with_context(|| format!("removing {} (is the game running?)", nr.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modstore::Member;

    fn m(name: &str, size: u64) -> Member {
        Member { name: name.to_owned(), size }
    }

    #[test]
    fn only_amd_rx_7000_and_9000_cards_take_it() {
        for yes in ["AMD Radeon RX 7800 XT", "AMD Radeon RX 7900 XTX", "AMD Radeon RX 7600", "AMD Radeon RX 9070 XT", "AMD Radeon RX 9060 XT"] {
            assert!(card_takes(yes), "{yes}");
        }
        for no in ["AMD Radeon RX 6800 XT", "AMD Radeon RX 580", "NVIDIA GeForce RTX 4070", "Intel(R) Arc(TM) B580 Graphics", "AMD Radeon RX 76000", "AMD Radeon 780M Graphics", ""] {
            assert!(!card_takes(no), "{no}");
        }
    }

    #[test]
    fn only_the_library_and_the_two_folders_are_taken_from_the_archive() {
        let ok = vec![
            m("nr/", 0),
            m("nr/some_name.dll", LIBRARY_SIZE),
            m("nr/dlssnr_extract_model.exe", 1_228_800),
            m("nr/dlssnr-amd/aco/rdna3/d3d12_outer.nra", 10),
            m("nr/licenses/MIT.txt", 1),
        ];
        assert_eq!(pick_members(&ok).unwrap(), "nr/some_name.dll");
        // A name that climbs out, or a second library of that size, or a folder missing: refused.
        let mut bad = ok.clone();
        bad.push(m("nr/dlssnr-amd/../../evil.dll", 1));
        assert!(pick_members(&bad).is_err());
        let mut two = ok.clone();
        two.push(m("nr/other.dll", LIBRARY_SIZE));
        assert!(pick_members(&two).is_err());
        let none: Vec<Member> = ok.iter().filter(|x| !x.name.starts_with("nr/licenses")).cloned().collect();
        assert!(pick_members(&none).is_err());
        for name in ["nr/dlssnr-amd/a:b", "nr/dlssnr-amd/x./y", "nr/licenses/-T", "nr/licenses/a\\b"] {
            assert!(!safe_name(name), "{name}");
        }
        assert!(safe_name("nr/dlssnr-amd/aco/rdna3/d3d12_outer.nra"));
    }

    /// A file picked that is not NVIDIA's is refused before anything is downloaded (no runtime here,
    /// none fetched).
    #[test]
    fn a_picked_file_is_checked_before_the_download() {
        let d = std::env::temp_dir().join(format!("clancy-nr-pick-{}", std::process::id()));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let picked = d.join(NVIDIA_FILE);
        std::fs::write(&picked, b"MZ not nvidia's").unwrap();
        let said = std::cell::RefCell::new(Vec::new());
        let logged = std::cell::RefCell::new(Vec::new());
        assert_eq!(prepare(&bin, Some(&picked), &|s| said.borrow_mut().push(s), &|s| logged.borrow_mut().push(s.to_owned())), Err(BAD_FILE.to_owned()));
        assert!(said.borrow().is_empty(), "nothing downloaded: {:?}", said.borrow());
        assert!(!bin.join(FOLDER).exists());
        assert!(matches!(&logged.borrow()[..], [l] if l.contains(&picked.display().to_string())), "{:?}", logged.borrow());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The runtime's address not answering: the player is told only that its source is not
    /// available (no address, no project), and the log has the address and the error.
    #[test]
    fn a_runtime_that_cannot_be_fetched_says_only_its_source_is_not_available() {
        let d = std::env::temp_dir().join(format!("clancy-nr-gone-{}", std::process::id()));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let url = "https://127.0.0.1:1/gone/nr.zip";
        let logged = std::cell::RefCell::new(Vec::new());
        let got = prepare_from(&bin, None, url, &|_| {}, &|s| logged.borrow_mut().push(s.to_owned()));
        assert_eq!(got, Err(NO_SOURCE.to_owned()));
        assert!(matches!(&logged.borrow()[..], [l] if l.contains(url) && l.contains("could not be fetched")), "{:?}", logged.borrow());
        assert!(!bin.join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The disk's errors are told from the network's: only the network's say the source is gone.
    #[test]
    fn a_full_disk_is_not_a_source_gone() {
        for code in [112, 5, 32] {
            let e = anyhow::Error::from(std::io::Error::from_raw_os_error(code)).context("creating x").context("download of x");
            assert!(of_this_pc(&e), "{code}");
        }
        assert!(!of_this_pc(&anyhow!("x answered 404").context("download of x")));
    }

    #[test]
    fn a_panic_is_a_failure_with_its_words() {
        let got = said_whatever_happens(|| -> std::result::Result<(), _> { panic!("index {} of 2", 3) });
        assert!(matches!(&got, Err((shown, log)) if shown == log && log.contains("index 3 of 2")), "{got:?}");
        assert_eq!(said_whatever_happens(|| Ok(1)), Ok(1));
    }

    #[test]
    fn removing_it_takes_what_a_stopped_install_left() {
        let d = std::env::temp_dir().join(format!("clancy-nr-left-{}", std::process::id()));
        for f in ["nr", "nr.new", "nr.old"] {
            std::fs::create_dir_all(d.join(f).join(KERNELS)).unwrap();
        }
        remove(&d).unwrap();
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn steams_libraries_and_epics_folders_are_read() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}\n";
        assert_eq!(vdf_paths(vdf), [PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"D:\SteamLibrary")]);
        let item = r#"{ "DisplayName": "A game", "InstallLocation": "E:\\Epic Games\\AGame", "x": 1 }"#;
        assert_eq!(json_string(item, "InstallLocation").as_deref(), Some(r"E:\Epic Games\AGame"));
        assert_eq!(json_string(item, "Missing"), None);
    }

    /// A file of that name that is not NVIDIA's (any other bytes, unsigned) is never taken.
    #[test]
    fn a_file_of_that_name_that_is_not_nvidias_is_not_taken() {
        let d = std::env::temp_dir().join(format!("clancy-nr-find-{}", std::process::id()));
        let game = d.join("Game").join("bin");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join(NVIDIA_FILE), b"MZ not nvidia's").unwrap();
        assert_eq!(find_nvidia_file(std::slice::from_ref(&d), &|_| {}), None);
        assert!(!nvidia_file_ok(&game.join(NVIDIA_FILE)));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert!(make_model(&bin, &game.join(NVIDIA_FILE)).is_err());
        assert_eq!(state(&bin), State::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file of that name with no signature is taken only for its model: a PE of no weights, a cut
    /// one, or none at all is not, and no model is made from it.
    #[test]
    fn an_unsigned_file_is_taken_only_for_the_tested_model() {
        let d = std::env::temp_dir().join(format!("clancy-nr-unsigned-{}", std::process::id()));
        let nr = d.join("bin").join(FOLDER).join(KERNELS);
        std::fs::create_dir_all(&nr).unwrap();
        let f = d.join(NVIDIA_FILE);
        let mut pe = vec![0u8; 0x400];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x80;
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        for bytes in [&pe[..], &pe[..0x82], b"", b"PK\x03\x04"] {
            std::fs::write(&f, bytes).unwrap();
            assert!(!model_file_ok(&f) && !file_taken(&f));
            assert!(make_model(&d.join("bin"), &f).is_err());
        }
        assert!(!model_file_ok(&d.join("missing.dll")));
        assert!(std::fs::read_dir(&nr).unwrap().next().is_none(), "no model written");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// With a copy of NVIDIA's file not signed (`CLANCY_TEST_DLSSNR_COPY=<path>`): taken for its
    /// model, which is made.
    #[test]
    #[ignore = "needs a copy of nvngx_dlssnr.dll in CLANCY_TEST_DLSSNR_COPY"]
    fn an_unsigned_copy_holding_the_tested_model_is_taken() {
        let f = PathBuf::from(std::env::var_os("CLANCY_TEST_DLSSNR_COPY").expect("CLANCY_TEST_DLSSNR_COPY"));
        assert!(!nvidia_file_ok(&f) && model_file_ok(&f) && file_taken(&f));
        let d = std::env::temp_dir().join(format!("clancy-nr-copy-{}", std::process::id()));
        std::fs::create_dir_all(d.join(FOLDER).join(KERNELS)).unwrap();
        let lines = make_model(&d, &f).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(model_ok(&d.join(FOLDER).join(KERNELS).join("CC_SILVER_AARDWOLD.bin")));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Fetches the real release and installs it into a scratch folder (by hand:
    /// `CLANCY_TEST_NR_FETCH=1 cargo test -- --ignored neural_runtime_is_fetched`).
    #[test]
    #[ignore]
    fn neural_runtime_is_fetched() {
        if std::env::var_os("CLANCY_TEST_NR_FETCH").is_none() {
            return;
        }
        let bin = std::env::temp_dir().join(format!("clancy-nr-fetch-{}", std::process::id()));
        std::fs::create_dir_all(&bin).unwrap();
        let lines = install_runtime(&bin, URL, &|_| {}).unwrap();
        assert!(!lines.is_empty());
        let s = state(&bin);
        assert!(s.runtime && !s.model && s.any, "{s:?}");
        assert!(!bin.join(FOLDER).join("dlssnr_extract_model.exe").exists());
        assert!(bin.join(FOLDER).join("licenses").is_dir());
        remove(&bin).unwrap();
        assert!(!bin.join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(&bin);
    }
}
