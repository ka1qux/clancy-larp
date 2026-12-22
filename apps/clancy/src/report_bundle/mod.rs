//! `clancy report-bundle`: a crash's report in one zip, and the text of the
//! issue that goes with it, for the launcher's "report this crash" button.
//!
//! The zip holds the crash's entry of `crashes.log` (and its process's
//! others), the run's `play.log` and `play-out.log` when they are of that
//! run, `settings.ini` and `controls.ini`, the hardware (`hardware.txt`)
//! and the summary the issue quotes (`summary.md`); the crash dump, when it
//! is that crash's, only with `--with-dump`. What is recognised as personal
//! is taken out of every file ([`redact`]); not everything can be, and the
//! `notice` line says so for the player to read first. The issue's title
//! and body are made of known fields only ([`public`]).
//!
//! Nothing is sent anywhere: the command writes the zip and prints, a
//! `key<TAB>value` a line, its path, the issue's title and body (markdown,
//! at most 60 lines) and the query of the address of a new issue
//! (`title=...&body=...`, under 8 KB). The launcher opens that address and
//! asks the player to attach the zip.

mod body;
mod crashlog;
mod known;
mod public;
mod redact;
mod session;

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crashlog::Entry;
use redact::{Folders, Redactor};

/// The most bytes of a log taken whole; a longer one keeps its first
/// [`LOG_HEAD`] and its last [`LOG_TAIL`] bytes.
const LOG_WHOLE: u64 = 48 << 20;
const LOG_HEAD: u64 = 4 << 20;
const LOG_TAIL: u64 = 40 << 20;
/// The bytes of a log's end read for its last warnings and errors.
const PROBLEMS_FROM: usize = 2 << 20;
/// The last warnings and errors the summary quotes.
const PROBLEMS: usize = 24;
/// The largest dump taken (the runtime keeps none over 24 MiB).
const DUMP_MOST: u64 = 32 << 20;
/// The newest entries `--list` prints.
const LISTED: usize = 30;

/// What `clancy report-bundle` was asked.
pub(crate) struct Args {
    /// The crash to report (`<unix time>-<process>`, as `--list` prints);
    /// `None`: the newest.
    pub crash: Option<String>,
    /// Print the crashes there are instead.
    pub list: bool,
    /// The zip to write, which must not be there yet; `None`:
    /// `clancy-crash-<id>.zip` in the logs folder, or the next free name.
    pub out: Option<PathBuf>,
    /// Put the crash dump in the zip.
    pub with_dump: bool,
    /// The data folder (the title's folders with `crashes.log`); `None`: as
    /// `zip-logs` finds it.
    pub data: Option<PathBuf>,
    /// The logs folder (`play.log`); `None`: `logs` beside `bin`.
    pub logs: Option<PathBuf>,
}

/// A title's folder in the data folder and its crash log's entries.
struct TitleLog {
    dir: PathBuf,
    entries: Vec<Entry>,
}

/// A file read for the zip: its bytes, or why it is not taken.
enum Taken {
    Yes(Vec<u8>),
    No(String),
}

