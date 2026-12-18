//! Updates: the latest release by the release page's redirect (GitHub's API only when there is
//! none: it answers 60 requests an hour per address), and the update installed over this folder.

use std::path::{Path, PathBuf};

use crate::paths::{LAUNCHER_EXE, RELEASE_API, RELEASE_DOWNLOAD, RELEASE_LATEST, RELEASES_API, REPO_URL, Root};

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
    use anyhow::bail;
    if crate::paths::game_running() {
        bail!("{}", "close the game first");
    }
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s;
        }
    };
    let work = std::env::temp_dir().join(format!("clancy-update-{}-{}", release.version_text(),std::process::id()));
    std::fs::create_dir(&work)?;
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
        say("copy".into());
        if crate::paths::game_running() { bail!("close the game first"); }
        staged_install(&x, &root.dir)
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// Copy into a sibling tree on the destination volume. Keep the old
/// shaders as a unit, even if installing a later file fails.
fn staged_install(source: &Path, dest: &Path) -> anyhow::Result<()> {
    use std::fs;
    use anyhow::{ensure, bail};
    fn files(dir: &Path, rel: &Path, paths: &mut Vec<PathBuf>) -> anyhow::Result<()> {
        for entry in std::fs::read_dir(dir.join(rel))? {
            let e = entry?;
            let path = rel.join(e.file_name());
            let lower = path.to_string_lossy().to_lowercase();
            anyhow::ensure!(!matches!(lower.split(['\\','/']).next(), Some("data"|"logs"|"cache"|"backups"|"launcher.ini"|"clancy launcher.exe.old")), "unexpected user data in update");
            if e.file_type()?.is_dir() && path != Path::new("bin/shader-replace") { files(dir, &path, paths)?; }
            else { paths.push(path); }
        }
        Ok(())
    }
    let shaders = source.join("bin/shader-replace");
    ensure!(shaders.is_dir() && fs::read_dir(&shaders)?.any(|f| f.is_ok_and(|f| f.path().extension().is_some_and(|x| x=="dxil"))), "incomplete shader set");
    let temp = dest.join(format!(".clancy-update-{}",std::process::id()));
    let new = temp.join("new");
    let old = temp.join("old");
    fs::create_dir(&temp)?;
    let mut undo = Vec::<(PathBuf,PathBuf,bool)>::new();
    let result = (|| -> anyhow::Result<()> {
        crate::play::copy_tree(source,&new)?;
        let mut paths = Vec::new();
        files(&new, Path::new(""), &mut paths)?;
        // The running launcher goes last. Nothing still needs changing once it is swapped.
        paths.sort_by_key(|p| (p==Path::new(LAUNCHER_EXE),p.to_owned()));
        for p in paths {
            let live = dest.join(&p);
            let saved = if p==Path::new(LAUNCHER_EXE) { old_path(&live) } else { old.join(&p) };
            let exists = live.try_exists()?;
            fs::create_dir_all(live.parent().unwrap())?;
            ensure!(fs::canonicalize(live.parent().unwrap())?.starts_with(fs::canonicalize(dest)?), "unexpected update destination");
            if exists {
                ensure!(live.is_dir()==new.join(&p).is_dir(),"update type mismatch for {}", p.display());
                ensure!(!saved.try_exists()?, "previous version still exists");
                fs::create_dir_all(saved.parent().unwrap())?;
                fs::rename(&live, &saved)?;
            }
            undo.push((p.clone(), saved, exists));
            fs::rename(new.join(&p), live)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut incomplete = false;
        for (p,saved,exists) in undo.into_iter().rev() {
            let live = dest.join(&p);
            let rollback = (|| -> std::io::Result<()> {
                if live.try_exists()? { fs::rename(&live,new.join(&p))?; }
                if exists { fs::rename(&saved, &live)?; }
                Ok(())
            })();
            incomplete |= rollback.is_err();
        }
        if incomplete { bail!("{error:#}. Rollback incomplete, preserved files at {}",temp.display()); }
        let _ = fs::remove_dir_all(&temp);
        return Err(error);
    }
    let _ = fs::remove_dir_all(temp);
    Ok(())
}

#[test]
fn staged_update_rolls_back_after_shader_swap() {
    use std::fs;
    let root=std::env::temp_dir().join(format!("update-test-{}-{}",std::process::id(),crate::paths::stamp_now()));
    let src=root.join("src");
    let dst=root.join("dst");
    for (d,content) in [(&src,"new"),(&dst,"old")] {
        fs::create_dir_all(d.join("bin/shader-replace")).unwrap();
        fs::write(d.join("bin/shader-replace").join(format!("{content}.dxil")),content).unwrap();
        fs::write(d.join("bin/clancy.exe"),content).unwrap();
    }
    fs::write(dst.join("launcher.ini"),"keep").unwrap();
    fs::write(src.join("z-block"),"new").unwrap();
    fs::create_dir(dst.join("z-block")).unwrap();
    assert!(staged_install(&src,&dst).is_err());
    assert_eq!(fs::read(dst.join("bin/clancy.exe")).unwrap(),b"old");
    assert!(dst.join("bin/shader-replace/old.dxil").is_file());
    assert!(!dst.join("bin/shader-replace/new.dxil").exists());
    fs::remove_dir(dst.join("z-block")).unwrap();
    staged_install(&src,&dst).unwrap();
    assert!(dst.join("bin/shader-replace/new.dxil").is_file());
    assert!(!dst.join("bin/shader-replace/old.dxil").exists());
    assert_eq!(fs::read(dst.join("launcher.ini")).unwrap(),b"keep");
    fs::remove_dir_all(root).unwrap();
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
}
