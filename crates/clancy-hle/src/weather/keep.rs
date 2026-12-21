//! The title's saves copied once before the weather fix does anything.
//!
//! The fix sets the season of the story's chapter, the title writes it into
//! the saves it makes from then on, and turning the fix off does not take it
//! back. So the saves of before it (`saves` and `storage` of the title's
//! data folder) are copied into `backups\before-weather-fix-<stamp>`, next
//! to the data folder, and that is recorded in the title's
//! `launcher_weather.ini` as `saves_kept` (the copy's path, or `none` where
//! there were no saves). The launcher does the same before it starts the
//! title and keeps the same record: whoever is first copies, and where the
//! launcher puts other saves in the folder it empties the record, so that
//! those are copied too.
//!
//! All or nothing: the copy is made under another name and takes its own
//! once every file is in it. It is made holding the save module's lock
//! (`modules::xgamesave::hold_saves`): no version half written is in it, and
//! no file of it is open while a save is committed. The versions being
//! made or taken away (`v<N>.new`, `*.gone`) are left out.
//!
//! The record is shared with the launcher, so it is changed only under a
//! lock of both ([`with_record_locked`]): `launcher_weather.ini.lock` beside
//! it, opened with no sharing (tried again every 50 ms for 10 s); under it
//! the record is read again, only its own line changed, written to
//! `launcher_weather.ini.new` and renamed over the record. A `saves_kept`
//! someone wrote meanwhile is kept, and the copy just made is taken away.
//! Without a copy, or with one that cannot be recorded, the fix stays off
//! for the run, with a warning, and the next run tries again. It runs on a
//! thread of its own, which nothing waits for: until it is done the fix does
//! nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, SystemTime};

const RECORD: &str = "launcher_weather.ini";
const SAVES_KEPT: &str = "saves_kept";
const NONE: &str = "none";
/// What of the title's data folder is its saves.
const PARTS: [&str; 2] = ["saves", "storage"];
/// Copies tried while the title writes its saves, and the wait between two.
const TRIES: usize = 5;
const BETWEEN: Duration = Duration::from_secs(3);
/// The deepest folder followed: a link back into the saves ends here.
const DEEPEST: usize = 24;
/// The lock of the record, and how long it is waited for.
const LOCK: &str = "launcher_weather.ini.lock";
const LOCK_TRIES: usize = 200;
const LOCK_WAIT: Duration = Duration::from_millis(50);

static STANDS: AtomicU8 = AtomicU8::new(NOT_BEGUN);
const NOT_BEGUN: u8 = 0;
const COPYING: u8 = 1;
const KEPT: u8 = 2;
const FAILED: u8 = 3;

/// Whether the saves are kept, so that the fix may act. The first call
/// starts what is needed for it on a thread, and none waits.
pub(super) fn begin() -> bool {
    match STANDS.load(Ordering::Acquire) {
        KEPT => return true,
        NOT_BEGUN => {}
        _ => return false,
    }
    if STANDS.compare_exchange(NOT_BEGUN, COPYING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        let run = || STANDS.store(if run() { KEPT } else { FAILED }, Ordering::Release);
        if let Err(e) = std::thread::Builder::new().name("clancy-weather-saves".into()).spawn(run) {
            tracing::warn!("weather fix: off for this run: no thread to copy the saves first: {e}");
            STANDS.store(FAILED, Ordering::Release);
        }
    }
    false
}

/// What the menu says while the fix is on and does nothing yet.
pub(super) fn status() -> Option<&'static str> {
    match STANDS.load(Ordering::Acquire) {
        NOT_BEGUN | COPYING => Some("copying the saves first"),
        FAILED => Some("off for this run: the saves could not be copied first (see the log)"),
        _ => None,
    }
}

