//! The benchmark's scene (`--scene`): one save that a run starts from in place of the player's,
//! the same on every PC, so that results of different PCs are of the same place.
//!
//! A scene is a zip, or a folder, holding the title's `saves` folder as the title writes it:
//! `saves/<user>/<service configuration>/<container>/v<N>/<file>`, the only user and the title's
//! own configuration, one story container and its `Player`, each with one version. Its files are
//! read whole into memory and checked before anything is copied: the names (nothing outside that
//! layout, no link, no entry the zip reader passes over), each version's manifest against its
//! files, and the story save's own checksums against its header blob. A `SettingsProfileSettings`
//! container (the title's options of whoever made the scene) is passed over: the run takes the
//! player's own, so the title's menus are as the player keeps them.
//!
//! The scene's mark is the SHA-256 of its zip (what the launcher checks when it downloads it), or
//! of a folder's files as [`folder_hash`] lists them; the result's `place` is `scene-` and its
//! first 12 hex digits.

use std::path::{Path, PathBuf};

use clancy_formats::gamesave;
use clancy_hle::modules::xgamesave::outside;

use crate::save_import;

/// The most bytes of a scene: its zip, or its files in all.
const MAX_BYTES: u64 = 16 << 20;
/// The most files of a scene.
const MAX_FILES: usize = 64;
/// The containers a scene leaves out: the title's options of whoever made it.
pub(crate) const OPTIONS: &str = "SettingsProfileSettings~";
/// The container beside the story save that a scene keeps.
const PLAYER: &str = "Player~";
/// The first folder of every file a scene takes.
const SAVES: &str = "saves";

