//! The shaders prepared before the game ([`crate::play::prepare`], `CLANCY_PRELOAD=1`): when PLAY
//! prepares them first (after an update, a clean install or another driver), what the runtime says
//! of its progress (`<data>\logs\prepare-progress.txt`) and of what the cache lacks (`clancy.exe
//! preload-status`), how long is left, and how a preparation is stopped (`<data>\logs\prepare-stop`,
//! exit 79). `<data>` is the game's data folder (`CLANCY_DATA_DIR`, [`Layer::data`]), not the
//! launcher's `logs\` where `prepare.log` goes.
//!
//! The runtime's names (its files, its command, its fields, its exit codes) are each written once,
//! here, so that another name is one line to change.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::paths::Layer;

/// The file the preload rewrites (whole, at once) about every second, in `logs\`.
pub const PROGRESS_FILE: &str = "prepare-progress.txt";
/// The file that asks a running preload to keep what it made and leave, in `logs\`.
pub const STOP_FILE: &str = "prepare-stop";
/// The command that says what the cache lacks for this card, driver and shader key.
pub const STATUS_COMMAND: &str = "preload-status";
/// The variable that has the preload minimise the game's window once it makes pipelines (hiding it
/// is not safe: the game's swap chain is made in it), and its value.
pub const WINDOW_VAR: (&str, &str) = ("CLANCY_PRELOAD_WINDOW", "minimized");
/// Whether the window is asked to be minimised: not until that is seen to work in the game.
#[cfg_attr(test, allow(dead_code))]
pub const MINIMIZE: bool = false;
/// The preload's exit when it left on [`STOP_FILE`] (what it made kept): no failure.
pub const EXIT_STOPPED: i32 = 79;

/// The fields of [`PROGRESS_FILE`] and of [`STATUS_COMMAND`]'s answer: `<name>\t<value>` lines.
mod field {
    pub const MADE: &str = "made";
    pub const TOTAL: &str = "total";
    pub const PHASE: &str = "phase";
    pub const DONE: &str = "done";
    pub const STOPPED: &str = "stopped";
    pub const PENDING: &str = "pending";
    pub const REASON: &str = "reason";
    /// The phases before and after the count, when no time left is said.
    pub const LISTING: &str = "listing";
    pub const FLUSHING: &str = "flushing";
}

/// What the progress file says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The pipelines made so far, of `total`.
    pub made: u64,
    pub total: u64,
    /// `listing`, `compiling` or `flushing` (empty: not said).
    pub phase: String,
    pub done: bool,
    /// Its last line of a run that [`STOP_FILE`] ended.
    pub stopped: bool,
}

impl Progress {
    /// Whether its count means something: past `listing` (while it lists, `total` grows).
    pub fn counted(&self) -> bool {
        self.phase != field::LISTING && self.total > 0
    }

    /// Whether it is making the pipelines (counted, not writing the cache, not done nor stopped), with some
    /// left: when a time left means something.
    pub fn counting(&self) -> bool {
        self.counted() && !self.done && !self.stopped && self.phase != field::FLUSHING && self.made < self.total
    }
}

/// Why `preload-status` says what it says (its `reason`), as PLAY takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// `new-build` (every update: all of the list, most found on disk), `new-driver`, `new-card`,
    /// `partial`: a preparation makes what is missing.
    Missing,
    /// `no-list`, `ready`: nothing to make.
    Nothing,
    /// `no-adapter`, `wine`, or a word not known: it counts everything, it cannot tell.
    Unsure,
    /// Not said: `pending` alone decides.
    Unsaid,
}

impl Reason {
    fn of(word: &str) -> Reason {
        match word {
            "new-build" | "new-driver" | "new-card" | "partial" => Reason::Missing,
            "no-list" | "ready" => Reason::Nothing,
            _ => Reason::Unsure,
        }
    }
}

/// What `preload-status` says: the pipelines of the list the cache lacks, and why (its `total`,
/// `scope` and `without_shader` lines are not needed here).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub pending: u64,
    pub reason: Reason,
}