pub(crate) fn run(args: Args) -> Result<()> {
    let exe = std::env::current_exe().context("locating clancy.exe")?;
    let bin_dir = exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let root = bin_dir.parent().unwrap_or(&bin_dir).to_path_buf();
    let logs_dir = args.logs.clone().unwrap_or_else(|| {
        if !root.join("logs").join("play.log").is_file() && bin_dir.join("logs").join("play.log").is_file() {
            bin_dir.join("logs")
        } else {
            root.join("logs")
        }
    });
    let config = clancy_core::Config::load().ok();
    let data_dirs: Vec<PathBuf> = match &args.data {
        Some(dir) => vec![dir.clone()],
        None => {
            let env_set = clancy_core::config::env_path("CLANCY_DATA_DIR").is_some();
            let configured = config.as_ref().map(|c| c.data_dir.clone());
            crate::ziplogs::data_dirs(configured, env_set, &root).into_iter().map(|(_, d)| d).collect()
        }
    };
    let titles = title_logs(&data_dirs);
    let redactor = Redactor::from_env(&Folders {
        clancy: Some(root.clone()),
        data: data_dirs.clone(),
        cache: config.as_ref().map(|c| c.cache_dir.clone()),
        logs: Some(logs_dir.clone()),
        game: config.as_ref().and_then(|c| c.game_dir.clone()),
    });

    if args.list {
        let mut all: Vec<&Entry> = titles.iter().flat_map(|t| &t.entries).filter(|e| e.is_clancy()).collect();
        all.sort_by_key(|e| std::cmp::Reverse(e.when));
        let mut out = std::io::stdout().lock();
        for e in all.into_iter().take(LISTED) {
            let build = e.build.as_deref().and_then(public::build);
            writeln!(out, "crash\t{}\t{}\t{}", e.id(), build.as_deref().unwrap_or("-"), body::one_line(&public::head(e)))?;
        }
        return Ok(());
    }
    // Said before the work: only a new `.zip`, never a file that is there.
    if let Some(why) = args.out.as_deref().and_then(refused_out) {
        anyhow::bail!("{}: {why}", args.out.as_deref().unwrap_or(Path::new("")).display());
    }
    if let Some(out) = args.out.as_ref().filter(|p| p.symlink_metadata().is_ok()) {
        anyhow::bail!("{} is already there: it was left as it is, choose another name", out.display());
    }

    // The crash, and the title's folder it is in.
    let chosen: Option<(&TitleLog, &Entry)> = match &args.crash {
        Some(id) => Some(
            titles
                .iter()
                .find_map(|t| crashlog::by_id(&t.entries, id).map(|e| (t, e)))
                .with_context(|| format!("no crash {id} in the crash logs of {}", shown(&data_dirs)))?,
        ),
        None => titles
            .iter()
            .filter_map(|t| crashlog::newest(&t.entries).map(|e| (t, e)))
            .max_by_key(|(_, e)| e.when),
    };
    let crash = chosen.map(|(_, e)| e);
    let title_dir: Option<PathBuf> = chosen
        .map(|(t, _)| t.dir.clone())
        .or_else(|| data_dirs.iter().map(|d| d.join("7952987A")).find(|d| d.is_dir()));

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut status: Vec<(&str, String)> = Vec::new();

    // The run's logs, when they are of the crash's run.
    let play = logs_dir.join("play.log");
    let (play_taken, play_text) = match read_log(&play) {
        None => (Taken::No("there is no play.log".into()), None),
        Some((text, created)) => {
            let tail = tail_of(&text, PROBLEMS_FROM);
            let (start, end) = session::log_span(head_of(&text, 64 << 10), tail);
            let start = start.or(created);
            let end = end.or_else(|| modified(&play));
            match crash {
                Some(c) if !session::of_run(c.when, start, end) => (Taken::No("play.log is of another run".into()), None),
                _ => (Taken::Yes(redactor.text(&text).into_bytes()), Some((text, created))),
            }
        }
    };
    let play_out = logs_dir.join("play-out.log");
    let out_taken = match (&play_text, read_log(&play_out)) {
        (None, _) => Taken::No("play-out.log goes with play.log".into()),
        (_, None) => Taken::No("there is no play-out.log".into()),
        (Some((_, play_made)), Some((text, made))) => match (play_made, made) {
            (Some(a), Some(b)) if (a - b).abs() > 60 => Taken::No("play-out.log is of another run".into()),
            _ => Taken::Yes(redactor.text(&text).into_bytes()),
        },
    };
    let out_text = match &out_taken {
        Taken::Yes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Taken::No(_) => None,
    };
    let problems = play_text
        .as_ref()
        .map(|(text, _)| public::log(&session::problems(tail_of(text, PROBLEMS_FROM)), PROBLEMS))
        .unwrap_or_default();
    let display_log = play_text.as_ref().map(|(text, _)| session::display_facts(text)).unwrap_or_default();

    // The crash dump, when it is this crash's and it was asked for.
    let dump_path = title_dir.as_ref().map(|d| d.join("crash.dmp"));
    let mut dump_note = None;
    let mut dump_there = false;
    let dump_taken = match (&dump_path, crash) {
        (None, _) | (_, None) => Taken::No("no crash dump: no crash entry".into()),
        (Some(path), Some(c)) => match fs::metadata(path) {
            Err(_) => Taken::No("no crash dump was written for this crash".into()),
            Ok(m) if m.len() > DUMP_MOST => Taken::No(format!("the crash dump is {} MB, too large", m.len() >> 20)),
            Ok(_) => match fs::read(path) {
                Err(_) => Taken::No("the crash dump could not be read".into()),
                Ok(mut bytes) => match session::dump_facts(&bytes) {
                    Some(facts) if session::dump_of(&facts, c.when, c.pid) => {
                        dump_there = true;
                        if args.with_dump {
                            dump_note = Some(dump_line(&facts, bytes.len()));
                            redactor.binary(&mut bytes);
                            Taken::Yes(bytes)
                        } else {
                            Taken::No("there is a crash dump, and it was not asked for (--with-dump)".into())
                        }
                    }
                    Some(_) => Taken::No("the crash dump there is of another crash".into()),
                    None => Taken::No("crash.dmp is not a crash dump".into()),
                },
            },
        },
    };

    // The settings.
    let settings = title_dir.as_ref().map(|d| d.join("settings.ini")).filter(|p| p.is_file());
    let explicit = std::env::var("CLANCY_CONTROLS_INI").ok();
    let cwd = std::env::current_dir().ok();
    let controls = crate::ziplogs::controls_file(explicit.as_deref(), &root, &bin_dir, cwd.as_deref(), title_dir.as_deref());

    // The hardware: the run's log, else as it is now; each made again from
    // its known parts.
    let header = out_text.as_deref().map(session::header_facts).unwrap_or_default();
    let fact = |key: &str| header.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
    let now_lines = std::cell::OnceCell::new();
    let known_or_now = |key: &str, made: fn(&str) -> Option<String>| -> String {
        let now = || {
            let lines: &Vec<String> = now_lines.get_or_init(crate::header::system_lines_now);
            lines.iter().find_map(|l| l.strip_prefix(key).filter(|r| r.starts_with("  "))).and_then(|r| made(r.trim())).map(|v| format!("{v} (now)"))
        };
        fact(key).and_then(made).or_else(now).unwrap_or_else(|| "unknown".into())
    };
    let this_build = crate::header::build_name();
    let crash_build = crash.and_then(|c| c.build.as_deref()).and_then(public::build);
    let clancy = fact("clancy")
        .and_then(public::clancy)
        .or_else(|| crash_build.clone())
        .unwrap_or_else(|| format!("{this_build} (this clancy.exe; the crash's build is not known)"));
    let mut hardware: Vec<(String, String)> = vec![("Clancy".into(), clancy)];
    if let Some(game) = public::game(fact("build"), fact("console")) {
        hardware.push(("Game".into(), game));
    }
    let gpu = fact("gpu").and_then(public::gpu).or_else(|| gpu_now().and_then(|g| public::gpu(&g)).map(|g| format!("{g} (now)")));
    hardware.push(("GPU".into(), gpu.unwrap_or_else(|| "unknown".into())));
    hardware.push(("CPU".into(), known_or_now("cpu", public::cpu)));
    hardware.push(("RAM".into(), known_or_now("memory", public::memory)));
    hardware.push(("Windows".into(), known_or_now("os", public::windows)));
    if let Some(resolution) = fact("resolution").and_then(public::resolution) {
        hardware.push(("Resolution".into(), resolution));
    }
    let outputs: Vec<String> = clancy_gpu::hdr::outputs().iter().enumerate().map(|(i, o)| output_line(i + 1, o)).collect();
    let mut display: Vec<String> = Vec::new();
    if !outputs.is_empty() {
        display.push(format!("now {}", outputs.join(", ")));
    }
    if !display_log.is_empty() {
        display.push(format!("in the run: {}", display_log.join(", ")));
    }
    if !display.is_empty() {
        hardware.push(("Display".into(), display.join("; ")));
    }

    // The crash: its place, what is known of it, its lines.
    let id = crash.map_or_else(|| "none".to_owned(), Entry::id);
    let place = crash.and_then(crashlog::place);
    let known = place
        .as_ref()
        .and_then(|p| known::find(p, crash.and_then(|c| c.build.as_deref())))
        .or_else(|| crash.and_then(crashlog::fault_before).and_then(|p| known::find(&p, crash.and_then(|c| c.build.as_deref()))));
    let known_note = known.map(|k| known::note(k, crash_build.as_deref()));
    // The crash report found the game's code a few bits off its file: said first.
    let known_note = match (known_note, crash.is_some_and(public::memory_fault)) {
        (Some(note), true) => Some(format!("{} {note}", public::MEMORY_FAULT_NOTE)),
        (None, true) => Some(public::MEMORY_FAULT_NOTE.to_owned()),
        (note, false) => note,
    };
    let code = crash.and_then(crashlog::exception_code);
    // A panic before it is the cause: of a crash that followed from it, and
    // of the panic Rust ends the process with.
    let all_entries: Vec<Entry> = titles.iter().flat_map(|t| t.entries.clone()).collect();
    let panic = crash.and_then(|c| crashlog::leading_panic(&all_entries, c));
    let mut entry_lines: Vec<String> = Vec::new();
    if let Some(c) = crash {
        if let Some(panic) = panic {
            entry_lines.push(format!("(a panic of the same process {} s before it:)", c.when - panic.when));
            entry_lines.extend(public::entry(panic));
            entry_lines.push("(then:)".into());
        }
        entry_lines.extend(public::entry(c));
    }

    let mut facts = hardware.clone();
    if let Some(c) = crash {
        facts.push(("When".into(), session::utc(c.when)));
    }
    if let Some(note) = &dump_note {
        facts.push(("Dump".into(), note.clone()));
    }
    for taken in [&play_taken, &out_taken, &dump_taken] {
        if let Taken::No(why) = taken {
            missing.push(format!("{why}: not in the zip"));
        }
    }
    if crash.is_none() {
        missing.push("no crash entry in crashes.log: the zip has the last run's logs".into());
    }
    let out_path = match &args.out {
        Some(out) => out.clone(),
        None => free_path(&logs_dir, &id),
    };
    // The name of our making only: another may say who the player is.
    let zip_name = match &args.out {
        Some(_) => "the zip the launcher made".to_owned(),
        None => format!("the zip `{}`", out_path.file_name().unwrap_or_default().to_string_lossy()),
    };
    let report = body::Report {
        facts,
        address: place.as_ref().map(public::place),
        known: known_note.clone(),
        entry: entry_lines,
        log: problems,
        zip_name,
        missing,
        dump: matches!(dump_taken, Taken::Yes(_)),
    };
    let cause = crash.map(|c| match panic {
        Some(panic) if c.is_second_panic() => panic,
        _ => c,
    });
    let what = cause.map(public::head);
    let code_text = code.map(|c| format!("{c:#010x}"));
    // (Made of known fields; through the redactor besides.)
    let title = redactor.text(&body::title(
        crash_build.as_deref().or(Some(this_build)),
        what.as_deref(),
        report.address.as_deref(),
        code_text.as_deref(),
    ));
    let text = redactor.text(&body::body(&report, &title));
    let query = body::query(&title, &text);
    let notice = body::notice(report.dump);

    // The zip.
    let summary = format!("> {notice}\n\n# {title}\n\n{}", redactor.text(&body::full(&report)));
    entries.push(("summary.md".into(), summary.into_bytes()));
    let hardware: String = hardware.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
    entries.push(("hardware.txt".into(), redactor.text(&hardware).into_bytes()));
    entries.push(("version.txt".into(), format!("clancy {this_build}, commit {}\n", crate::header::commit()).into_bytes()));
    if let Some(c) = crash {
        let same_run = |e: &Entry| e.pid.is_some() && e.pid == c.pid && (c.when - e.when).abs() < 24 * 3600;
        let same: Vec<&Entry> = titles.iter().flat_map(|t| &t.entries).filter(|e| *e == c || same_run(e)).collect();
        let text: String = same
            .iter()
            .map(|e| format!("unix time {}, process {}, build {}\n{}\n\n", e.when, e.pid.unwrap_or(0), e.build.as_deref().unwrap_or("?"), e.lines.join("\n")))
            .collect();
        entries.push(("crash-entry.txt".into(), redactor.text(&text).into_bytes()));
    }
    for (key, name, taken) in [
        ("play_log", "logs/play.log", play_taken),
        ("play_out_log", "logs/play-out.log", out_taken),
        ("dump", "crash.dmp", dump_taken),
    ] {
        let state = match taken {
            Taken::Yes(bytes) => {
                entries.push((name.to_owned(), bytes));
                "included".to_owned()
            }
            Taken::No(why) => why,
        };
        status.push((key, state));
    }
    for (name, path) in [("settings.ini", settings), ("controls.ini", controls)] {
        if let Some(path) = path
            && let Ok(bytes) = fs::read(&path)
        {
            entries.push((name.to_owned(), redactor.text(&crate::ziplogs::decode_text(&bytes)).into_bytes()));
        }
    }
    write_new_zip(&out_path, &entries)?;

    let mut out = std::io::stdout().lock();
    let mut say = |key: &str, value: &str| writeln!(out, "{key}\t{}", body::one_line(value));
    say("zip", &out_path.display().to_string())?;
    say("zip_bytes", &fs::metadata(&out_path).map_or(0, |m| m.len()).to_string())?;
    say("crash", &id)?;
    if let Some(address) = &report.address {
        say("address", address)?;
    }
    if let Some(k) = known {
        say("known", k.issues)?;
    }
    for (name, state) in &status {
        say(name, state)?;
    }
    say("dump_available", if dump_there { "yes" } else { "no" })?;
    say("notice", &notice)?;
    for (name, _) in &entries {
        say("in_zip", name)?;
    }
    say("title", &title)?;
    say("body", &text)?;
    say("query", &query)?;
    Ok(())
}

