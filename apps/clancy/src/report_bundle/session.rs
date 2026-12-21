//! What the run that crashed left besides its crash log: whether a
//! `play.log` and a crash dump are of that run, the summary lines its log
//! starts with (build, Windows, processor, memory, card), what it said of
//! the display, and its last warnings and errors.

/// How long before a log's first line a crash may be and still be of its
/// run, and how long after its last line (the crash's own lines may be the
/// last ones, or none may follow it).
const BEFORE_S: i64 = 60;
const AFTER_S: i64 = 300;
/// How far apart a dump's time may be from its crash's, when the dump does
/// not name its process.
const DUMP_APART_S: i64 = 120;

/// Unix seconds of a civil date and time (UTC).
fn unix_of(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    // Days from 1970-01-01 (the proleptic Gregorian calendar).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)
}

/// A Unix time as a date and time (UTC), `2026-12-15 23:10:23 UTC`.
pub(crate) fn utc(unix: i64) -> String {
    let (days, secs) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // The civil date of a day count from 1970-01-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// The time a log line starts with (`2026-12-15T23:10:23.078995Z`), in Unix
/// seconds; colour escapes before it are skipped.
pub(crate) fn line_time(line: &str) -> Option<i64> {
    let line = strip_escapes(line);
    let b = line.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| line.get(r)?.parse::<u32>().ok();
    let (year, month, day) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hour, minute, second) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(unix_of(i64::from(year), month, day, hour, minute, second))
}

/// `line` without its colour escapes (`ESC [ ... letter`).
pub(crate) fn strip_escapes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The first and last times a log's text says (its head and its tail are
/// enough: `head` its first bytes, `tail` its last).
pub(crate) fn log_span(head: &str, tail: &str) -> (Option<i64>, Option<i64>) {
    (head.lines().find_map(line_time), tail.lines().rev().find_map(line_time))
}

/// Whether a crash at `when` is of the run whose log spans `start` to
/// `end` (`None`: not known, which does not rule it out).
pub(crate) fn of_run(when: i64, start: Option<i64>, end: Option<i64>) -> bool {
    start.is_none_or(|s| when >= s - BEFORE_S) && end.is_none_or(|e| when <= e + AFTER_S)
}

/// The summary lines a run's log starts with (`clancy`, `os`, `cpu`,
/// `memory`, `gpu`, `build`, `console`, `resolution`), each by its key, the
/// first of each.
pub(crate) fn header_facts(text: &str) -> Vec<(&'static str, String)> {
    const KEYS: [&str; 8] = ["clancy", "os", "cpu", "memory", "gpu", "build", "console", "resolution"];
    let mut found: Vec<(&'static str, String)> = Vec::new();
    for line in text.lines().take(4000) {
        let line = line.trim_end();
        let Some(key) = KEYS.iter().find(|k| line.strip_prefix(**k).is_some_and(|rest| rest.starts_with("  "))) else {
            continue;
        };
        if !found.iter().any(|(k, _)| k == key) {
            found.push((key, line[key.len()..].trim().to_owned()));
        }
    }
    found
}

/// What a run's `play.log` said of the display: the monitor it was shown
/// on, the display mode, and HDR (asked, the display's peak, on or not).
pub(crate) fn display_facts(text: &str) -> Vec<String> {
    let mut facts: Vec<String> = Vec::new();
    let field = |line: &str, name: &str| {
        let at = line.find(&format!(" {name}="))? + name.len() + 2;
        let rest = &line[at..];
        Some(match rest.strip_prefix('"') {
            Some(q) => q.split('"').next()?.to_owned(),
            None => rest.split_whitespace().next()?.to_owned(),
        })
    };
    let mut push = |fact: String| {
        if !facts.contains(&fact) {
            facts.push(fact);
        }
    };
    for line in text.lines() {
        if !(line.contains("monitor:") || line.contains("display mode:") || line.contains("HDR")) {
            continue;
        }
        let line = strip_escapes(line);
        if line.contains("monitor: the game is shown on it") {
            push(format!("monitor {}", field(&line, "device").unwrap_or_default()));
        } else if line.contains("display mode:") {
            if let Some(mode) = field(&line, "mode") {
                push(format!("display mode {mode}"));
            }
        } else if line.contains("HDR display output queried via DXGI") {
            let nits = field(&line, "max_nits").unwrap_or_else(|| "?".into());
            push(format!("HDR asked; the display's peak {nits} nits"));
        } else if line.contains("swap chain: HDR10") && line.contains("active") {
            push("HDR on (HDR10 swap chain)".into());
        } else if line.contains("Windows display is not in HDR mode") {
            push("HDR asked but Windows' display is not in HDR: SDR".into());
        }
    }
    facts
}

/// The level of a log line (`WARN`, `ERROR`), after its time.
fn level(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace();
    let first = words.next()?;
    line_time(first)?;
    words.next().filter(|l| matches!(*l, "WARN" | "ERROR"))
}

/// The last `most` warnings, errors and crash lines (`clancy: ...`) of a
/// log's `tail`, oldest first, each as `HH:MM:SS LEVEL message` and cut to
/// `width` characters; a line said again and again is given once, with
/// how many times.
pub(crate) fn last_problems(tail: &str, most: usize, width: usize) -> Vec<String> {
    let mut picked: Vec<(String, usize)> = Vec::new();
    for raw in tail.lines() {
        let line = strip_escapes(raw);
        let line = line.trim_end();
        let short = if let Some(level) = level(line) {
            let mut parts = line.splitn(3, char::is_whitespace).filter(|p| !p.is_empty());
            let time = parts.next().unwrap_or("");
            let clock = time.get(11..19).unwrap_or(time);
            let rest = line[line.find(level).map_or(0, |a| a + level.len())..].trim_start();
            format!("{clock} {level} {rest}")
        } else if line.starts_with("clancy:") {
            line.to_owned()
        } else {
            continue;
        };
        let short = super::crashlog::cut(&short, width);
        // The same message (after the time) as the last one: counted.
        let message = |s: &str| s.split_once(' ').map_or(s.to_owned(), |(_, m)| m.to_owned());
        match picked.last_mut() {
            Some((last, n)) if message(last) == message(&short) => {
                *last = short;
                *n += 1;
            }
            _ => picked.push((short, 1)),
        }
    }
    let skip = picked.len().saturating_sub(most);
    picked
        .into_iter()
        .skip(skip)
        .map(|(line, n)| if n > 1 { format!("{line} (x{n})") } else { line })
        .collect()
}

/// What a crash dump says of itself: when it was written, the process, the
/// exception it was written for, and its threads and modules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DumpFacts {
    pub time: i64,
    pub pid: Option<u32>,
    pub code: Option<u32>,
    pub threads: Option<u32>,
    pub modules: Option<u32>,
}