/// The `<name>\t<value>` lines of `text`, trimmed; any other line passed over.
fn fields(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.trim_start_matches('\u{feff}').lines().take(64).filter_map(|line| {
        let (name, value) = line.trim_end_matches('\r').split_once('\t')?;
        Some((name.trim(), value.trim()))
    })
}

/// The progress file's text; `None` where it has no total (empty, cut short, another file). A
/// line that is not a number where one is due is passed over; `made` is never past `total`.
pub fn parse_progress(text: &str) -> Option<Progress> {
    let mut p = Progress::default();
    let mut total = None;
    for (name, value) in fields(text) {
        match name {
            field::MADE => {
                if let Ok(n) = value.parse() {
                    p.made = n;
                }
            }
            field::TOTAL => {
                if let Ok(n) = value.parse::<u64>() {
                    total = Some(n);
                }
            }
            field::PHASE if !value.is_empty() && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => p.phase = value.to_owned(),
            field::DONE => match value {
                "1" => p.done = true,
                "0" => p.done = false,
                _ => {}
            },
            field::STOPPED => p.stopped = value == "1",
            _ => {}
        }
    }
    p.total = total?;
    p.made = p.made.min(p.total);
    Some(p)
}

/// `preload-status`'s answer; `None` without its `pending` line (an older `clancy.exe`, an error).
pub fn parse_status(text: &str) -> Option<Status> {
    let (mut pending, mut reason) = (None, Reason::Unsaid);
    for (name, value) in fields(text) {
        match name {
            field::PENDING => pending = value.parse().ok().or(pending),
            field::REASON if !value.is_empty() => reason = Reason::of(value),
            _ => {}
        }
    }
    Some(Status { pending: pending?, reason })
}

/// What `layer`'s `clancy.exe preload-status` says, in the helpers' environment `env` (the cache's
/// folders come with it); `None` where it failed (exit 1: a list it could not read), did not end in
/// time or said nothing readable. It reads the list and the cache (seconds): not for the window's thread.
pub fn status(layer: &Layer, env: &[(String, String)]) -> Option<Status> {
    let args = [STATUS_COMMAND.into(), "--data".into(), layer.data.clone().into_os_string()];
    match crate::controls::exec(layer, env, &args) {
        Ok((true, out, _)) => parse_status(&out),
        _ => None,
    }
}

/// The folder of the preload's progress and stop files: `logs` in the game's data folder.
pub fn logs_of(layer: &Layer) -> PathBuf {
    layer.data.join("logs")
}

/// Before a preparation: the files of an earlier one taken away (a stop file left there would end
/// this one at once, an old progress file would show its count).
pub fn clear(logs: &Path) {
    let _ = std::fs::remove_file(logs.join(STOP_FILE));
    let _ = std::fs::remove_file(logs.join(PROGRESS_FILE));
}

/// Asks the running preload to stop: it keeps what it made and leaves.
pub fn ask_stop(logs: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(logs)?;
    std::fs::write(logs.join(STOP_FILE), b"")
}

/// What the shaders were last prepared for (`prepared_for` in `launcher.ini`): the launcher's
/// version, the translator's shader key (`clancy.exe shader-key`) and the driver's version. A part
/// left empty was not known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prepared {
    pub version: String,
    pub key: String,
    pub driver: String,
}

/// What parts the kept text between them.
const SEP: char = '|';

impl Prepared {
    /// As `launcher.ini` keeps it: `version|key|driver`.
    pub fn text(&self) -> String {
        let part = |s: &str| s.trim().replace(SEP, "/");
        format!("{}{SEP}{}{SEP}{}", part(&self.version), part(&self.key), part(&self.driver))
    }

    /// The kept text read back (anything else: parts empty).
    pub fn parse(text: &str) -> Prepared {
        let mut parts = text.split(SEP).map(str::trim);
        let mut next = || parts.next().unwrap_or("").to_owned();
        Prepared { version: next(), key: next(), driver: next() }
    }