/// The folders listed, for a message.
fn shown(dirs: &[PathBuf]) -> String {
    dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ")
}

/// Every title's crash log in the data folders.
fn title_logs(data_dirs: &[PathBuf]) -> Vec<TitleLog> {
    let mut found = Vec::new();
    for dir in data_dirs {
        let Ok(rd) = fs::read_dir(dir) else { continue };
        for ent in rd.flatten() {
            let path = ent.path();
            let log = path.join("crashes.log");
            if path.is_dir()
                && let Ok(bytes) = fs::read(&log)
            {
                found.push(TitleLog { entries: crashlog::entries(&crate::ziplogs::decode_text(&bytes)), dir: path });
            }
        }
    }
    found
}

/// A log's text (decoded whatever its encoding; a log longer than
/// [`LOG_WHOLE`] as its head and its tail, said where cut) and when the
/// file was made, in Unix seconds.
fn read_log(path: &Path) -> Option<(String, Option<i64>)> {
    let mut file = fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let created = meta.created().ok().and_then(unix);
    let len = meta.len();
    let bytes = if len <= LOG_WHOLE {
        let mut b = Vec::new();
        file.read_to_end(&mut b).ok()?;
        b
    } else {
        let mut head = vec![0u8; LOG_HEAD as usize];
        file.read_exact(&mut head).ok()?;
        // (From an even byte, and with the head's mark, for a UTF-16 file.)
        file.seek(SeekFrom::Start((len - LOG_TAIL) & !1)).ok()?;
        let mark = head.get(..2).filter(|m| matches!(m, [0xff, 0xfe] | [0xfe, 0xff])).map(<[u8]>::to_vec);
        let mut tail = mark.unwrap_or_default();
        file.read_to_end(&mut tail).ok()?;
        let left = (len - LOG_HEAD - LOG_TAIL) >> 20;
        let decode = crate::ziplogs::decode_text;
        return Some((format!("{}\n[... {left} MB of the log left out here ...]\n{}", decode(&head), decode(&tail)), created));
    };
    Some((crate::ziplogs::decode_text(&bytes), created))
}

