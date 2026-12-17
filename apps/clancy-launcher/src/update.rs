//! Updates: the latest release by the release page's redirect (GitHub's API only when there is
//! none: it answers 60 requests an hour per address), and the update installed over this folder.

use std::path::{Path, PathBuf};

use crate::paths::{LAUNCHER_EXE, RELEASE_API, RELEASE_DOWNLOAD, RELEASE_LATEST, RELEASES_API, REPO_URL, Root};
use crate::services::robocopy;

/// A release's version as numbers (`v1.5.6` or `1.5.6`).
pub fn version_of(text: &str) -> Option<(u32, u32, u32)> {
    let t = text.trim().trim_start_matches('v');
    let mut p = t.split('.');
    let a = p.next()?.parse().ok()?;
    let b = p.next()?.parse().ok()?;
    let c = p.next()?.parse().ok()?;
    p.next().is_none().then_some((a, b, c))
}

/// A version's place in order: its numbers, then a release (`u32::MAX`) after its test builds
/// (`-test.N`: N). `v1.7.0` and `1.7.0-test.2`; anything else is `None`.
pub fn order_of(text: &str) -> Option<(u32, u32, u32, u32)> {
    let t = text.trim().trim_start_matches('v');
    let (base, suffix) = match t.split_once('-') {
        Some((b, s)) => (b, Some(s)),
        None => (t, None),
    };
    let (a, b, c) = version_of(base)?;
    // A date-like tag (v2026.12.06, the first release's) is no version: read as one, it
    // passed every 1.x and the test channel offered it (#316).
    if a >= 100 {
        return None;
    }
    let n = match suffix {
        None => u32::MAX,
        Some(s) => s.strip_prefix("test.")?.parse().ok()?,
    };
    Some((a, b, c, n))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: (u32, u32, u32),
    pub tag: String,
    /// [`order_of`] the tag.
    pub order: (u32, u32, u32, u32),
}

impl Release {
    /// The version as its tag names it, with a test build's suffix (`1.7.0-test.1`).
    pub fn version_text(&self) -> String {
        self.tag.trim_start_matches('v').to_owned()
    }
    /// A test build (from the test channel).
    pub fn is_test(&self) -> bool {
        self.order.3 != u32::MAX
    }
    pub fn name(&self) -> String {
        format!("Clancy-{}.zip", self.version_text())
    }
    /// The release's page on GitHub, with its notes.
    pub fn notes_url(&self) -> String {
        format!("{REPO_URL}/releases/tag/{}", self.tag)
    }
    pub fn zip_url(&self) -> String {
        format!("{RELEASE_DOWNLOAD}/{}/{}", self.tag, self.name())
    }
}

pub fn release_of_tag(tag: &str) -> Option<Release> {
    let order = order_of(tag)?;
    Some(Release { version: (order.0, order.1, order.2), tag: tag.trim().to_owned(), order })
}

/// The newest release or test build (`-test.N`, published as pre-releases) of the last 30, by
/// [`order_of`]: the test channel's (`update_channel = test`).
pub fn latest_with_tests() -> anyhow::Result<Option<Release>> {
    let json = clancy_net::text(RELEASES_API)?;
    Ok(tags_in_json(&json).iter().filter_map(|t| release_of_tag(t)).max_by_key(|r| r.order))
}

/// Every `tag_name` of a JSON list of releases.
fn tags_in_json(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = json;
    while let Some(at) = rest.find("\"tag_name\"") {
        rest = &rest[at..];
        if let Some(t) = tag_in_json(rest) {
            out.push(t);
        }
        rest = &rest["\"tag_name\"".len()..];
    }
    out
}

/// The latest release (`Ok(None)`: none the launcher can read).
pub fn latest() -> anyhow::Result<Option<Release>> {
    match clancy_net::location(RELEASE_LATEST) {
        Ok(to) => {
            let tag = to.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
            if let Some(r) = release_of_tag(&tag) {
                return Ok(Some(r));
            }
        }
        Err(e) => {
            // No redirect (GitHub changed the page?): the API, once.
            let json = clancy_net::text(RELEASE_API).map_err(|_| e)?;
            return Ok(tag_in_json(&json).and_then(|t| release_of_tag(&t)));
        }
    }
    let json = clancy_net::text(RELEASE_API)?;
    Ok(tag_in_json(&json).and_then(|t| release_of_tag(&t)))
}