/// [`DumpFacts`] of a minidump's bytes; `None` if they are not one.
pub(crate) fn dump_facts(bytes: &[u8]) -> Option<DumpFacts> {
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if bytes.get(..4)? != b"MDMP" {
        return None;
    }
    let streams = u32_at(8)? as usize;
    let directory = u32_at(12)? as usize;
    let mut facts = DumpFacts { time: i64::from(u32_at(20)?), ..DumpFacts::default() };
    for i in 0..streams.min(256) {
        let at = directory + i * 12;
        let (kind, size, rva) = (u32_at(at)?, u32_at(at + 4)? as usize, u32_at(at + 8)? as usize);
        match kind {
            // ThreadListStream, ModuleListStream: their counts first.
            3 if size >= 4 => facts.threads = u32_at(rva),
            4 if size >= 4 => facts.modules = u32_at(rva),
            // ExceptionStream: thread id, alignment, then the record's code.
            6 if size >= 12 => facts.code = u32_at(rva + 8),
            // MiscInfoStream: size, flags (1: the process id), process id.
            15 if size >= 12 => {
                if u32_at(rva + 4).is_some_and(|flags| flags & 1 != 0) {
                    facts.pid = u32_at(rva + 8);
                }
            }
            _ => {}
        }
    }
    Some(facts)
}