fn unix(time: std::time::SystemTime) -> Option<i64> {
    time.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

fn modified(path: &Path) -> Option<i64> {
    fs::metadata(path).ok()?.modified().ok().and_then(unix)
}

/// The first `most` bytes of `text`, at a character's end.
fn head_of(text: &str, most: usize) -> &str {
    let mut end = most.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The last `most` bytes of `text`, from a character's start.
fn tail_of(text: &str, most: usize) -> &str {
    let mut start = text.len().saturating_sub(most);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The card as the system gives it now, where no log says it.
fn gpu_now() -> Option<String> {
    let (name, bytes, vendor, _, _, _, card, _) = clancy_hle::host_adapter()?;
    let driver = card.driver.as_deref().map_or_else(String::new, |d| format!(", driver {d}"));
    Some(format!("{name} (vendor {vendor:#06x}){driver}, {} MB of its own memory", bytes >> 20))
}

/// The `n`th monitor as the report says it (`monitor 1 2560x1440 144 Hz, HDR off`).
fn output_line(n: usize, o: &clancy_gpu::hdr::OutputFacts) -> String {
    let hz = o.refresh_hz.map_or_else(String::new, |hz| format!(" {hz} Hz"));
    let hdr = if o.hdr { format!(", HDR on (peak {:.0} nits)", o.max_nits) } else { ", HDR off".to_owned() };
    format!("monitor {n} {}x{}{hz}{hdr}", o.width, o.height)
}

/// What a dump holds, in a line.
fn dump_line(facts: &session::DumpFacts, bytes: usize) -> String {
    let code = match facts.code {
        Some(c) if c == clancy_loader::crashdump::PANIC => "a panic".to_owned(),
        Some(c) if c == clancy_loader::crashdump::FAILURE => "a failure that ended the run".to_owned(),
        Some(c) => format!("exception {c:#010x}"),
        None => "no exception".to_owned(),
    };
    let threads = facts.threads.map_or_else(String::new, |t| format!(", {t} threads"));
    format!("crash.dmp in the zip ({} KB, of {code}{threads})", bytes.div_ceil(1024))
}

/// Why `out` is not a zip this command writes: it must end in `.zip`, name
/// no device (`CON`, `NUL`, `COM1`... which Windows takes in any folder) and
/// no stream of a file (`notes.txt:x`).
fn refused_out(out: &Path) -> Option<&'static str> {
    let text = out.to_string_lossy();
    let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.split('.').next().unwrap_or("").trim_end_matches([' ', '.']).to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem[3..].chars().all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³')));
    let drive = text.as_bytes().get(1) == Some(&b':') && text.as_bytes()[0].is_ascii_alphabetic();
    let colon = text.char_indices().any(|(i, c)| c == ':' && !(drive && i == 1));
    if text.starts_with(r"\\.\") || text.starts_with(r"\\?\") || text.starts_with("//./") || device {
        Some("a device, not a file")
    } else if colon {
        Some("a stream of a file, not a file")
    } else if !name.to_ascii_lowercase().ends_with(".zip") || name.len() <= 4 {
        Some("the report is a .zip: give a name that ends in .zip")
    } else {
        None
    }
}

#[cfg(test)]
#[test]
fn only_a_zip_file_is_written() {
    for bad in ["CON", "nul", r"C:\x\NUL.zip", "com1.zip", "LPT9", "conout$", r"\\.\x.zip", "notes.txt:x", r"C:\a\b.zip:s", "a.txt", ".zip", "report"] {
        assert!(refused_out(Path::new(bad)).is_some(), "{bad}");
    }
    for good in [r"C:\Users\x\report.zip", "out.ZIP", r"logs\clancy-crash-1-2.zip", "console.zip", "com10.zip"] {
        assert_eq!(refused_out(Path::new(good)), None, "{good}");
    }
}

/// `clancy-crash-<id>.zip` in `dir`, or the first of `-2`, `-3`... that is
/// not there.
fn free_path(dir: &Path, id: &str) -> PathBuf {
    let first = dir.join(format!("clancy-crash-{id}.zip"));
    let others = (2..1000).map(|n| dir.join(format!("clancy-crash-{id}-{n}.zip")));
    std::iter::once(first.clone()).chain(others).find(|p| p.symlink_metadata().is_err()).unwrap_or(first)
}

/// Writes the zip at `dest`, a file made here: one already there is an
/// error and stays as it is. A zip cut short is taken away again.
fn write_new_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    if let Some(dir) = dest.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    }
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("{} could not be made (a file already there is left as it is)", dest.display()))?;
    let written = zip::write(file, entries).with_context(|| format!("writing {}", dest.display()));
    if written.is_err() {
        // (Ours: made above.)
        let _ = fs::remove_file(dest);
    }
    written
}