    /// Whether the shaders prepared for `self` (the kept one) are not those of `now`: the version is
    /// always compared (nothing kept: another), the key and the driver only where both are known.
    pub fn differs(&self, now: &Prepared) -> bool {
        let known = |a: &str, b: &str| !a.is_empty() && !b.is_empty() && a != b;
        self.version != now.version || known(&self.key, &now.key) || known(&self.driver, &now.driver)
    }
}

/// The preparations in a row, all from PLAY, that made nothing less to make, before PLAY stops doing
/// it by itself (Support's button still does).
const MOST_TRIES: u32 = 2;

/// What `launcher.ini` keeps of them (`prepare_tries`): how many, what was left to make at the start of
/// the last (`-`: not said) and what for ([`Prepared::text`]), as `count|pending|what`.
struct Tries {
    count: u32,
    pending: Option<u64>,
    what: String,
}

fn tries(text: &str) -> Option<Tries> {
    let mut parts = text.splitn(3, SEP);
    let count = parts.next()?.trim().parse().ok()?;
    let pending = parts.next()?.trim().parse().ok();
    Some(Tries { count, pending, what: parts.next()?.trim().to_owned() })
}

/// Whether there is less to make than before (not known: no).
fn fell(before: Option<u64>, now: Option<u64>) -> bool {
    matches!((before, now), (Some(b), Some(n)) if n < b)
}

/// `prepare_tries` after a preparation for `what` that began with `pending` to make and was not
/// skipped; `kept` as it was.
pub fn tried(kept: &str, what: &Prepared, pending: Option<u64>) -> String {
    let count = match tries(kept) {
        Some(t) if t.what == what.text() && !fell(t.pending, pending) => t.count.saturating_add(1),
        _ => 1,
    };
    format!("{count}{SEP}{}{SEP}{}", pending.map_or_else(|| "-".to_owned(), |p| p.to_string()), what.text())
}

/// Whether PLAY prepares no more by itself for `what`: [`MOST_TRIES`] in a row left as much to make.
pub fn stuck(kept: &str, what: &Prepared, pending: Option<u64>) -> bool {
    tries(kept).is_some_and(|t| t.count >= MOST_TRIES && t.what == what.text() && !fell(t.pending, pending))
}

/// What PLAY does about the shaders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// Nothing: the game starts.
    No,
    /// Nothing to make here (no list yet, or the cache has it all): kept as prepared, the game starts.
    Nothing,
    /// Prepared first.
    Yes,
}

/// What PLAY does: `auto` the switch (Support), `list` a list of pipelines left by earlier games,
/// `running` this folder's game open, `changed` the version, the key or the driver not those of the
/// last preparation ([`Prepared::differs`]), `status` what `preload-status` says (`None`: a
/// `clancy.exe` without it, or no answer, where `changed` alone decides). A status that cannot tell
/// (no card listed, Wine) prepares nothing by itself; the button still does.
pub fn due(auto: bool, list: bool, running: bool, changed: bool, status: Option<Status>) -> Due {
    if !auto || running || !changed {
        return Due::No;
    }
    if !list {
        return Due::Nothing;
    }
    match status {
        None => Due::Yes,
        Some(s) if s.pending == 0 || s.reason == Reason::Nothing => Due::Nothing,
        Some(s) if matches!(s.reason, Reason::Missing | Reason::Unsaid) => Due::Yes,
        Some(_) => Due::No,
    }
}

/// How far back the speed is taken from.
const WINDOW: Duration = Duration::from_secs(25);
/// The least time of counts before a time left is said.
const MIN_SPAN: Duration = Duration::from_secs(5);

/// The counts of the last [`WINDOW`], each with its time since the preparation began: the speed,
/// and so the time left.
#[derive(Clone, Debug, Default)]
pub struct Rate {
    samples: VecDeque<(Duration, u64)>,
}

