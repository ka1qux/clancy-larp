//! The benchmark's run: the copy of the player's data, the game started with
//! the route and the measuring files, watched until the stretch is measured,
//! ended, and the result written.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use super::result::{self, BenchResult};
use super::stats::{self, Columns, Frame, PhaseRow};

/// `clancy benchmark`'s options.
pub(crate) struct Options {
    /// The measured stretch, s.
    pub seconds: u32,
    /// From the world on screen to the stretch, s.
    pub warmup: u32,
    /// A route's name (`super::ROUTES`) or an input script's file.
    pub route: String,
    pub out: Option<PathBuf>,
    /// The longest wait for the world on screen, s from the start.
    pub timeout: u32,
    /// `key=value` of the settings file, for this run only (in the copy).
    pub set: Vec<String>,
    /// Keep the copy of the data and the run's files (their folder is said).
    pub keep_data: bool,
    /// `clancy run`'s arguments (the title's executable first); none: the
    /// game folder's (`CLANCY_GAME_DIR`).
    pub run_args: Vec<String>,
}

/// How the watch ended.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// The stretch was measured: from, to (the CSV's ms) and the reports of
    /// the card's time from, to.
    Measured { from_ms: f64, to_ms: f64, reports: (u64, u64) },
    /// No world on screen in time.
    NoWorld,
    /// The game ended by itself, with this exit code.
    Exited(Option<i32>),
    /// The game stopped presenting.
    Stalled,
}

/// A file another process appends to, read a whole line at a time.
struct Tail {
    path: PathBuf,
    at: u64,
    partial: Vec<u8>,
}

impl Tail {
    fn new(path: PathBuf) -> Tail {
        Tail { path, at: 0, partial: Vec::new() }
    }

    /// The whole lines written since the last call.
    fn lines(&mut self) -> Vec<String> {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return Vec::new();
        };
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(self.at)).is_err() || file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        self.at += bytes.len() as u64;
        self.partial.extend_from_slice(&bytes);
        let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') else {
            return Vec::new();
        };
        let whole: Vec<u8> = self.partial.drain(..=end).collect();
        String::from_utf8_lossy(&whole).lines().map(str::to_owned).collect()
    }
}

/// The title's id, which names its folder in the data folder: the game
/// folder's manifest says it, else the title's.
fn title_id() -> u32 {
    std::env::var_os("CLANCY_GAME_DIR")
        .and_then(|game| std::fs::read_to_string(PathBuf::from(game).join("MicrosoftGame.config")).ok())
        .map(|manifest| clancy_hle::runtime::Title::from_manifest(&manifest).id)
        .filter(|&id| id != 0)
        .unwrap_or(0x7952_987A)
}

/// The title's folders the run does not need: crash dumps, and earlier results.
const NOT_COPIED: [&str; 2] = ["temp", "benchmarks"];

/// The variables that set an option of the settings file and win over it, of those `var` has:
/// the option's key, the variable's name and its value.
fn set_by_variables(var: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str, String)> {
    clancy_game::settings::SETTINGS
        .iter()
        .filter_map(|s| {
            let name = s.env?;
            let value = var(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())?;
            Some((s.key, name, value))
        })
        .collect()
}

/// Copies the folder `from` into `to`, [`NOT_COPIED`] left out.
fn copy_data(from: &Path, to: &Path) -> Result<u64> {
    let mut bytes = 0;
    std::fs::create_dir_all(to)?;
    if !from.is_dir() {
        return Ok(0);
    }
    let walk = walkdir::WalkDir::new(from).min_depth(1).into_iter().filter_entry(|e| {
        !(e.depth() == 1 && e.file_type().is_dir() && NOT_COPIED.iter().any(|n| e.file_name().eq_ignore_ascii_case(n)))
    });
    for entry in walk {
        let entry = entry?;
        let target = to.join(entry.path().strip_prefix(from)?);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            bytes += std::fs::copy(entry.path(), &target).with_context(|| format!("copying {}", entry.path().display()))?;
        }
    }
    Ok(bytes)
}