fn run() -> bool {
    let storage = crate::runtime::title().storage;
    let kept = match storage.parent().filter(|d| d.is_absolute()) {
        Some(data) => keep(data, &stamp(), BETWEEN),
        None => Err("the title's data folder is not known".to_owned()),
    };
    match kept {
        Ok(Kept::Before) => {
            tracing::debug!("weather fix: the saves of before it were copied by an earlier run or the launcher");
            true
        }
        Ok(Kept::NoSaves) => {
            tracing::info!("weather fix: no saves yet, none to copy first");
            true
        }
        Ok(Kept::Now(to)) => {
            tracing::info!(
                "weather fix: the saves of before it copied to {}: the saves made from here on keep the season it sets",
                to.display()
            );
            true
        }
        Err(why) => {
            tracing::warn!("weather fix: off for this run: the saves could not be copied first: {why}");
            false
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kept {
    /// An earlier run or the launcher did it.
    Before,
    NoSaves,
    /// Copied now, to this folder.
    Now(PathBuf),
}

/// The saves of the title's data folder `data` copied, unless its record
/// says they are, and recorded.
fn keep(data: &Path, stamp: &str, between: Duration) -> Result<Kept, String> {
    if recorded(&read_record(data)?).is_some() {
        return Ok(Kept::Before);
    }
    // Recorded under the lock: false where someone else recorded first.
    let write = |kept: &str| {
        with_record_locked(data, |text| {
            if recorded(text).is_some() {
                return Ok(None);
            }
            Ok(Some(with_record(text, kept)))
        })
    };
    let wrote = |kept: &str, to: Option<&Path>| {
        let written = write(kept);
        if !matches!(written, Ok(true))
            && let Some(to) = to
        {
            // Someone else recorded first (a second copy), or not recorded
            // (one would be made at each start).
            let _ = std::fs::remove_dir_all(to);
        }
        written
    };
    let backups = {
        // Next to the folder that holds the titles' data folders.
        let all = data.parent().ok_or("the title's data folder has none above it")?;
        all.parent().unwrap_or(all).join("backups")
    };
    let mut last = String::new();
    for attempt in 0..TRIES {
        if attempt > 0 {
            std::thread::sleep(between);
        }
        let made = {
            let _saves = crate::modules::xgamesave::hold_saves();
            let found = files(data)?;
            if !found.iter().any(|f| f.path.starts_with(PARTS[0])) {
                drop(_saves);
                return match wrote(NONE, None)? {
                    true => Ok(Kept::NoSaves),
                    false => Ok(Kept::Before),
                };
            }
            copy(data, &found, &backups, stamp)
        };
        match made {
            Ok(to) => {
                return match wrote(&to.display().to_string(), Some(&to))? {
                    true => Ok(Kept::Now(to)),
                    false => Ok(Kept::Before),
                };
            }
            Err(Failure::Changed) => last = "the saves kept changing".into(),
            Err(Failure::Error(e)) => last = e,
        }
    }
    Err(last)
}

fn read_record(data: &Path) -> Result<String, String> {
    let record = data.join(RECORD);
    match std::fs::read_to_string(&record) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", record.display())),
    }
}

/// The record changed under the lock it shares with the launcher: read
/// again, `change` given its text, and what it answers written beside and
/// renamed over (`None`: nothing). Whether it was written.
fn with_record_locked(data: &Path, change: impl FnOnce(&str) -> Result<Option<String>, String>) -> Result<bool, String> {
    use std::os::windows::fs::OpenOptionsExt;
    let lock = data.join(LOCK);
    let mut held = None;
    for _ in 0..LOCK_TRIES {
        match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(&lock) {
            Ok(file) => {
                held = Some(file);
                break;
            }
            // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_ACCESS_DENIED: held by the other one.
            Err(e) if matches!(e.raw_os_error(), Some(32 | 33 | 5)) => std::thread::sleep(LOCK_WAIT),
            Err(e) => return Err(format!("{}: {e}", lock.display())),
        }
    }
    let Some(_held) = held else {
        return Err(format!("{}: held by another program for 10 s", lock.display()));
    };
    let Some(text) = change(&read_record(data)?)? else { return Ok(false) };
    let (record, new) = (data.join(RECORD), data.join(format!("{RECORD}.new")));
    std::fs::write(&new, text)
        .and_then(|()| std::fs::rename(&new, &record))
        .map_err(|e| format!("{}: {e}", record.display()))?;
    Ok(true)
}

/// The value of [`SAVES_KEPT`] in the record's text: the last line of it,
/// none where it is empty.
fn recorded(text: &str) -> Option<&str> {
    let value = text.lines().rev().find_map(|l| kept_line(l).then(|| l.split_once('=').map_or("", |(_, v)| v.trim())))?;
    (!value.is_empty()).then_some(value)
}

fn kept_line(line: &str) -> bool {
    let line = line.trim_start_matches('\u{feff}').trim_start();
    line.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(SAVES_KEPT))
}

/// The record's text with [`SAVES_KEPT`] put to `kept`, its other lines as
/// they are.
fn with_record(text: &str, kept: &str) -> String {
    let mut out = String::new();
    for line in text.lines().filter(|l| !kept_line(l)) {
        out.push_str(line);
        out.push_str("\r\n");
    }
    out + SAVES_KEPT + " = " + kept + "\r\n"
}

/// A file of the saves: its path in the data folder, its size and its time.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct File {
    path: PathBuf,
    size: u64,
    time: Option<SystemTime>,
}