/// A scene, read and checked.
#[derive(Debug)]
pub(crate) struct Scene {
    /// SHA-256 of the zip, or of a folder's files ([`folder_hash`]).
    pub sha256: [u8; 32],
    /// Its files under the title's `saves` folder: the path there (`/` apart) and the bytes.
    pub files: Vec<(String, Vec<u8>)>,
    /// What was passed over, and why.
    pub skipped: Vec<(String, &'static str)>,
}

impl Scene {
    pub(crate) fn sha256_hex(&self) -> String {
        self.sha256.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The result's `place`: `scene-` and the first 12 hex digits of the SHA-256.
    pub(crate) fn place(&self) -> String {
        format!("scene-{}", &self.sha256_hex()[..12])
    }

    /// Its files' bytes.
    pub(crate) fn bytes(&self) -> u64 {
        self.files.iter().map(|(_, b)| b.len() as u64).sum()
    }
}

/// Reads and checks the scene at `path` (a zip or a folder) for the title `id`.
pub(crate) fn read(path: &Path, id: u32) -> Result<Scene, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (zip_sha, entries) = if meta.is_dir() {
        (None, read_folder(path)?)
    } else {
        if meta.len() > MAX_BYTES {
            return Err(format!("{}: larger than a scene ({} MiB)", path.display(), MAX_BYTES >> 20));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        (Some(crate::header::sha256(&bytes)), read_zip(&bytes).map_err(|why| format!("{}: {why}", path.display()))?)
    };
    let (files, skipped) = layout(entries, id)?;
    let sha256 = zip_sha.unwrap_or_else(|| folder_hash(&files));
    Ok(Scene { sha256, files, skipped })
}

/// A zip's entries, every one of them: an entry the reader would pass over (a link, an encrypted
/// entry, a name outside the archive) refuses the scene.
fn read_zip(zip: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let limits = save_import::Limits { file: MAX_BYTES, total: MAX_BYTES, entries: MAX_FILES };
    let source = save_import::zip_files_within(zip, limits, |_, _| true).map_err(str::to_owned)?;
    if let Some((name, why)) = source.skipped.first() {
        return Err(format!("{name}: {why}"));
    }
    Ok(source.entries.into_iter().map(|e| (e.name, e.bytes)).collect())
}

/// A folder's files, its links refused.
fn read_folder(root: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut total = 0u64;
    for entry in walkdir::WalkDir::new(root).follow_links(false).min_depth(1).max_depth(8).sort_by_file_name() {
        let entry = entry.map_err(|e| e.to_string())?;
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        let name = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        if entry.path_is_symlink() || save_import::is_reparse_point(entry.path()) {
            return Err(format!("{name}: a link; a scene holds its own files"));
        }
        if !entry.file_type().is_file() {
            continue;
        }
        total += entry.metadata().map_err(|e| format!("{name}: {e}"))?.len();
        if out.len() >= MAX_FILES || total > MAX_BYTES {
            return Err(format!("{}: more than a scene ({MAX_FILES} files, {} MiB)", root.display(), MAX_BYTES >> 20));
        }
        out.push((name, std::fs::read(entry.path()).map_err(|e| format!("{}: {e}", entry.path().display()))?));
    }
    Ok(out)
}

/// SHA-256 of a folder's scene: for each file in the order of its path, the path's bytes, a
/// zero byte, its length (8 bytes, little-endian) and its bytes.
fn folder_hash(files: &[(String, Vec<u8>)]) -> [u8; 32] {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut all = Vec::new();
    for (name, bytes) in sorted {
        all.extend_from_slice(name.as_bytes());
        all.push(0);
        all.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        all.extend_from_slice(bytes);
    }
    crate::header::sha256(&all)
}

/// The provider's folder of the title `id` under `saves`, as its parts.
fn provider_parts(id: u32) -> Vec<String> {
    let root = outside::provider_root(Path::new(""), &format!("00000000-0000-0000-0000-0000{id:08x}"));
    root.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect()
}

/// A container's folder: its name (letters and digits), `~` and 16 hex digits.
fn container_folder(part: &str) -> Option<&str> {
    let (name, hash) = part.split_once('~')?;
    let ok = !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric())
        && hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then_some(name)
}

/// A story container's name: `SARC` and 4 digits.
fn story(name: &str) -> bool {
    name.strip_prefix("SARC").is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `v<N>`, N from 1 and no leading zero.
fn version(part: &str) -> bool {
    part.strip_prefix('v').is_some_and(|n| !n.is_empty() && !n.starts_with('0') && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A version's file: its manifest, its blob count, or a blob (`0`, `1`...).
fn version_file(part: &str) -> bool {
    matches!(part, "manifest" | "blobs") || (!part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0')))
}

/// A manifest's names: the container's, its display name, then its blobs'.
fn manifest_names(bytes: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        out.push(String::from_utf8(tail.get(..len)?.to_vec()).ok()?);
        rest = &tail[len..];
    }
    (out.len() >= 3).then_some(out)
}

/// The scene's files under `saves`, checked: the files taken, and those passed over.
#[allow(clippy::type_complexity)]
fn layout(entries: Vec<(String, Vec<u8>)>, id: u32) -> Result<(Vec<(String, Vec<u8>)>, Vec<(String, &'static str)>), String> {
    let provider = provider_parts(id);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut skipped = Vec::new();
    // Container folder -> its version folder.
    let mut versions: std::collections::BTreeMap<String, String> = Default::default();
    for (name, bytes) in entries {
        let name = name.replace('\\', "/");
        let parts: Vec<&str> = name.split('/').collect();
        if !parts[0].eq_ignore_ascii_case(SAVES) {
            skipped.push((name, "not under saves"));
            continue;
        }
        let rest = &parts[1..];
        if rest.len() != provider.len() + 3 {
            return Err(format!("{name}: not a save's file (saves/<user>/<configuration>/<container>/v<N>/<file>)"));
        }
        if !rest.iter().zip(&provider).all(|(a, b)| a.eq_ignore_ascii_case(b)) {
            return Err(format!("{name}: another user's or title's save (this title's are under saves/{})", provider.join("/")));
        }
        let [container, version_dir, file] = [rest[provider.len()], rest[provider.len() + 1], rest[provider.len() + 2]];
        if container.to_ascii_lowercase().starts_with(&OPTIONS.to_ascii_lowercase()) {
            skipped.push((name, "the options of whoever made the scene"));
            continue;
        }
        let Some(short) = container_folder(container) else {
            return Err(format!("{name}: {container} is no container's folder"));
        };
        if !(story(short) || format!("{short}~") == PLAYER) {
            return Err(format!("{name}: {short}: a scene holds a story save and its Player only"));
        }
        if !version(version_dir) || !version_file(file) {
            return Err(format!("{name}: not a save's file"));
        }
        // One folder on a disk that does not tell the cases apart.
        if let Some(other) = versions.keys().find(|k| k.eq_ignore_ascii_case(container) && k.as_str() != container) {
            return Err(format!("{container}: and {other}, one container's folder in two cases"));
        }
        match versions.get(container) {
            Some(v) if v != version_dir => return Err(format!("{container}: two versions ({v}, {version_dir}); a scene holds one")),
            _ => {
                versions.insert(container.to_owned(), version_dir.to_owned());
            }
        }
        let path = provider.iter().map(String::as_str).chain([container, version_dir, file]).collect::<Vec<_>>().join("/");
        if files.iter().any(|(p, _)| p.eq_ignore_ascii_case(&path)) {
            return Err(format!("{name}: twice"));
        }
        files.push((path, bytes));
    }
    let players = versions.keys().filter(|c| c.starts_with(PLAYER)).count();
    if players > 1 {
        return Err(format!("{players} Player containers; a scene holds one"));
    }
    let stories: Vec<&String> = versions.keys().filter(|c| container_folder(c).is_some_and(story)).collect();
    let [only] = stories.as_slice() else {
        return Err(format!("{} story saves; a scene holds one (the one the start continues)", stories.len()));
    };
    let file_of = |container: &str, file: &str| -> Option<&Vec<u8>> {
        let path = provider.iter().map(String::as_str).chain([container, versions[container].as_str(), file]).collect::<Vec<_>>().join("/");
        files.iter().find(|(p, _)| p.eq_ignore_ascii_case(&path)).map(|(_, b)| b)
    };
    // Each version as the title reads it: its manifest's blobs all there, the count agreeing.
    for container in versions.keys() {
        let short = container_folder(container).unwrap_or_default();
        let names = file_of(container, "manifest").and_then(|m| manifest_names(m)).ok_or_else(|| format!("{container}: no manifest, or one that does not read"))?;
        if names[0] != short {
            return Err(format!("{container}: its manifest names {}", names[0]));
        }
        let blobs = names.len() - 2;
        let in_folder = files.iter().filter(|(p, _)| p.rsplit_once('/').is_some_and(|(dir, f)| dir.ends_with(&format!("/{container}/{}", versions[container])) && f.bytes().all(|b| b.is_ascii_digit()))).count();
        if (0..blobs).any(|i| file_of(container, &i.to_string()).is_none()) || in_folder != blobs {
            return Err(format!("{container}: its manifest names {blobs} blobs and the folder holds {in_folder}"));
        }
        if let Some(count) = file_of(container, "blobs") {
            if count[..] != (blobs as u32).to_le_bytes() {
                return Err(format!("{container}: its blob count is not its manifest's"));
            }
        }
    }
    // The story save: the Xbox build's, its checksums and its header blob agreeing.
    let data = file_of(only, "0").ok_or_else(|| format!("{only}: no data"))?;
    let header = file_of(only, "1").ok_or_else(|| format!("{only}: no header blob"))?;
    if !matches!(gamesave::kind(data), gamesave::Kind::Asav { version: gamesave::XBOX, kind: gamesave::STORY, .. }) {
        return Err(format!("{only}: not a story save of the Xbox build"));
    }
    gamesave::check(data, header).map_err(|e| format!("{only}: {e}"))?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, skipped))
}

/// The player's own options container (`SettingsProfileSettings`) in their title folder
/// `title`, if they have one.
pub(crate) fn player_options(title: &Path, id: u32) -> Option<PathBuf> {
    let root = save_import::provider_root(title, id).ok()?;
    let mut found = std::fs::read_dir(root).ok()?.filter_map(Result::ok).filter(|e| {
        e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&OPTIONS.to_ascii_lowercase())
    });
    let first = found.next()?.path();
    // Two of them (an older name beside it): none taken, as the title would take neither for sure.
    found.next().is_none().then_some(first)
}

/// Writes the scene into the copy's `saves` folder (made), and the player's own options
/// container `options` beside it; the bytes written.
pub(crate) fn install(scene: &Scene, saves: &Path, options: Option<&Path>, id: u32) -> std::io::Result<u64> {
    let mut bytes = 0;
    for (path, data) in &scene.files {
        let target = path.split('/').fold(saves.to_path_buf(), |p, part| p.join(part));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, data)?;
        bytes += data.len() as u64;
    }
    if let Some(options) = options {
        let root = provider_parts(id).iter().fold(saves.to_path_buf(), |p, part| p.join(part));
        let to = root.join(options.file_name().unwrap_or_default());
        for entry in walkdir::WalkDir::new(options).follow_links(false) {
            let entry = entry?;
            if entry.path_is_symlink() || save_import::is_reparse_point(entry.path()) {
                return Err(std::io::Error::other(format!("{} is a link: the benchmark does not follow it", entry.path().display())));
            }
            let target = to.join(entry.path().strip_prefix(options).unwrap_or(entry.path()));
            if entry.file_type().is_dir() {
                std::fs::create_dir_all(&target)?;
            } else if entry.file_type().is_file() {
                bytes += std::fs::copy(entry.path(), &target)?;
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "saves/0009000000000001/00000000-0000-0000-0000-00007952987a";
    const STORY: &str = "SARC0000~f3a9b4e1a0576c96";
    const PLAYER_DIR: &str = "Player~333dc56ddffd8ea0";
    const OPTIONS_DIR: &str = "SettingsProfileSettings~0b4e25fca06268d0";
    const ID: u32 = 0x7952_987A;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-bench-scene-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn manifest(names: &[&str]) -> Vec<u8> {
        names.iter().flat_map(|n| (n.len() as u32).to_le_bytes().into_iter().chain(n.bytes())).collect()
    }

    /// A story save's data and header blobs.
    fn story_blobs(tag: u8) -> (Vec<u8>, Vec<u8>) {
        let details = gamesave::Details::named("Scene");
        let placement = gamesave::Placement { container: "SARC0000".into(), slot: 0, time: 0 };
        let data = gamesave::plain(&save_import::tests::jsav(tag), &details, &placement).unwrap();
        let header = gamesave::header_blob(&data).to_vec();
        (data, header)
    }

    /// A scene's entries as the title writes them: a story save, its Player, and options.
    fn entries() -> Vec<(String, Vec<u8>)> {
        let (data, header) = story_blobs(1);
        let blobs = 2u32.to_le_bytes().to_vec();
        vec![
            (format!("{ROOT}/{STORY}/v3/0"), data),
            (format!("{ROOT}/{STORY}/v3/1"), header),
            (format!("{ROOT}/{STORY}/v3/blobs"), blobs.clone()),
            (format!("{ROOT}/{STORY}/v3/manifest"), manifest(&["SARC0000", "SARC0000", "Save Game Data", "Save Game Header"])),
            (format!("{ROOT}/{PLAYER_DIR}/v12/0"), vec![7; 40]),
            (format!("{ROOT}/{PLAYER_DIR}/v12/1"), vec![8; 296]),
            (format!("{ROOT}/{PLAYER_DIR}/v12/manifest"), manifest(&["Player", "Player", "Save Game Data", "Save Game Header"])),
            (format!("{ROOT}/{OPTIONS_DIR}/v15/0"), b"{\"someone\":\"else\"}".to_vec()),
            (format!("{ROOT}/{OPTIONS_DIR}/v15/manifest"), manifest(&["SettingsProfileSettings", "SettingsProfileSettings", "Data"])),
            ("README.txt".to_owned(), b"where it came from".to_vec()),
        ]
    }

    /// A zip of `entries`, the story's data deflated.
    fn zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let list: Vec<(&str, &[u8], bool, Option<u32>)> = entries.iter().map(|(n, b)| (n.as_str(), b.as_slice(), n.ends_with("/0"), None)).collect();
        save_import::tests::zip(&list)
    }

    #[test]
    fn a_scene_keeps_its_story_save_and_player_and_leaves_the_makers_options() {
        let (files, skipped) = layout(entries(), ID).unwrap();
        let names: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names.len(), 7);
        assert!(names.iter().all(|n| n.starts_with("0009000000000001/00000000-0000-0000-0000-00007952987a/")), "{names:?}");
        assert!(names.iter().all(|n| !n.contains("SettingsProfileSettings")), "{names:?}");
        assert!(names.contains(&"0009000000000001/00000000-0000-0000-0000-00007952987a/SARC0000~f3a9b4e1a0576c96/v3/0"));
        let why: Vec<&str> = skipped.iter().map(|(_, w)| *w).collect();
        assert_eq!(why, ["the options of whoever made the scene", "the options of whoever made the scene", "not under saves"]);
    }

    #[test]
    fn a_scene_is_refused_for_what_would_not_start_the_same_place() {
        let refused = |change: &dyn Fn(&mut Vec<(String, Vec<u8>)>)| {
            let mut e = entries();
            change(&mut e);
            layout(e, ID).unwrap_err()
        };
        // A second story save: which one the start continues would not be sure.
        let second = refused(&|e| {
            let (data, header) = story_blobs(2);
            let dir = format!("{ROOT}/SARC0001~f3a9b5e1a0576e49/v1");
            e.push((format!("{dir}/0"), data));
            e.push((format!("{dir}/1"), header));
            e.push((format!("{dir}/manifest"), manifest(&["SARC0001", "SARC0001", "Save Game Data", "Save Game Header"])));
        });
        assert!(second.contains("2 story saves"), "{second}");
        // No story save at all.
        assert!(refused(&|e| e.retain(|(n, _)| !n.contains(STORY))).contains("0 story saves"));
        // One container's folder in two cases (one folder on the disk), and two Players.
        let upper = PLAYER_DIR.to_ascii_uppercase().replace("PLAYER~", "Player~");
        let cased = refused(&|e| e.push((format!("{ROOT}/{upper}/v13/0"), vec![1])));
        assert!(cased.contains("two cases"), "{cased}");
        let players = refused(&|e| {
            let dir = format!("{ROOT}/Player~0123456789abcdef/v1");
            e.push((format!("{dir}/0"), vec![1]));
            e.push((format!("{dir}/1"), vec![2]));
            e.push((format!("{dir}/manifest"), manifest(&["Player", "Player", "Save Game Data", "Save Game Header"])));
        });
        assert!(players.contains("2 Player containers"), "{players}");
        // Two versions of one container.
        assert!(refused(&|e| e.push((format!("{ROOT}/{STORY}/v4/0"), vec![1]))).contains("two versions"));
        // A data blob changed: its header blob no longer agrees.
        assert!(refused(&|e| e[0].1[0x158] ^= 1).contains(STORY));
        // A save of another title or user.
        assert!(refused(&|e| e[0].0 = e[0].0.replace("0009000000000001", "0009000000000002")).contains("another user's"));
        // A container the scene does not hold, and a file no version has.
        assert!(refused(&|e| e.push((format!("{ROOT}/Other~0123456789abcdef/v1/0"), vec![1]))).contains("story save and its Player only"));
        assert!(refused(&|e| e.push((format!("{ROOT}/{STORY}/v3/extra.txt"), vec![1]))).contains("not a save's file"));
        assert!(refused(&|e| e.push((format!("{ROOT}/{STORY}/v3/x/0"), vec![1]))).contains("not a save's file"));
        // A blob the manifest does not name, a missing one, a wrong count.
        assert!(refused(&|e| e.push((format!("{ROOT}/{STORY}/v3/2"), vec![1]))).contains("holds 3"));
        assert!(refused(&|e| e.retain(|(n, _)| !n.ends_with(&format!("{PLAYER_DIR}/v12/1")))).contains("holds 1"));
        assert!(refused(&|e| e[2].1 = 3u32.to_le_bytes().to_vec()).contains("blob count"));
        assert!(refused(&|e| e.retain(|(n, _)| !n.ends_with(&format!("{STORY}/v3/manifest")))).contains("no manifest"));
        // The Player's data where the story's should be.
        assert!(refused(&|e| e[0].1 = vec![7; 40]).contains("not a story save"));
    }

    #[test]
    fn a_zip_and_a_folder_give_the_same_files_and_the_zip_is_marked_by_its_sha256() {
        let d = dir("read");
        let archive = zip(&entries());
        let file = d.join("scene.zip");
        std::fs::write(&file, &archive).unwrap();
        let from_zip = read(&file, ID).unwrap();
        assert_eq!(from_zip.sha256, crate::header::sha256(&archive));
        assert_eq!(from_zip.place(), format!("scene-{}", &from_zip.sha256_hex()[..12]));
        assert_eq!(from_zip.place().len(), 18);

        let folder = d.join("scene");
        for (name, bytes) in entries() {
            let path = folder.join(name.replace('/', "\\"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let from_folder = read(&folder, ID).unwrap();
        assert_eq!(from_folder.files, from_zip.files);
        assert_eq!(from_folder.sha256, folder_hash(&from_folder.files));
        // The same folder, the same mark; a byte changed, another.
        assert_eq!(read(&folder, ID).unwrap().sha256, from_folder.sha256);
        std::fs::write(folder.join(format!("{ROOT}/{PLAYER_DIR}/v12/0").replace('/', "\\")), [9; 40]).unwrap();
        assert_ne!(read(&folder, ID).unwrap().sha256, from_folder.sha256);
        // Not a zip, nor there.
        std::fs::write(d.join("not.zip"), b"hello").unwrap();
        assert!(read(&d.join("not.zip"), ID).is_err());
        assert!(read(&d.join("missing.zip"), ID).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_zip_with_an_entry_the_reader_passes_over_is_refused() {
        let mut e = entries();
        e.push(("../outside.txt".to_owned(), b"x".to_vec()));
        assert!(read_zip(&zip(&e)).unwrap_err().contains("outside the archive"));
    }

    /// A real scene's zip (`CLANCY_TEST_SCENE`): read, checked, and its story save and Player
    /// alone taken.
    #[test]
    #[ignore = "needs a scene's zip (CLANCY_TEST_SCENE)"]
    fn a_real_scene_reads() {
        let path = PathBuf::from(std::env::var_os("CLANCY_TEST_SCENE").expect("CLANCY_TEST_SCENE"));
        let scene = read(&path, ID).unwrap();
        println!("{} {} files {} bytes", scene.place(), scene.files.len(), scene.bytes());
        assert_eq!(scene.sha256, crate::header::sha256(&std::fs::read(&path).unwrap()));
        assert!(scene.files.iter().all(|(p, _)| p.contains("/SARC0000~") || p.contains("/Player~")));
        assert!(scene.skipped.is_empty());
    }

    #[test]
    fn the_scene_and_the_players_own_options_go_into_the_copy() {
        let d = dir("install");
        // The player's title folder: their options, and a story save that must not come along.
        let player = d.join("player").join("7952987A");
        let root = player.join(ROOT.replace('/', "\\"));
        let options = root.join(OPTIONS_DIR).join("v2");
        std::fs::create_dir_all(&options).unwrap();
        std::fs::write(options.join("0"), b"{\"mine\":1}").unwrap();
        std::fs::create_dir_all(root.join("SARC0015~f3ad35e1a05a7da0").join("v85")).unwrap();
        let found = player_options(&player, ID).unwrap();
        assert!(found.ends_with(OPTIONS_DIR));

        let (files, skipped) = layout(entries(), ID).unwrap();
        let scene = Scene { sha256: folder_hash(&files), files, skipped };
        let saves = d.join("copy").join("saves");
        let written = install(&scene, &saves, Some(&found), ID).unwrap();
        assert_eq!(written, scene.bytes() + 10);
        let copy_root = saves.join("0009000000000001").join("00000000-0000-0000-0000-00007952987a");
        let mut containers: Vec<String> = std::fs::read_dir(&copy_root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        containers.sort();
        assert_eq!(containers, [PLAYER_DIR, STORY, OPTIONS_DIR]);
        assert_eq!(std::fs::read(copy_root.join(OPTIONS_DIR).join("v2").join("0")).unwrap(), b"{\"mine\":1}");
        assert_eq!(std::fs::read(copy_root.join(STORY).join("v3").join("0")).unwrap(), scene.files.iter().find(|(p, _)| p.ends_with(&format!("{STORY}/v3/0"))).unwrap().1);
        // Without options of the player's, the scene alone.
        let bare = d.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert!(player_options(&bare, ID).is_none());
        assert_eq!(install(&scene, &d.join("copy2").join("saves"), None, ID).unwrap(), scene.bytes());
        let _ = std::fs::remove_dir_all(&d);
    }
}