/// The place's mark: the first 8 hex digits of the hash of the newest save
/// file under `saves` (the one the start continues), `none` without one.
fn place_of(saves: &Path) -> String {
    let newest = walkdir::WalkDir::new(saves)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.into_path())))
        .max_by_key(|(time, _)| *time);
    newest
        .and_then(|(_, path)| std::fs::read(path).ok())
        .map_or_else(|| "none".to_owned(), |bytes| blake3::hash(&bytes).to_hex()[..8].to_owned())
}

/// `key=value` pairs of `--set`.
fn pairs(set: &[String]) -> Result<Vec<(String, String)>> {
    set.iter()
        .map(|s| {
            let (k, v) = s.split_once('=').with_context(|| format!("--set {s}: not key=value"))?;
            Ok((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect()
}

/// `clancy run`'s arguments for the benchmark: those given (`--execute`
/// added where missing), else the game folder's executable.
fn run_arguments(given: &[String]) -> Result<Vec<String>> {
    let mut args = vec!["run".to_owned()];
    if given.is_empty() {
        let game = std::env::var_os("CLANCY_GAME_DIR").context("no arguments for `clancy run` and CLANCY_GAME_DIR is not set")?;
        args.push(PathBuf::from(game).join("game_scarlett_master.exe").display().to_string());
    } else {
        args.extend(given.iter().cloned());
    }
    if !args.iter().any(|a| a == "--execute") {
        args.push("--execute".to_owned());
    }
    Ok(args)
}

/// The run's lines that do not need the game: the build, the system, the card.
fn system_lines(r: &mut BenchResult) {
    r.set("clancy", crate::header::build_name());
    r.set("commit", crate::header::commit());
    let system = crate::header::system();
    if let Some((name, bytes, vendor, _, _, _, card, _)) = clancy_hle::host_adapter() {
        r.set("card", name);
        r.set("vendor", format!("{vendor:#06x}"));
        r.set("card_vram_mb", bytes >> 20);
        if let Some(driver) = &card.driver {
            r.set("driver", driver);
        }
    }
    if let Some(cpu) = system.cpu.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        r.set("cpu", cpu);
    }
    if let Some(n) = system.logical_processors {
        r.set("threads", n);
    }
    if let Some((physical, _)) = system.memory {
        r.set("ram_mb", physical >> 20);
    }
    if let Some((major, minor, build)) = system.windows {
        r.set("os", format!("Windows {major}.{minor} build {build}"));
    }
    if system.wine.is_some() {
        r.set("wine", "yes");
    }
}

/// The value after `--console` in `clancy run`'s arguments.
fn console_of(args: &[String]) -> Option<&str> {
    args.windows(2).find(|w| w[0] == "--console").map(|w| w[1].as_str())
}

/// Runs the benchmark: the result to `--out` and to standard output.
pub(crate) fn run(o: Options) -> Result<()> {
    let cfg = clancy_core::Config::load()?;
    let id = title_id();
    let folder = format!("{id:08X}");
    let script = if Path::new(&o.route).is_file() {
        std::fs::read_to_string(&o.route).with_context(|| format!("reading the route {}", o.route))?
    } else {
        super::route_script(&o.route, o.timeout + o.warmup + o.seconds)
            .with_context(|| format!("no route {} (routes: {}, or an input script's file)", o.route, super::ROUTES.join(", ")))?
    };
    let route_name = if Path::new(&o.route).is_file() { "file" } else { o.route.as_str() };
    let out = match o.out.clone() {
        Some(out) => out,
        None => {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            cfg.data_dir.join(&folder).join("benchmarks").join(format!("bench-{stamp}.txt"))
        }
    };
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
    }
    let set = pairs(&o.set)?;
    let args = run_arguments(&o.run_args)?;

    // The copy of the player's data the run plays on.
    let scratch = std::env::temp_dir().join(format!("clancy-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let data = scratch.join("data");
    let title = data.join(&folder);
    let copied = copy_data(&cfg.data_dir.join(&folder), &title)?;
    let tomls = [Some(cfg.data_dir.join("clancy.toml")), cfg.data_dir.parent().map(|p| p.join("clancy.toml"))];
    if let Some(toml) = tomls.into_iter().flatten().find(|t| t.is_file()) {
        std::fs::copy(&toml, data.join("clancy.toml"))?;
    }
    let settings = title.join("settings.ini");
    if !set.is_empty() {
        clancy_hle::settings::write_values(&settings, &set).map_err(|e| anyhow::anyhow!("--set: {e}"))?;
    }
    let place = place_of(&title.join("saves"));
    let route = scratch.join("route.script");
    std::fs::write(&route, script)?;
    let (metrics, phases) = (scratch.join("metrics.csv"), scratch.join("phases.csv"));

    let mut r = BenchResult::new();
    system_lines(&mut r);
    r.set("status", "running");
    r.set("route", route_name);
    r.set("seconds", o.seconds);
    r.set("warmup_s", o.warmup);
    r.set("place", &place);

    let log = out.with_extension("log");
    let log_file = std::fs::File::create(&log).with_context(|| format!("making {}", log.display()))?;
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.args(&args)
        .env("CLANCY_DATA_DIR", &data)
        .env("CLANCY_METRICS", &metrics)
        .env("CLANCY_CARD_TIMES", "1")
        .env("CLANCY_CARD_PHASES_CSV", &phases)
        .env("CLANCY_INPUT_SCRIPT", &route)
        .stdin(std::process::Stdio::null())
        .stdout(log_file.try_clone()?)
        .stderr(log_file);
    // A variable wins over the file: one that sets an option of `--set` is not passed on, and
    // the others are what the run had.
    let mut by_variable = set_by_variables(|name| std::env::var(name).ok());
    by_variable.retain(|(key, name, _)| {
        let asked = set.iter().any(|(k, _)| clancy_game::settings::renamed_key(k).unwrap_or(k) == *key);
        if asked {
            cmd.env_remove(name);
        }
        !asked
    });
    tracing::info!(copied_mb = copied >> 20, "benchmark: starting the game on a copy of the data");
    let started = Instant::now();
    let mut child = cmd.spawn().context("starting the game")?;
    let watched = watch(&mut child, &metrics, &phases, &o, started);
    let _ = child.kill();
    let _ = child.wait();
    let (outcome, frames, rows) = watched;

    // The settings the run had (the copy's, as the game left them).
    let mut config = clancy_hle::settings::kept_values(&settings);
    for (key, _, value) in by_variable {
        if let Some(line) = config.iter_mut().find(|(k, _)| *k == key) {
            line.1 = value;
        }
    }
    let console = console_of(&args).map(str::to_owned).or_else(|| clancy_hle::settings::menu_value(&settings, "console"));
    r.set("console", console.as_deref().unwrap_or("default"));
    r.set("resolution", config.iter().find(|(k, _)| *k == "resolution").map_or("default", |(_, v)| v.as_str()));
    for (key, value) in &config {
        r.set(&format!("config.{key}"), value);
    }
    let world = stats::world_at(&frames);
    if let Some(w) = world {
        r.set("world_s", format!("{:.1}", w / 1000.0));
    }
    let status = fill(&mut r, &outcome, &frames, &rows);
    r.set("status", status);
    if status == "ok" {
        r.set("share_code", result::share_code(&r));
    }
    std::fs::write(&out, r.text()).with_context(|| format!("writing {}", out.display()))?;
    let _ = std::fs::copy(&metrics, out.with_extension("csv"));
    print!("{}", r.text());
    println!("result\t{}", out.display());
    if o.keep_data {
        println!("kept\t{}", scratch.display());
    } else {
        let _ = std::fs::remove_dir_all(&scratch);
    }
    if status != "ok" {
        bail!("the benchmark did not finish: {status} (the game's log: {})", log.display());
    }
    Ok(())
}

/// The figures of the outcome into `r`; its status.
fn fill(r: &mut BenchResult, outcome: &Outcome, frames: &[Frame], rows: &[PhaseRow]) -> &'static str {
    let (from_ms, to_ms, (first, last)) = match *outcome {
        Outcome::Measured { from_ms, to_ms, reports } => (from_ms, to_ms, reports),
        Outcome::NoWorld => return "no_world",
        Outcome::Exited(code) => {
            r.set("exit_code", code.map_or_else(|| "-".to_owned(), |c| c.to_string()));
            return "exited";
        }
        Outcome::Stalled => return "stalled",
    };
    let Some(s) = stats::stats(frames, from_ms, to_ms) else {
        return "no_frames";
    };
    r.set("fps_of", "title_frames");
    r.set("frames", s.frames);
    r.set("fps_avg", format!("{:.1}", s.fps_avg));
    r.set("fps_p1_low", format!("{:.1}", s.fps_p1_low));
    r.set("frame_ms_avg", format!("{:.2}", s.ms_avg));
    r.set("frame_ms_p50", format!("{:.2}", s.ms_p50));
    r.set("frame_ms_p99", format!("{:.2}", s.ms_p99));
    r.set("hitches_50ms", s.hitches);
    // The reports inside the stretch; with none (a stretch under a report's 5 s), the last one.
    let card = stats::card(rows, first + 1, last).or_else(|| stats::card(rows, last, last));
    if let Some(c) = card {
        r.set("card_ms_avg", format!("{:.2}", c.graphics_ms));
        r.set("compute_ms_avg", format!("{:.2}", c.compute_ms));
        r.set("card_reports", c.reports);
        for (i, (name, ms)) in c.phases.iter().take(5).enumerate() {
            r.set(&format!("phase.{}", i + 1), format!("{ms:.2} {name}"));
        }
    }
    r.set("draws_p50", s.draws_p50);
    r.set("vram_used_max_mb", s.vram_used_max_mb);
    r.set("vram_budget_mb", s.vram_budget_mb);
    r.set("ram_commit_max_mb", s.ram_commit_max_mb);
    "ok"
}

/// Watches the run until the stretch is measured, or it cannot be.
fn watch(
    child: &mut std::process::Child,
    metrics: &Path,
    phases: &Path,
    o: &Options,
    started: Instant,
) -> (Outcome, Vec<Frame>, Vec<PhaseRow>) {
    let (mut metrics, mut phases) = (Tail::new(metrics.to_owned()), Tail::new(phases.to_owned()));
    let (mut frames, mut rows) = (Vec::<Frame>::new(), Vec::<PhaseRow>::new());
    let mut columns: Option<Columns> = None;
    let mut first_report = None;
    let mut grew = Instant::now();
    let stall = Duration::from_secs(120);
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if let Ok(Some(status)) = child.try_wait() {
            return (Outcome::Exited(status.code()), frames, rows);
        }
        let before = frames.len();
        for line in metrics.lines() {
            match &columns {
                None => columns = Columns::from_header(&line),
                Some(c) => frames.extend(c.frame(&line)),
            }
        }
        rows.extend(phases.lines().iter().filter_map(|l| stats::phase_row(l)));
        let reports = rows.last().map_or(0, |r| r.report);
        if frames.len() > before {
            grew = Instant::now();
        } else if grew.elapsed() > stall && !frames.is_empty() {
            return (Outcome::Stalled, frames, rows);
        }
        let Some(world) = stats::world_at(&frames) else {
            if started.elapsed() > Duration::from_secs(o.timeout.into()) {
                return (Outcome::NoWorld, frames, rows);
            }
            continue;
        };
        let from_ms = world + f64::from(o.warmup) * 1000.0;
        let to_ms = from_ms + f64::from(o.seconds) * 1000.0;
        let last = frames.last().map_or(0.0, |f| f.time_ms);
        if last >= from_ms && first_report.is_none() {
            first_report = Some(reports);
        }
        if last >= to_ms {
            return (Outcome::Measured { from_ms, to_ms, reports: (first_report.unwrap_or(reports), reports) }, frames, rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clancy-bench-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_data_is_copied_without_its_temp_folder_and_the_place_is_the_newest_save() {
        let d = dir("copy");
        let from = d.join("from");
        std::fs::create_dir_all(from.join("saves").join("u1")).unwrap();
        std::fs::create_dir_all(from.join("TEMP")).unwrap();
        std::fs::write(from.join("settings.ini"), "[picture]\n").unwrap();
        std::fs::write(from.join("saves").join("u1").join("a.sav"), b"old").unwrap();
        std::fs::write(from.join("TEMP").join("crash.dmp"), b"dump").unwrap();
        let to = d.join("to");
        assert_eq!(copy_data(&from, &to).unwrap(), 13);
        assert!(to.join("settings.ini").is_file() && to.join("saves").join("u1").join("a.sav").is_file());
        assert!(!to.join("TEMP").exists());
        assert_eq!(place_of(&to.join("saves")), blake3::hash(b"old").to_hex()[..8].to_owned());
        assert_eq!(place_of(&d.join("nothing")), "none");
        assert_eq!(copy_data(&d.join("missing"), &d.join("to2")).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_variables_that_win_over_the_file_are_found_by_option() {
        let found = set_by_variables(|name| match name {
            "CLANCY_FRAME_RATE" => Some(" 75 ".to_owned()),
            "CLANCY_UPSCALER" => Some(String::new()),
            _ => None,
        });
        assert_eq!(found, [("frame_rate", "CLANCY_FRAME_RATE", "75".to_owned())]);
    }

    #[test]
    fn a_tail_gives_whole_lines_as_they_come() {
        let d = dir("tail");
        let path = d.join("m.csv");
        let mut tail = Tail::new(path.clone());
        assert!(tail.lines().is_empty());
        std::fs::write(&path, "a,b\n1,2\n3,").unwrap();
        assert_eq!(tail.lines(), ["a,b", "1,2"]);
        std::fs::write(&path, "a,b\n1,2\n3,4\n").unwrap();
        assert_eq!(tail.lines(), ["3,4"]);
        assert!(tail.lines().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_run_arguments_always_execute_and_set_pairs_are_read() {
        let args = run_arguments(&["G:\\game\\game_scarlett_master.exe".into(), "--console".into(), "series-s".into()]).unwrap();
        assert_eq!(args, ["run", "G:\\game\\game_scarlett_master.exe", "--console", "series-s", "--execute"]);
        assert_eq!(console_of(&args), Some("series-s"));
        let args = run_arguments(&["g.exe".into(), "--execute".into()]).unwrap();
        assert_eq!(args.iter().filter(|a| *a == "--execute").count(), 1);
        assert_eq!(pairs(&["upscaler_mode = quality".into()]).unwrap(), [("upscaler_mode".to_owned(), "quality".to_owned())]);
        assert!(pairs(&["upscaler_mode".into()]).is_err());
    }

    #[test]
    fn the_figures_go_in_only_for_a_measured_stretch() {
        let frames: Vec<Frame> = (1..=200)
            .map(|i| Frame { time_ms: i as f64 * 20.0, frame_ms: 20.0, draws: 3000, ram_commit_mb: 1, vram_used_mb: 2, vram_budget_mb: 3 })
            .collect();
        let rows = vec![
            stats::phase_row("1,50,queue,18.0,0,0,\"graphics\"").unwrap(),
            stats::phase_row("2,50,queue,19.0,0,0,\"graphics\"").unwrap(),
            stats::phase_row("2,50,phase,9.0,1,1,\"lighting\"").unwrap(),
        ];
        let mut r = BenchResult::new();
        let measured = Outcome::Measured { from_ms: 1000.0, to_ms: 3000.0, reports: (1, 2) };
        assert_eq!(fill(&mut r, &measured, &frames, &rows), "ok");
        assert_eq!(r.get("fps_avg"), Some("50.0"));
        assert_eq!(r.get("frames"), Some("100"));
        assert_eq!(r.get("card_ms_avg"), Some("19.00"));
        assert_eq!(r.get("phase.1"), Some("9.00 lighting"));
        assert_eq!(r.get("draws_p50"), Some("3000"));
        let mut r = BenchResult::new();
        assert_eq!(fill(&mut r, &Outcome::Exited(Some(3)), &frames, &rows), "exited");
        assert_eq!(r.get("exit_code"), Some("3"));
        assert!(r.get("fps_avg").is_none());
    }
}