/// Whether a file or folder of the saves is a version being made
/// (`v<N>.new`) or taken away (`*.gone`).
fn passing(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".gone")
        || name.strip_suffix(".new").and_then(|v| v.strip_prefix('v')).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Every file of the saves, sorted, links and junctions followed.
fn files(data: &Path) -> Result<Vec<File>, String> {
    fn walk(data: &Path, at: &Path, depth: usize, out: &mut Vec<File>) -> Result<(), String> {
        let error = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        let dir = data.join(at);
        if depth > DEEPEST {
            return Err(format!("{}: folders too deep (a link into itself?)", dir.display()));
        }
        for entry in std::fs::read_dir(&dir).map_err(|e| error(&dir, e))? {
            let name = entry.map_err(|e| error(&dir, e))?.file_name();
            // A version being made or taken away is no save (the save module's own names).
            if passing(&name.to_string_lossy()) {
                continue;
            }
            let (path, full) = (at.join(&name), dir.join(&name));
            // (Of what a link leads to, not of the link.)
            let meta = std::fs::metadata(&full).map_err(|e| error(&full, e))?;
            if meta.is_dir() {
                walk(data, &path, depth + 1, out)?;
            } else {
                out.push(File { path, size: meta.len(), time: meta.modified().ok() });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for part in PARTS {
        match std::fs::metadata(data.join(part)) {
            Ok(meta) if meta.is_dir() => walk(data, Path::new(part), 0, &mut out)?,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", data.join(part).display())),
        }
    }
    out.sort();
    Ok(out)
}

enum Failure {
    /// The saves are not what they were when the copy began.
    Changed,
    Error(String),
}

/// `found`, the files of the saves in `data`, copied into a new folder of
/// `backups`; nothing is left of it where one fails.
fn copy(data: &Path, found: &[File], backups: &Path, stamp: &str) -> Result<PathBuf, Failure> {
    let name = format!("before-weather-fix-{stamp}");
    let to = (1..100)
        .map(|n| backups.join(if n == 1 { name.clone() } else { format!("{name}-{n}") }))
        .find(|p| !p.exists())
        .ok_or_else(|| Failure::Error(format!("{}: too many copies of one time", backups.display())))?;
    let mut part = to.clone().into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    let made = copy_into(data, found, &part)
        .and_then(|()| std::fs::rename(&part, &to).map_err(|e| Failure::Error(format!("{}: {e}", to.display()))));
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&part);
        return Err(e);
    }
    Ok(to)
}

fn copy_into(data: &Path, found: &[File], part: &Path) -> Result<(), Failure> {
    let error = |p: &Path, e: std::io::Error| Failure::Error(format!("{}: {e}", p.display()));
    if part.exists() {
        // One cut short, of this very second.
        std::fs::remove_dir_all(part).map_err(|e| error(part, e))?;
    }
    for file in found {
        let (from, to) = (data.join(&file.path), part.join(&file.path));
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| error(dir, e))?;
        }
        match std::fs::copy(&from, &to) {
            Ok(size) if size == file.size => {}
            Ok(_) => return Err(Failure::Changed),
            // The title takes a save's older version away once a newer is there.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !from.exists() => return Err(Failure::Changed),
            Err(e) => return Err(error(&from, e)),
        }
    }
    match files(data) {
        Ok(now) if now == found => Ok(()),
        _ => Err(Failure::Changed),
    }
}