#[cfg(test)]
#[test]
fn a_zip_never_takes_the_place_of_a_file() {
    let dir = std::env::temp_dir().join(format!("clancy-report-new-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (mine, part) = (dir.join("contract.docx"), dir.join("contract.zip.part"));
    fs::write(&mine, "mine").unwrap();
    fs::write(&part, "mine too").unwrap();
    let entries = [("a.txt".to_owned(), b"x".to_vec())];
    assert!(write_new_zip(&mine, &entries).is_err());
    assert!(write_new_zip(&dir.join("contract.zip"), &entries).is_ok());
    assert!(write_new_zip(&dir.join("contract.zip"), &entries).is_err(), "not even one of ours");
    assert_eq!((fs::read(&mine).unwrap(), fs::read(&part).unwrap()), (b"mine".to_vec(), b"mine too".to_vec()));
    let first = free_path(&dir, "1-2");
    assert!(first.ends_with("clancy-crash-1-2.zip"));
    fs::write(&first, "").unwrap();
    assert!(free_path(&dir, "1-2").ends_with("clancy-crash-1-2-2.zip"));
    fs::remove_dir_all(&dir).unwrap();
}

mod zip {
    //! A zip of deflated (or stored) entries.

    use anyhow::{Context, Result};
    use std::io::Write;

    /// An entry's data as it goes in: deflated if that is smaller, with its
    /// method (8 deflate, 0 store).
    fn packed(data: &[u8]) -> (u16, Vec<u8>) {
        let mut compressor = libdeflater::Compressor::new(libdeflater::CompressionLvl::default());
        let mut out = vec![0u8; compressor.deflate_compress_bound(data.len())];
        match compressor.deflate_compress(data, &mut out) {
            Ok(n) if n < data.len() => {
                out.truncate(n);
                (8, out)
            }
            _ => (0, data.to_vec()),
        }
    }

    pub(super) fn write(file: std::fs::File, entries: &[(String, Vec<u8>)]) -> Result<()> {
        let packed: Vec<(u16, Vec<u8>)> = entries.iter().map(|(_, d)| packed(d)).collect();
        let sizes: Vec<(&str, usize)> = entries.iter().zip(&packed).map(|((n, _), (_, p))| (n.as_str(), p.len())).collect();
        // The sizes and the offsets must fit a classic zip.
        crate::ziplogs::validate_zip_sizes(&sizes)?;
        let mut f = std::io::BufWriter::new(file);
        let mut central = Vec::new();
        let mut offset = 0u32;
        const UTF8_NAMES: u16 = 1 << 11;
        for ((name, data), (method, stored)) in entries.iter().zip(&packed) {
            let name = name.as_bytes();
            let crc = crate::ziplogs::crc32(data);
            let (size, csize) = (u32::try_from(data.len())?, u32::try_from(stored.len())?);
            let mut local = Vec::with_capacity(30 + name.len());
            local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            local.extend_from_slice(&20u16.to_le_bytes());
            local.extend_from_slice(&UTF8_NAMES.to_le_bytes());
            local.extend_from_slice(&method.to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes()); // time
            local.extend_from_slice(&0x21u16.to_le_bytes()); // 1980-01-01
            local.extend_from_slice(&crc.to_le_bytes());
            local.extend_from_slice(&csize.to_le_bytes());
            local.extend_from_slice(&size.to_le_bytes());
            local.extend_from_slice(&u16::try_from(name.len())?.to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(name);
            f.write_all(&local)?;
            f.write_all(stored)?;
            central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&UTF8_NAMES.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0x21u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&csize.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&u16::try_from(name.len())?.to_le_bytes());
            central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, internal attributes
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
            offset = offset
                .checked_add(u32::try_from(local.len() + stored.len())?)
                .context("the zip is larger than a classic zip holds")?;
        }
        let count = u16::try_from(entries.len())?;
        f.write_all(&central)?;
        f.write_all(&0x0605_4B50u32.to_le_bytes())?;
        f.write_all(&[0u8; 4])?;
        f.write_all(&count.to_le_bytes())?;
        f.write_all(&count.to_le_bytes())?;
        f.write_all(&u32::try_from(central.len())?.to_le_bytes())?;
        f.write_all(&offset.to_le_bytes())?;
        f.write_all(&0u16.to_le_bytes())?;
        f.flush()?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        /// Reads back a zip's entries with the standard inflater: what was
        /// written, deflated where that is smaller.
        #[test]
        fn entries_come_back_as_they_went_in() {
            let dir = std::env::temp_dir().join(format!("clancy-report-zip-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let dest = dir.join("r.zip");
            let text = "a line of a log, said again\n".repeat(500).into_bytes();
            let noise: Vec<u8> = (0..64u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
            let entries = vec![("logs/play.log".to_owned(), text.clone()), ("x.bin".to_owned(), noise.clone())];
            super::write(std::fs::File::create_new(&dest).unwrap(), &entries).unwrap();
            let zip = std::fs::read(&dest).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            let mut at = 0;
            let mut got = Vec::new();
            while zip[at..at + 4] == 0x0403_4B50u32.to_le_bytes() {
                let u16_at = |a: usize| u16::from_le_bytes([zip[a], zip[a + 1]]) as usize;
                let u32_at = |a: usize| u32::from_le_bytes([zip[a], zip[a + 1], zip[a + 2], zip[a + 3]]) as usize;
                let (method, crc, csize, size, name_len) = (u16_at(at + 8), u32_at(at + 14), u32_at(at + 18), u32_at(at + 22), u16_at(at + 26));
                let name = String::from_utf8(zip[at + 30..at + 30 + name_len].to_vec()).unwrap();
                let data = &zip[at + 30 + name_len..at + 30 + name_len + csize];
                let plain = match method {
                    0 => data.to_vec(),
                    8 => {
                        let mut out = vec![0u8; size];
                        let n = libdeflater::Decompressor::new().deflate_decompress(data, &mut out).unwrap();
                        out.truncate(n);
                        out
                    }
                    m => panic!("method {m}"),
                };
                assert_eq!(crate::ziplogs::crc32(&plain), crc as u32);
                got.push((name, method, plain));
                at += 30 + name_len + csize;
            }
            assert_eq!(got.len(), 2);
            assert_eq!((got[0].0.as_str(), got[0].1), ("logs/play.log", 8));
            assert_eq!(got[0].2, text);
            assert!(zip.len() < text.len() / 10, "deflated: {} bytes", zip.len());
            assert_eq!((got[1].0.as_str(), got[1].1, &got[1].2), ("x.bin", 0, &noise));
            // The end of central directory: two entries.
            let eocd = zip.len() - 22;
            assert_eq!(zip[eocd..eocd + 4], 0x0605_4B50u32.to_le_bytes());
            assert_eq!(u16::from_le_bytes([zip[eocd + 10], zip[eocd + 11]]), 2);
        }
    }
}