impl Rate {
    /// `made` at `at`. A count that went back (another run's file) starts the counts again.
    pub fn note(&mut self, at: Duration, made: u64) {
        if self.samples.back().is_some_and(|&(t, m)| made < m || at < t) {
            self.samples.clear();
        }
        self.samples.push_back((at, made));
        // One count kept from before the window, so that the speed spans all of it.
        while self.samples.len() > 2 && self.samples.get(1).is_some_and(|&(t, _)| t + WINDOW <= at) {
            self.samples.pop_front();
        }
    }

    /// The time left to make `total` at the speed of the last [`WINDOW`]; `None` before
    /// [`MIN_SPAN`] of counts, with nothing made over them, or with nothing left.
    pub fn left(&self, total: u64) -> Option<Duration> {
        let (&(t0, m0), &(t1, m1)) = (self.samples.front()?, self.samples.back()?);
        let span = t1.checked_sub(t0)?;
        if span < MIN_SPAN || m1 <= m0 || m1 >= total {
            return None;
        }
        let per_second = (m1 - m0) as f64 / span.as_secs_f64();
        let seconds = ((total - m1) as f64 / per_second).min(7.0 * 86_400.0);
        Duration::try_from_secs_f64(seconds).ok()
    }
}

/// A time left in whole minutes, rounded up (at least one): what "≈ N min" says.
pub fn minutes(left: Duration) -> u64 {
    left.as_secs().div_ceil(60).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two preparations in a row that leave as much to make stop PLAY's own; less to make, another
    /// version, key or driver begins the count again.
    #[test]
    fn a_preparation_that_makes_nothing_is_not_repeated_for_ever() {
        let what = Prepared { version: "2.0.0".into(), key: "manifest k.1".into(), driver: "32.0 RX".into() };
        let next = Prepared { version: "2.0.1".into(), ..what.clone() };
        let one = tried("", &what, Some(300));
        assert!(!stuck("", &what, Some(300)) && !stuck(&one, &what, Some(300)));
        let two = tried(&one, &what, Some(300));
        assert!(stuck(&two, &what, Some(300)) && stuck(&two, &what, Some(400)));
        assert!(!stuck(&two, &what, Some(299)), "less to make: worth another");
        assert!(!stuck(&two, &next, Some(300)), "another version");
        let less = tried(&one, &what, Some(120));
        assert!(!stuck(&less, &what, Some(120)), "it fell: counted from one again");
        // A clancy.exe that does not say what is left.
        let two = tried(&tried("", &what, None), &what, None);
        assert!(stuck(&two, &what, None));
        assert!(!stuck("x", &what, None) && !stuck("2|5", &what, Some(5)));
    }

    fn now(version: &str, key: &str, driver: &str) -> Prepared {
        Prepared { version: version.into(), key: key.into(), driver: driver.into() }
    }

    #[test]
    fn the_progress_file_is_read_and_bad_lines_passed_over() {
        let p = parse_progress("made\t1234\r\ntotal\t5678\r\nphase\tcompiling\r\ndone\t0\r\nfailed\t3\r\nstopped\t0\r\n").expect("read");
        assert_eq!(p, Progress { made: 1234, total: 5678, phase: "compiling".into(), done: false, stopped: false });
        // The last line of a stopped run.
        assert!(parse_progress("made\t40\ntotal\t90\nphase\tflushing\ndone\t1\nfailed\t0\nstopped\t1\n").is_some_and(|p| p.done && p.stopped));
        // Lines that are not the runtime's, numbers that are not, a name without a value.
        let text = "\u{feff}D3D12 runtime: hello\nmade\tabc\nmade\t10\ntotal\t-5\ntotal\t40\nphase\tCompiling!\ndone\tyes\nmade\ntotal 99\n";
        assert_eq!(parse_progress(text), Some(Progress { made: 10, total: 40, ..Progress::default() }));
        assert!(parse_progress("made\t40\ntotal\t40\nphase\tflushing\ndone\t1\n").is_some_and(|p| p.done && p.phase == "flushing"));
        // Never past its total; no total: nothing to show.
        assert_eq!(parse_progress("made\t90\ntotal\t40\n").map(|p| p.made), Some(40));
        for bad in ["", "made\t3\n", "garbage", "total\tmany\n", "total\n"] {
            assert_eq!(parse_progress(bad), None, "{bad:?}");
        }
        // While it lists: a total of none yet, and one that grows is no count.
        assert_eq!(parse_progress("phase\tlisting\ntotal\t0\n").map(|p| (p.made, p.total)), Some((0, 0)));
        assert!(parse_progress("made\t3\ntotal\t9000\nphase\tlisting\n").is_some_and(|p| !p.counted()));
        assert!(parse_progress("made\t3\ntotal\t9000\nphase\tcompiling\n").is_some_and(|p| p.counted()));
        // A time left only while it counts.
        let at = |text: &str| parse_progress(text).is_some_and(|p| p.counting());
        assert!(at("made\t5\ntotal\t9\nphase\tcompiling\ndone\t0\n") && at("made\t5\ntotal\t9\n"));
        assert!(!at("made\t5\ntotal\t9\nphase\tlisting\n") && !at("made\t9\ntotal\t9\nphase\tflushing\n"));
        assert!(!at("made\t5\ntotal\t9\ndone\t1\n") && !at("made\t9\ntotal\t9\n"));
    }

    #[test]
    fn preload_status_is_read_and_without_pending_is_no_answer() {
        let s = |pending, reason| Some(Status { pending, reason });
        // As the runtime prints it.
        let text = "total\t85012\npending\t85012\nreason\tnew-build\nscope\tblobs-windows-v1-card-driver-plain\nwithout_shader\t0\n";
        assert_eq!(parse_status(text), s(85012, Reason::Missing));
        for (word, reason) in [("new-driver", Reason::Missing), ("new-card", Reason::Missing), ("partial", Reason::Missing), ("ready", Reason::Nothing), ("no-list", Reason::Nothing), ("no-adapter", Reason::Unsure), ("wine", Reason::Unsure), ("later-word", Reason::Unsure)] {
            assert_eq!(parse_status(&format!("pending\t5\nreason\t{word}\n")), s(5, reason), "{word}");
        }
        assert_eq!(parse_status("total\t5678\npending\t1200\n"), s(1200, Reason::Unsaid));
        assert_eq!(parse_status("D3D12 runtime: x\r\npending\t0\r\ntotal\t10\r\nreason\t\r\n"), s(0, Reason::Unsaid));
        assert_eq!(parse_status("pending\tlots\npending\t7\n"), s(7, Reason::Unsaid));
        for bad in ["", "total\t5\n", "error: unrecognized subcommand 'preload-status'\n", "pending\t-1\n", "pending 3\n"] {
            assert_eq!(parse_status(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn what_was_prepared_is_kept_and_compared_part_by_part() {
        let a = now("2.0.0", "manifest 0123abcd.3", "32.0.15.6094");
        assert_eq!(Prepared::parse(&a.text()), a);
        assert_eq!(a.text(), "2.0.0|manifest 0123abcd.3|32.0.15.6094");
        assert_eq!(Prepared::parse(""), Prepared::default());
        assert_eq!(now("1", "a|b", "").text(), "1|a/b|");
        // Nothing kept (a clean install): another.
        assert!(Prepared::default().differs(&a));
        // Nothing changed.
        assert!(!a.differs(&a.clone()));
        // An update: another version (and key).
        assert!(a.differs(&now("2.0.1", "manifest 0123abcd.4", "32.0.15.6094")));
        // Another driver, the same Clancy.
        assert!(a.differs(&now("2.0.0", "manifest 0123abcd.3", "32.0.15.7000")));
        // A part not known now (the driver not read yet, a clancy.exe without a key) or then: not compared.
        assert!(!a.differs(&now("2.0.0", "", "")));
        assert!(!now("2.0.0", "", "").differs(&a));
    }

    #[test]
    fn play_prepares_after_an_update_or_another_driver_and_only_then() {
        use Due::*;
        let s = |pending, reason| Some(Status { pending, reason });
        // An update (new-build, all of the list) or another driver, with a list: prepared.
        assert_eq!(due(true, true, false, true, None), Yes);
        assert_eq!(due(true, true, false, true, s(85012, Reason::Missing)), Yes);
        assert_eq!(due(true, true, false, true, s(1200, Reason::Unsaid)), Yes);
        // pending = 0, or ready: nothing left; kept as prepared.
        assert_eq!(due(true, true, false, true, s(0, Reason::Missing)), Nothing);
        assert_eq!(due(true, true, false, true, s(0, Reason::Unsaid)), Nothing);
        assert_eq!(due(true, true, false, true, s(3, Reason::Nothing)), Nothing);
        // No card listed, Wine: it cannot tell; not by itself.
        assert_eq!(due(true, true, false, true, s(85012, Reason::Unsure)), No);
        // Nothing changed: nothing, whatever is pending.
        assert_eq!(due(true, true, false, false, None), No);
        assert_eq!(due(true, true, false, false, s(50, Reason::Missing)), No);
        // No list yet (a first game): nothing to make; kept, the games from here make it for this version.
        assert_eq!(due(true, false, false, true, None), Nothing);
        // The switch off.
        assert_eq!(due(false, true, false, true, s(1200, Reason::Missing)), No);
        // Never with the game open.
        assert_eq!(due(true, true, true, true, s(1200, Reason::Missing)), No);
        assert_eq!(due(true, true, true, true, None), No);
    }

    #[test]
    fn the_time_left_follows_the_speed_of_the_last_seconds() {
        let s = Duration::from_secs;
        let mut r = Rate::default();
        assert_eq!(r.left(1000), None);
        r.note(s(0), 0);
        r.note(s(2), 20);
        // Too soon to say.
        assert_eq!(r.left(1000), None);
        r.note(s(10), 100);
        // 10 a second, 900 left.
        assert_eq!(r.left(1000), Some(s(90)));
        assert_eq!(minutes(s(90)), 2);
        // Slower now: only the last 25 seconds or so count.
        for t in 11..=60u64 {
            r.note(s(t), 100 + (t - 10) * 2);
        }
        let left = r.left(1000).expect("a time");
        assert_eq!(left, s(400), "800 left at 2 a second");
        // Nothing made over the window, or all of it made: none said.
        let mut still = Rate::default();
        still.note(s(0), 50);
        still.note(s(30), 50);
        assert_eq!(still.left(100), None);
        assert_eq!(r.left(200), None);
        // A count that went back starts again.
        r.note(s(61), 3);
        assert_eq!(r.left(1000), None);
        // Under a minute is one; a huge one does not overflow.
        assert_eq!(minutes(s(5)), 1);
        assert_eq!(minutes(s(0)), 1);
        let mut slow = Rate::default();
        slow.note(s(0), 0);
        slow.note(s(10), 1);
        assert!(slow.left(u64::MAX).is_some());
    }

    #[test]
    fn a_stop_is_a_file_and_a_new_preparation_clears_the_old_ones() {
        let logs = std::env::temp_dir().join(format!("clancy-launcher-preload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&logs);
        ask_stop(&logs).unwrap();
        assert_eq!(std::fs::read(logs.join(STOP_FILE)).unwrap(), b"", "empty");
        std::fs::write(logs.join(PROGRESS_FILE), "made\t1\ntotal\t2\n").unwrap();
        assert!(logs.join(STOP_FILE).is_file());
        clear(&logs);
        assert!(!logs.join(STOP_FILE).exists() && !logs.join(PROGRESS_FILE).exists());
        let _ = std::fs::remove_dir_all(&logs);
    }
}