/// The local time as the launcher names its copies: `yyyymmdd-hhmmss`.
fn stamp() -> String {
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: writes the struct given.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layer's folder of the test's own, with the title's data folder.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("clancy-weather-keep-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(home.join("data").join("7952987A")).unwrap();
            Home(home)
        }

        fn data(&self) -> PathBuf {
            self.0.join("data").join("7952987A")
        }

        fn put(&self, path: &str, text: &str) {
            let at = self.data().join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }

        fn with_saves(name: &str) -> Self {
            let home = Self::new(name);
            home.put(r"saves\u\SARC0001\v3\0", "winter");
            home.put(r"saves\u\SARC0001\v3\manifest", "m");
            home.put(r"storage\notes.bin", "s");
            home
        }

        fn backups(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(self.0.join("backups"))
                .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            names.sort();
            names
        }

        fn record(&self) -> String {
            std::fs::read_to_string(self.data().join(RECORD)).unwrap_or_default()
        }

        fn keep(&self, stamp: &str) -> Result<Kept, String> {
            keep(&self.data(), stamp, Duration::ZERO)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn saves_the_launcher_copied_are_not_copied_again() {
        let home = Home::with_saves("launcher");
        home.put(RECORD, "turned_on = 1\r\nsaves_kept = C:\\Clancy\\backups\\before-weather-fix-1\r\n");
        let before = home.record();
        assert_eq!(home.keep("2"), Ok(Kept::Before));
        assert!(home.backups().is_empty());
        assert_eq!(home.record(), before);
        // Emptied by the launcher (other saves put there): copied.
        home.put(RECORD, "turned_on = 1\r\nsaves_kept = \r\n");
        assert!(matches!(home.keep("3"), Ok(Kept::Now(_))));
        assert_eq!(home.backups(), ["before-weather-fix-3"]);
        assert!(home.record().starts_with("turned_on = 1\r\nsaves_kept = ") && home.record().lines().count() == 2);
    }

    #[test]
    fn saves_with_no_copy_are_copied_whole_once_and_recorded() {
        let home = Home::with_saves("copy");
        home.put("settings.ini", "weather_fix = default");
        let to = home.0.join("backups").join("before-weather-fix-1");
        assert_eq!(home.keep("1"), Ok(Kept::Now(to.clone())));
        for (path, text) in
            [(r"saves\u\SARC0001\v3\0", "winter"), (r"saves\u\SARC0001\v3\manifest", "m"), (r"storage\notes.bin", "s")]
        {
            assert_eq!(std::fs::read_to_string(to.join(path)).unwrap(), text, "{path}");
        }
        assert!(!to.join("settings.ini").exists());
        assert_eq!(home.backups(), ["before-weather-fix-1"], "nothing half made is left");
        assert_eq!(recorded(&home.record()), Some(to.to_str().unwrap()));
        // The next run, with saves of after it: left as they are.
        home.put(r"saves\u\SARC0001\v4\0", "spring");
        assert_eq!(home.keep("2"), Ok(Kept::Before));
        assert_eq!(home.backups(), ["before-weather-fix-1"]);
    }

    #[test]
    fn a_copy_that_fails_leaves_nothing_and_no_record() {
        // Where the copies go is a file: no folder can be made there.
        let home = Home::with_saves("fails");
        std::fs::write(home.0.join("backups"), "in the way").unwrap();
        assert!(home.keep("1").is_err());
        assert_eq!(home.record(), "");
        // Out of the way: the next run copies.
        std::fs::remove_file(home.0.join("backups")).unwrap();
        assert!(matches!(home.keep("2"), Ok(Kept::Now(_))));

        // A copy that cannot be recorded is taken away, or each run would make one.
        let home = Home::with_saves("unrecorded");
        std::fs::create_dir_all(home.data().join(format!("{RECORD}.new"))).unwrap();
        assert!(home.keep("1").is_err());
        assert!(home.backups().is_empty());
        assert_eq!(home.record(), "");
    }

    #[test]
    fn with_no_saves_nothing_is_copied_and_the_next_run_knows() {
        for (name, storage) in [("none", false), ("storage-only", true)] {
            let home = Home::new(name);
            std::fs::create_dir_all(home.data().join("saves").join("u")).unwrap();
            if storage {
                home.put(r"storage\notes.bin", "s");
            }
            assert_eq!(home.keep("1"), Ok(Kept::NoSaves));
            assert!(home.backups().is_empty());
            assert_eq!(recorded(&home.record()), Some(NONE));
            // The saves of a game begun with the fix are not "of before".
            home.put(r"saves\u\SARC0001\v1\0", "spring");
            assert_eq!(home.keep("2"), Ok(Kept::Before));
        }
    }

    #[test]
    fn saves_behind_a_junction_are_followed() {
        let home = Home::new("junction");
        let real = home.0.join("elsewhere");
        std::fs::create_dir_all(real.join("SARC0001")).unwrap();
        std::fs::write(real.join("SARC0001").join("0"), "winter").unwrap();
        let link = home.data().join("saves");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        let Ok(Kept::Now(to)) = home.keep("1") else { panic!("not copied") };
        assert_eq!(std::fs::read_to_string(to.join(r"saves\SARC0001\0")).unwrap(), "winter");
        // The copy is files of its own, no link to the saves.
        std::fs::write(real.join("SARC0001").join("0"), "spring").unwrap();
        assert_eq!(std::fs::read_to_string(to.join(r"saves\SARC0001\0")).unwrap(), "winter");
        // A junction into itself ends, with nothing kept.
        let home = Home::with_saves("loop");
        let inside = home.data().join("saves").join("loop");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&inside)
            .arg(home.data().join("saves"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(home.keep("1").is_err());
        assert!(home.backups().is_empty());
        std::fs::remove_dir(&inside).unwrap();
    }

    #[test]
    fn the_record_waits_for_the_launchers_lock_and_keeps_what_it_wrote() {
        use std::os::windows::fs::OpenOptionsExt;
        let home = Home::with_saves("lock");
        home.put(RECORD, "turned_on = 0\r\n");
        // The launcher holds the lock, and changes its own line meanwhile.
        let mut lock = std::fs::OpenOptions::new();
        lock.write(true).create(true).truncate(false).share_mode(0);
        let held = lock.open(home.data().join(LOCK)).unwrap();
        let data = home.data();
        let launcher = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            std::fs::write(data.join(RECORD), "turned_on = 1\r\n").unwrap();
            drop(held);
        });
        let Ok(Kept::Now(to)) = home.keep("1") else { panic!("not copied") };
        launcher.join().unwrap();
        let text = home.record();
        assert!(text.contains("turned_on = 1"), "{text}");
        assert_eq!(recorded(&text), Some(to.to_str().unwrap()));
        assert!(!home.data().join(format!("{RECORD}.new")).exists());
    }

    #[test]
    fn a_copy_recorded_by_the_launcher_meanwhile_is_kept_and_ours_taken_away() {
        let home = Home::with_saves("raced");
        let theirs = r"C:\Clancy\backups\before-weather-fix-0";
        let data = home.data();
        // As the launcher's write would land between our look and our record.
        let written = with_record_locked(&data, |text| Ok(Some(with_record(text, theirs)))).unwrap();
        assert!(written);
        assert_eq!(home.keep("1"), Ok(Kept::Before));
        assert!(home.backups().is_empty());
        let wrote = with_record_locked(&data, |text| Ok(recorded(text).is_none().then(|| with_record(text, "x"))));
        assert_eq!(wrote, Ok(false));
        assert_eq!(recorded(&home.record()), Some(theirs));
    }

    #[test]
    fn versions_being_made_or_taken_away_are_not_copied() {
        let home = Home::with_saves("staged");
        home.put(r"saves\u\SARC0001\v4.new\0", "half");
        home.put(r"saves\u\SARC0002.gone\v1\0", "old");
        home.put(r"saves\u\SARC0001\v3.gone", "old");
        let Ok(Kept::Now(to)) = home.keep("1") else { panic!("not copied") };
        assert!(to.join(r"saves\u\SARC0001\v3\0").exists());
        for gone in [r"saves\u\SARC0001\v4.new", r"saves\u\SARC0002.gone", r"saves\u\SARC0001\v3.gone"] {
            assert!(!to.join(gone).exists(), "{gone}");
        }
        assert!(passing("v12.new") && passing("x~1.gone") && !passing("v12") && !passing("vx.new") && !passing("notes.new"));
    }

    #[test]
    fn saves_that_change_while_they_are_copied_are_not_taken_for_a_copy() {
        let home = Home::with_saves("changes");
        let (data, backups) = (home.data(), home.0.join("backups"));
        let found = files(&data).unwrap();
        // A file of the list gone, one more, one of another size: each no copy.
        let gone = data.join(r"saves\u\SARC0001\v3\0");
        std::fs::remove_file(&gone).unwrap();
        assert!(matches!(copy(&data, &found, &backups, "1"), Err(Failure::Changed)));
        std::fs::write(&gone, "winter and more").unwrap();
        assert!(matches!(copy(&data, &found, &backups, "1"), Err(Failure::Changed)));
        let found = files(&data).unwrap();
        home.put(r"saves\u\SARC0001\v4\0", "new");
        assert!(matches!(copy(&data, &found, &backups, "1"), Err(Failure::Changed)));
        assert!(home.backups().is_empty());
        // Quiet again: a copy, and a second of the same second beside it.
        let found = files(&data).unwrap();
        assert!(copy(&data, &found, &backups, "1").is_ok() && copy(&data, &found, &backups, "1").is_ok());
        assert_eq!(home.backups(), ["before-weather-fix-1", "before-weather-fix-1-2"]);
    }
}
