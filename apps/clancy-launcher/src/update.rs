//! Updates: the latest release by the release page's redirect (GitHub's API only when there is
//! none: it answers 60 requests an hour per address), and the update installed over this folder.

use std::path::{Path, PathBuf};
use std::time::Duration;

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
    // This folder's game only: another folder's runs from its own files.
    if root.layer.as_ref().is_some_and(|l| !crate::paths::game_processes_of(&l.exe).is_empty()) {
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

/// How long a launcher left open waits to look for a newer version again.
pub const RECHECK_EVERY: Duration = Duration::from_secs(3 * 60 * 60);

/// A window brought back to the front looks again when the last look is this old. It is also the
/// least there is between two looks: the test channel asks GitHub's API, which answers 60
/// requests an hour per address (a look every 30 minutes is two of them).
pub const RECHECK_ON_FOCUS: Duration = Duration::from_secs(30 * 60);

/// What decides whether the open launcher looks for a newer version now ([`Recheck::due`]). All
/// of it is given, the time too, so that the answer is a function of these and nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recheck {
    /// The check is on (`update_check` in `launcher.ini`).
    pub on: bool,
    /// A packaged launcher: a source tree has nothing to update.
    pub packaged: bool,
    /// A download or a look is under way.
    pub busy: bool,
    /// A newer version is known already: it stays on the pages (a look for a still newer one
    /// keeps it shown, and a failed one gives it back), and no look of the launcher's own is made.
    pub known: bool,
    /// This folder's game is running.
    pub game_running: bool,
    /// The window just came back to the front.
    pub focus_gained: bool,
    /// How long ago the last look ended, whether it found, found nothing or failed (a failed
    /// look counts: else an offline PC would ask again at every frame); `None`: no look yet (the
    /// first is the start's).
    pub since: Option<Duration>,
}

impl Recheck {
    /// Whether to look now: every [`RECHECK_EVERY`], and at the window's return to the front once
    /// the last look is [`RECHECK_ON_FOCUS`] old; never while it is off, a download or a look
    /// is under way, a newer version is known or the game runs.
    pub fn due(&self) -> bool {
        if !self.on || !self.packaged || self.busy || self.known || self.game_running {
            return false;
        }
        self.since.is_some_and(|since| since >= RECHECK_EVERY || (self.focus_gained && since >= RECHECK_ON_FOCUS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    /// A launcher that may look: on, packaged, idle, the last look `minutes` ago.
    fn open(minutes: u32) -> Recheck {
        Recheck { on: true, packaged: true, since: Some(MIN * minutes), ..Recheck::default() }
    }

    /// L3: every three hours on its own, and at the window's return after 30 minutes; never
    /// before, and nothing with no look yet (the start's own comes first).
    #[test]
    fn an_open_launcher_looks_every_three_hours_and_at_the_windows_return() {
        assert!(RECHECK_ON_FOCUS >= 30 * MIN && RECHECK_EVERY >= RECHECK_ON_FOCUS);
        assert!(!open(179).due());
        assert!(open(180).due());
        assert!(open(24 * 60).due());
        // The return to the front: only once the last look is half an hour old.
        let back = |minutes| Recheck { focus_gained: true, ..open(minutes) };
        assert!(!back(0).due());
        assert!(!back(29).due());
        assert!(back(30).due());
        assert!(back(90).due());
        // Without the return, half an hour is nothing.
        assert!(!open(30).due() && !open(150).due());
        // No look yet: nobody asks (the first look is the start's).
        assert!(!Recheck { since: None, focus_gained: true, ..open(0) }.due());
    }

    /// The test channel's GitHub API allows 60 requests an hour: a failed look is a look (it is
    /// stamped as one), so an offline PC does not ask again at each frame or each click on the window.
    #[test]
    fn a_look_that_failed_waits_as_long_as_one_that_found_nothing() {
        // A failure ended a minute ago: not due by the timer, nor by the window's return.
        assert!(!open(1).due());
        assert!(!Recheck { focus_gained: true, ..open(1) }.due());
        // And the shortest wait between two looks is the half hour, whatever came before.
        assert!((0..30).all(|m| !Recheck { focus_gained: true, ..open(m) }.due()));
    }

    /// Nothing starts a look while it is off, in a source tree, with a download or a look under way,
    /// a newer version known, or the game running; and it is due again as soon as that is over.
    #[test]
    fn nothing_looks_while_something_is_in_the_way() {
        let due = || Recheck { focus_gained: true, ..open(4 * 60) };
        assert!(due().due());
        assert!(!Recheck { on: false, ..due() }.due(), "the check is off");
        assert!(!Recheck { packaged: false, ..due() }.due(), "a source tree");
        assert!(!Recheck { busy: true, ..due() }.due(), "a task or a look under way");
        assert!(!Recheck { known: true, ..due() }.due(), "a newer version known");
        assert!(!Recheck { game_running: true, ..due() }.due(), "the game runs");
        assert!(Recheck { game_running: false, busy: false, ..due() }.due());
    }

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