/// The `tag_name` of a release's JSON.
fn tag_in_json(json: &str) -> Option<String> {
    let at = json.find("\"tag_name\"")? + "\"tag_name\"".len();
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_owned())
}

/// What the installation is doing, for the window.
pub type Progress = std::sync::Arc<std::sync::Mutex<String>>;

/// Downloads, checks and installs `release` over the launcher's folder; `Ok(())` when done. The
/// running launcher is renamed (`Clancy Launcher.exe.old`, deleted at the next start) so that
/// the release's can take its place.
pub fn install(root: &Root, release: &Release, progress: &Progress) -> anyhow::Result<()> {
    use anyhow::{Context, bail};
    if crate::paths::game_running() {
        bail!("{}", "close the game first");
    }
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    let work = std::env::temp_dir().join(format!("clancy-update-{}", release.version_text()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let result = (|| -> anyhow::Result<()> {
        let zip = work.join(release.name());
        clancy_net::download(&release.zip_url(), &zip, |done, total| {
            say(match total {
                Some(t) if t > 0 => format!("{} / {} MB", done >> 20, t >> 20),
                _ => format!("{} MB", done >> 20),
            });
        })?;
        let sum = clancy_net::text(&format!("{}.sha256", release.zip_url()))?;
        let want = sum.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
        let got = clancy_net::sha256_file(&zip)?;
        if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) || got != want {
            bail!("SHA-256 {got}, expected {want}");
        }
        say("unzip".into());
        let x = work.join("x");
        clancy_net::unzip(&zip, &x, &[])?;
        let version = std::fs::read_to_string(x.join("VERSION")).ok().and_then(|t| t.lines().next().map(|l| l.trim().to_owned()));
        if !x.join("bin").join("clancy.exe").is_file() || version.is_none() {
            bail!("the zip is not a Clancy release folder");
        }
        if version.as_deref() != Some(release.version_text().as_str()) {
            bail!("the zip's VERSION is not the release's");
        }
        say("backup".into());
        backup_current(root).context("backing up current version")?;
        say("copy".into());
        // The replacement shaders as the release has them (a shader dropped there must go).
        let code = robocopy(&x.join("bin").join("shader-replace"), &root.dir.join("bin").join("shader-replace"), &["/MIR"]);
        if code >= 8 {
            bail!("robocopy {code} (shader-replace)");
        }
        // This launcher out of the way of the release's (a running executable can be renamed,
        // not written over).
        let me = std::env::current_exe().context("the launcher's own path")?;
        let target = root.dir.join(LAUNCHER_EXE);
        if x.join(LAUNCHER_EXE).is_file() && same_file(&me, &target) {
            let old = old_path(&target);
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&target, &old).context("renaming the running launcher")?;
        }
        // The rest copied over, adding and replacing only: data, cache, logs, launcher.ini and the
        // downloaded DLLs are not in the zip and stay.
        let shaders = x.join("bin").join("shader-replace");
        let code = robocopy(&x, &root.dir, &["/E", "/XD", &shaders.display().to_string()]);
        if code >= 8 {
            bail!("robocopy {code}");
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

pub fn old_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// At the start: what an update left (the previous launcher renamed) and what the PowerShell
/// launcher's folders kept after updates (they only add files), which antivirus programs flag.
pub fn tidy(root: &Root) {
    let me = root.dir.join(LAUNCHER_EXE);
    let _ = std::fs::remove_file(old_path(&me));
    if root.packaged && me.is_file() {
        for leftover in ["launcher.ps1", "install-deps.ps1", "install-deps.cmd"] {
            let _ = std::fs::remove_file(root.dir.join(leftover));
        }
    }
}

/// Metadata for a pre-update backup saved under `backups\previous-version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupInfo {
    pub version: String,
    pub timestamp: String,
}

pub fn backup_dir(root: &Root) -> PathBuf {
    root.dir.join("backups").join("previous-version")
}

pub fn previous_backup(root: &Root) -> Option<BackupInfo> {
    let dir = backup_dir(root);
    if !dir.join("backup.ini").is_file() || !dir.join("VERSION").is_file() || !dir.join("bin").join("clancy.exe").is_file() {
        return None;
    }
    let text = std::fs::read_to_string(dir.join("backup.ini")).ok()?;
    let mut version = String::new();
    let mut timestamp = String::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "version" => version = v.trim().to_owned(),
            "timestamp" => timestamp = v.trim().to_owned(),
            _ => {}
        }
    }
    (!version.is_empty()).then_some(BackupInfo { version, timestamp })
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_tree(&from, &to)?;
        } else if ty.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Snapshots the currently installed Clancy binaries, config files, and per-title `.ini` files
/// into `backups\previous-version`, excluding game saves and shader caches.
pub fn backup_current(root: &Root) -> anyhow::Result<()> {
    let dir = backup_dir(root);
    let tmp = root.dir.join("backups").join("previous-version.tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let res = (|| -> anyhow::Result<()> {
        for entry in std::fs::read_dir(&root.dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            if name.to_string_lossy().to_ascii_lowercase().ends_with(".old") {
                continue;
            }
            std::fs::copy(entry.path(), tmp.join(name))?;
        }
        let bin = root.dir.join("bin");
        if bin.is_dir() {
            copy_tree(&bin, &tmp.join("bin"))?;
        }
        if let Some(layer) = &root.layer
            && layer.data.is_dir()
        {
            for title in std::fs::read_dir(&layer.data)?.flatten() {
                if !title.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let title_dst = tmp.join("title-ini").join(title.file_name());
                for item in std::fs::read_dir(title.path())?.flatten() {
                    if !item.file_type().is_ok_and(|t| t.is_file()) {
                        continue;
                    }
                    let name = item.file_name();
                    if name.to_string_lossy().to_ascii_lowercase().ends_with(".ini") {
                        std::fs::create_dir_all(&title_dst)?;
                        std::fs::copy(item.path(), title_dst.join(name))?;
                    }
                }
            }
        }
        let info = format!("version = {}\r\ntimestamp = {}\r\n", root.version, crate::paths::stamp_now());
        std::fs::write(tmp.join("backup.ini"), info)?;
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::rename(&tmp, &dir)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    res
}

/// Restores the previously backed-up Clancy version and its settings while keeping saves and caches intact.
pub fn restore_previous(root: &Root, progress: &Progress) -> anyhow::Result<String> {
    use anyhow::{Context, bail};
    if crate::paths::game_running() {
        bail!("{}", "close the game first");
    }
    let info = previous_backup(root).ok_or_else(|| anyhow::anyhow!("no previous version backup found"))?;
    let backup = backup_dir(root);
    if let Ok(mut p) = progress.lock() {
        *p = "restore".into();
    }
    let me = std::env::current_exe().context("the launcher's own path")?;
    let target = root.dir.join(LAUNCHER_EXE);
    if backup.join(LAUNCHER_EXE).is_file() && same_file(&me, &target) {
        let old = old_path(&target);
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&target, &old).context("renaming the running launcher")?;
    }
    let bin_src = backup.join("bin");
    let bin_dst = root.dir.join("bin");
    if bin_src.is_dir() {
        let code = robocopy(&bin_src, &bin_dst, &["/MIR"]);
        if code >= 8 {
            bail!("robocopy {code} (bin)");
        }
    }
    for entry in std::fs::read_dir(&backup)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy().eq_ignore_ascii_case("backup.ini") {
            continue;
        }
        std::fs::copy(entry.path(), root.dir.join(name))?;
    }
    let title_ini = backup.join("title-ini");
    if title_ini.is_dir()
        && let Some(layer) = &root.layer
    {
        for title in std::fs::read_dir(&title_ini)?.flatten() {
            if !title.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let dst = layer.data.join(title.file_name());
            std::fs::create_dir_all(&dst)?;
            for item in std::fs::read_dir(title.path())?.flatten() {
                if item.file_type().is_ok_and(|t| t.is_file()) {
                    std::fs::copy(item.path(), dst.join(item.file_name()))?;
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&backup);
    Ok(info.version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_tags() {
        assert_eq!(order_of("v1.7.0"), Some((1, 7, 0, u32::MAX)));
        assert_eq!(order_of("v1.7.0-test.2"), Some((1, 7, 0, 2)));
        assert!(order_of("v1.7.0-test.2") < order_of("1.7.0"));
        assert!(order_of("v1.7.0-test.1") > order_of("1.6.5"));
        assert_eq!(order_of("v1.7.0-linux.1"), None);
        assert_eq!(order_of("v2026.12.06"), None);
        let r = release_of_tag("v1.7.0-test.1").unwrap();
        assert_eq!((r.version_text().as_str(), r.name().as_str(), r.is_test()), ("1.7.0-test.1", "Clancy-1.7.0-test.1.zip", true));
        let json = r#"[{"tag_name": "v1.7.0-test.1","prerelease":true},{"tag_name":"v1.6.5"},{"tag_name":"v1.7.0-linux.1"}]"#;
        assert_eq!(tags_in_json(json), ["v1.7.0-test.1", "v1.6.5", "v1.7.0-linux.1"]);
        assert_eq!(version_of("v1.5.6"), Some((1, 5, 6)));
        assert_eq!(version_of("1.10.0"), Some((1, 10, 0)));
        assert_eq!(version_of("v2026.12.06.1"), None);
        assert!(version_of("v1.5.6").unwrap() > version_of("1.5.5").unwrap());
        let r = release_of_tag("v1.5.6").unwrap();
        assert_eq!(r.zip_url(), "https://github.com/ka1qux/clancy-larp/releases/download/v1.5.6/Clancy-1.5.6.zip");
        assert_eq!(tag_in_json(r#"{"url":"x","tag_name": "v1.5.6","name":"y"}"#).as_deref(), Some("v1.5.6"));
    }

    #[test]
    fn backup_and_restore_preserves_saves_and_cache_and_recovers_previous_version() {
        let dir = std::env::temp_dir().join(format!("clancy-rollback-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin").join("shader-replace")).unwrap();
        std::fs::create_dir_all(dir.join("data").join("7952987A").join("saves")).unwrap();
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(dir.join("VERSION"), "1.9.4\n").unwrap();
        std::fs::write(dir.join("launcher.ini"), "upscaler = fsr quality\n").unwrap();
        std::fs::write(dir.join("bin").join("clancy.exe"), "old-clancy").unwrap();
        std::fs::write(dir.join("bin").join("shader-replace").join("old.dxil"), "old-shader").unwrap();
        std::fs::write(dir.join("data").join("7952987A").join("settings.ini"), "crowd_density = 50%\n").unwrap();
        std::fs::write(dir.join("data").join("7952987A").join("saves").join("slot0.sav"), "save-v1").unwrap();
        std::fs::write(dir.join("cache").join("pipe.bin"), "cache-v1").unwrap();

        let root = Root::at(&dir);
        assert!(previous_backup(&root).is_none());
        backup_current(&root).unwrap();
        let info = previous_backup(&root).expect("backup should exist");
        assert_eq!(info.version, "1.9.4");

        // Simulate an update to 1.9.5 plus new save/cache writes after updating.
        std::fs::write(dir.join("VERSION"), "1.9.5\n").unwrap();
        std::fs::write(dir.join("launcher.ini"), "upscaler = dlss quality\n").unwrap();
        std::fs::write(dir.join("bin").join("clancy.exe"), "new-clancy").unwrap();
        std::fs::write(dir.join("bin").join("shader-replace").join("new.dxil"), "new-shader").unwrap();
        std::fs::write(dir.join("data").join("7952987A").join("settings.ini"), "crowd_density = 100%\n").unwrap();
        std::fs::write(dir.join("data").join("7952987A").join("saves").join("slot1.sav"), "save-v2").unwrap();
        std::fs::write(dir.join("cache").join("pipe2.bin"), "cache-v2").unwrap();

        let progress = Progress::default();
        let restored = restore_previous(&root, &progress).unwrap();
        assert_eq!(restored, "1.9.4");
        assert_eq!(std::fs::read_to_string(dir.join("VERSION")).unwrap(), "1.9.4\n");
        assert_eq!(std::fs::read_to_string(dir.join("launcher.ini")).unwrap(), "upscaler = fsr quality\n");
        assert_eq!(std::fs::read_to_string(dir.join("bin").join("clancy.exe")).unwrap(), "old-clancy");
        assert!(dir.join("bin").join("shader-replace").join("old.dxil").is_file());
        assert!(!dir.join("bin").join("shader-replace").join("new.dxil").exists());
        assert_eq!(std::fs::read_to_string(dir.join("data").join("7952987A").join("settings.ini")).unwrap(), "crowd_density = 50%\n");
        // Saves and shader caches remain untouched.
        assert_eq!(std::fs::read_to_string(dir.join("data").join("7952987A").join("saves").join("slot0.sav")).unwrap(), "save-v1");
        assert_eq!(std::fs::read_to_string(dir.join("data").join("7952987A").join("saves").join("slot1.sav")).unwrap(), "save-v2");
        assert_eq!(std::fs::read_to_string(dir.join("cache").join("pipe.bin")).unwrap(), "cache-v1");
        assert_eq!(std::fs::read_to_string(dir.join("cache").join("pipe2.bin")).unwrap(), "cache-v2");
        assert!(previous_backup(&root).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