/// Whether a dump is of the crash of process `pid` at `when`: by its
/// process where both say it, else by its time.
pub(crate) fn dump_of(facts: &DumpFacts, when: i64, pid: Option<u32>) -> bool {
    match (facts.pid, pid) {
        (Some(a), Some(b)) => a == b && (facts.time - when).abs() <= 24 * 3600,
        _ => (facts.time - when).abs() <= DUMP_APART_S,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_times_are_read_as_unix_seconds() {
        assert_eq!(line_time("1970-01-01T00:00:00Z x"), Some(0));
        assert_eq!(line_time("2026-12-15T23:10:23.078995Z  INFO clancy: x"), Some(1797376223));
        assert_eq!(line_time("2000-03-01T00:00:00Z"), Some(951868800));
        assert_eq!(line_time("\u{1b}[2m2026-12-15T23:10:23.0Z\u{1b}[0m"), Some(1797376223));
        assert_eq!(line_time("clancy         build v1.9.1"), None);
        assert_eq!(line_time("2026-13-15T23:10:23Z"), None);
        for t in [0, 951868800, 1797376223, 4102444799] {
            let text = utc(t);
            let iso = format!("{}T{}Z", &text[..10], &text[11..19]);
            assert_eq!(line_time(&iso), Some(t), "{text}");
        }
        assert_eq!(utc(1797376223), "2026-12-15 23:10:23 UTC");
    }

    #[test]
    fn a_crash_is_of_the_run_its_log_spans() {
        let (start, end) = log_span("x\n2026-12-15T23:10:00Z INFO a\n", "2026-12-15T23:20:00Z WARN b\nlast\n");
        assert_eq!((start, end), (Some(1797376200), Some(1797376800)));
        assert!(of_run(1797376500, start, end));
        assert!(of_run(1797376800 + 200, start, end), "the crash after the last line");
        assert!(!of_run(1797376200 - 3600, start, end), "an earlier run");
        assert!(!of_run(1797376800 + 3600, start, end), "a later run");
        assert!(of_run(5, None, None));
    }

    #[test]
    fn the_header_facts_are_read_by_key() {
        let out = "clancy         build v1.9.1 (Clancy), commit 0d66ded8f507\nos             Windows 10.0 build 26200\ncpu            AMD Ryzen 5 5500, 12 logical processors\nmemory         16277 MB of RAM\nbuild          Xbox Series master (b99f)\nbound          x\ngpu            AMD Radeon RX 7600 (vendor 0x1002), driver 32.0.32029.2010\ngpu            later\nosx            no\n";
        let facts = header_facts(out);
        let get = |k: &str| facts.iter().find(|(key, _)| *key == k).map(|(_, v)| v.as_str());
        assert_eq!(get("clancy"), Some("build v1.9.1 (Clancy), commit 0d66ded8f507"));
        assert_eq!(get("gpu"), Some("AMD Radeon RX 7600 (vendor 0x1002), driver 32.0.32029.2010"));
        assert_eq!(get("build"), Some("Xbox Series master (b99f)"));
        assert_eq!(get("console"), None);
        assert_eq!(facts.len(), 6);
    }

    #[test]
    fn the_display_is_read_from_the_log() {
        let log = "2026-12-15T23:10:25Z  INFO clancy_gpu::host: display mode: borderless fullscreen queued on window thread mode=borderless\n\
            2026-12-15T23:10:25Z  INFO clancy_gpu::hdr: HDR display output queried via DXGI device=\\\\.\\DISPLAY1 asked_by=\"the variable\" color_space=12 min_nits=0.01 max_nits=603.7 max_full_nits=400\n\
            2026-12-15T23:10:25Z  INFO clancy_gpu::hdr: swap chain: HDR10 (DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) active\n";
        assert_eq!(display_facts(log), ["display mode borderless", "HDR asked; the display's peak 603.7 nits", "HDR on (HDR10 swap chain)"]);
    }

    #[test]
    fn the_last_problems_are_taken_once_each() {
        let tail = "2026-12-15T23:10:20.1Z  INFO a: fine\n\
            2026-12-15T23:10:21.1Z  WARN clancy_gpu::host: slow\n\
            2026-12-15T23:10:22.1Z  WARN clancy_gpu::host: slow\n\
            \u{1b}[31m2026-12-15T23:10:23.1Z ERROR clancy_gpu::host: device removed\u{1b}[0m\n\
            clancy: host GPU failure: device removed\n\
            some other line\n";
        assert_eq!(
            last_problems(tail, 10, 200),
            ["23:10:22 WARN clancy_gpu::host: slow (x2)", "23:10:23 ERROR clancy_gpu::host: device removed", "clancy: host GPU failure: device removed"]
        );
        assert_eq!(last_problems(tail, 1, 200), ["clancy: host GPU failure: device removed"]);
        assert_eq!(last_problems(tail, 10, 12)[0], "23:10:22 WAR [...] (x2)");
    }

    /// A minidump's header, its directory and three of its streams.
    fn dump(pid: Option<u32>, time: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(b"MDMP");
        b.extend(0xa793u32.to_le_bytes());
        b.extend(3u32.to_le_bytes()); // streams
        b.extend(32u32.to_le_bytes()); // directory at 32
        b.extend(0u32.to_le_bytes());
        b.extend(time.to_le_bytes());
        b.extend(0u64.to_le_bytes());
        let streams = 32 + 3 * 12;
        for (kind, size, rva) in [(3u32, 4u32, streams), (6, 12, streams + 4), (15, 12, streams + 16)] {
            b.extend(kind.to_le_bytes());
            b.extend(size.to_le_bytes());
            b.extend((rva as u32).to_le_bytes());
        }
        b.extend(57u32.to_le_bytes()); // threads
        b.extend([1u32, 0, 0xc000_0005].iter().flat_map(|v| v.to_le_bytes()));
        b.extend([24u32, u32::from(pid.is_some()), pid.unwrap_or(0)].iter().flat_map(|v| v.to_le_bytes()));
        b
    }

    #[test]
    fn a_dump_names_its_process_and_exception() {
        let facts = dump_facts(&dump(Some(8028), 1797521610)).unwrap();
        assert_eq!(facts, DumpFacts { time: 1797521610, pid: Some(8028), code: Some(0xc000_0005), threads: Some(57), modules: None });
        assert!(dump_of(&facts, 1797521609, Some(8028)));
        assert!(!dump_of(&facts, 1797521609, Some(7148)), "another process");
        let unnamed = dump_facts(&dump(None, 1797521610)).unwrap();
        assert_eq!(unnamed.pid, None);
        assert!(dump_of(&unnamed, 1797521609, Some(8028)));
        assert!(!dump_of(&unnamed, 1797521609 - 3600, Some(8028)));
        assert_eq!(dump_facts(b"not a dump"), None);
        assert_eq!(dump_facts(b"MDMP"), None);
    }
}
