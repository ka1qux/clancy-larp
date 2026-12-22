//! The benchmark (`clancy.exe benchmark`) and the automatic configuration (`clancy.exe autoconfig`)
//! of the Performance page: the game started as PLAY starts it, measured on a copy of the player's
//! data and closed by itself; its result, its code to share, and a proposal of options for a
//! target frame rate, which the player may apply.
//!
//! With `benchmark 2` the run may start from the default scene (`--scene`): a save of the city's
//! centre, the same for every PC, fetched when the benchmark is run and never before, checked by
//! its SHA-256. "My save" runs from the player's own save, as before.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::paths::Layer;
use crate::settings::Settings;
use crate::update::Progress;

/// The default scene: attached to the 2.0 release (until it is out, a 404: [`SceneError::NotYet`]).
pub const SCENE_URL: &str = "https://github.com/ka1qux/clancy-larp/releases/download/v2.0.0/clancy-bench-scene-1.zip";
pub const SCENE_SHA: &str = "88ECE9966961110EC37D9A5563DA4999180ED6000936CFA013E7A253C586A2CE";
/// The scene is 322 KB: a download past this is not it.
const SCENE_MOST: u64 = 4 << 20;
/// `clancy.exe benchmark`'s exit when the scene was refused (`error bad_scene`).
const BAD_SCENE: i32 = 5;
/// The frame rates a proposal may aim at; 60 by default (the owner's, 2.0).
pub const TARGETS: [&str; 3] = ["30", "40", "60"];

/// Where the default scene is kept: `<home>\bench\scene\clancy-bench-scene-1.zip`.
pub fn scene_path(home: &Path) -> PathBuf {
    home.join("bench").join("scene").join("clancy-bench-scene-1.zip")
}

/// Why the default scene is not here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneError {
    /// Not published yet (its address answered 404): "my save" runs meanwhile.
    NotYet,
    /// Not fetched, or not the scene (its SHA-256 another).
    Failed(String),
}

/// The default scene, fetched where it is missing or not the scene: into a `.part`, checked by
/// its SHA-256, then named; a wrong one deleted.
pub fn ensure_scene(home: &Path, progress: &Progress) -> Result<PathBuf, SceneError> {
    let path = scene_path(home);
    if clancy_net::sha256_file(&path).is_ok_and(|s| s.eq_ignore_ascii_case(SCENE_SHA)) {
        return Ok(path);
    }
    let _ = std::fs::remove_file(&path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| SceneError::Failed(format!("{}: {e}", dir.display())))?;
    }
    let say = |text: String| {
        if let Ok(mut p) = progress.lock() {
            *p = text;
        }
    };
    let fetched = clancy_net::download_at_most(SCENE_URL, &path, SCENE_MOST, |done, _| say(format!("clancy-bench-scene-1.zip: {} KB", done >> 10)));
    if let Err(e) = fetched {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("zip.part"));
        let text = format!("{e:#}");
        return Err(if text.contains("answered 404") { SceneError::NotYet } else { SceneError::Failed(text) });
    }
    match clancy_net::sha256_file(&path) {
        Ok(sha) if sha.eq_ignore_ascii_case(SCENE_SHA) => Ok(path),
        got => {
            let _ = std::fs::remove_file(&path);
            Err(SceneError::Failed(format!("the scene's SHA-256 is {}, not {SCENE_SHA}", got.unwrap_or_default())))
        }
    }
}

/// `clancy.exe benchmark`'s own arguments (those before `--`): its result to `out`, from `scene`
/// where given.
pub fn benchmark_args(out: &Path, scene: Option<&Path>) -> Vec<String> {
    let mut a = vec!["benchmark".to_owned(), "--out".to_owned(), out.display().to_string()];
    if let Some(zip) = scene {
        a.push("--scene".to_owned());
        a.push(zip.display().to_string());
    }
    a
}

/// A benchmark's result (`key\tvalue`, from its `format` line), in its order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchResult {
    pub lines: Vec<(String, String)>,
}

impl BenchResult {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Whether it measured (`status ok`): its numbers are there.
    pub fn ok(&self) -> bool {
        self.get("status") == Some("ok")
    }
}

/// What `clancy.exe benchmark` printed: its result and the file it is in, or a refusal before
/// anything ran (`error\t<code>\t<why>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Printed {
    Result(BenchResult, Option<PathBuf>),
    Refused { code: String, why: String },
}

/// [`Printed`] from the benchmark's stdout; `None` where it printed neither (an older or a broken
/// `clancy.exe`). A result of a later format (`version` over 1) is not read.
pub fn read_printed(out: &str) -> Option<Printed> {
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r'));
    for line in lines.by_ref() {
        if let Some(rest) = line.strip_prefix("error\t") {
            let (code, why) = rest.split_once('\t').unwrap_or((rest, ""));
            return Some(Printed::Refused { code: code.to_owned(), why: why.to_owned() });
        }
        if line.starts_with("format\t") {
            let mut result = BenchResult { lines: vec![split(line)] };
            let mut file = None;
            for line in lines.by_ref() {
                let (k, v) = split(line);
                if k == "result" {
                    file = Some(PathBuf::from(v));
                } else if !k.is_empty() && k != "kept" {
                    result.lines.push((k, v));
                }
            }
            if result.get("format") != Some("clancy-benchmark") || result.get("version").and_then(|v| v.parse::<u32>().ok()).is_none_or(|v| v > 1) {
                return None;
            }
            return Some(Printed::Result(result, file));
        }
    }
    None
}

fn split(line: &str) -> (String, String) {
    let (k, v) = line.split_once('\t').unwrap_or((line, ""));
    (k.to_owned(), v.to_owned())
}

/// A proposal of `clancy.exe autoconfig`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proposal {
    pub target_fps: String,
    pub measured_fps: String,
    pub predicted_fps: String,
    pub reachable: bool,
    pub sets: Vec<Set>,
    /// Each note: its id and its words for the player.
    pub notes: Vec<(String, String)>,
}

/// An option the proposal changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Set {
    pub key: String,
    pub new: String,
    pub old: String,
    /// Not measured on a card like this one: said as an estimate.
    pub estimated: bool,
    /// What it changes in the picture.
    pub effect: String,
}

/// [`Proposal`] from `autoconfig`'s output (read from its `autoconfig\t1` line); `None` without it.
pub fn read_proposal(out: &str) -> Option<Proposal> {
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r')).skip_while(|l| *l != "autoconfig\t1");
    lines.next()?;
    let mut p = Proposal::default();
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            ["target_fps", v] => p.target_fps = (*v).to_owned(),
            ["measured_fps", v] => p.measured_fps = (*v).to_owned(),
            ["predicted_fps", v] => p.predicted_fps = (*v).to_owned(),
            ["reachable", v] => p.reachable = *v == "yes",
            ["set", key, new, old, how, _why, effect] => {
                p.sets.push(Set { key: (*key).to_owned(), new: (*new).to_owned(), old: (*old).to_owned(), estimated: *how == "estimated", effect: (*effect).to_owned() })
            }
            ["note", id, text] => p.notes.push(((*id).to_owned(), (*text).to_owned())),
            _ => {}
        }
    }
    Some(p)
}

/// `autoconfig`'s arguments: the language of its words, the result, the target, and the upscalers
/// that run here: `none` where the card maker's does not (its files not here), so that no frame
/// rate is promised from one that PLAY would not run.
pub fn autoconfig_args(lang: &str, result: &Path, target: &str, upscalers: &[&str]) -> Vec<String> {
    let ups = if upscalers.is_empty() { "none".to_owned() } else { upscalers.join(",") };
    vec![
        "--lang".to_owned(),
        crate::options::clancy_language(lang).to_owned(),
        "autoconfig".to_owned(),
        "--from".to_owned(),
        result.display().to_string(),
        "--target-fps".to_owned(),
        target.to_owned(),
        "--upscalers".to_owned(),
        ups,
    ]
}

/// The upscalers that run here, for `autoconfig`: the card maker's only (never FSR on an NVIDIA
/// card nor DLSS on another), where its files are.
pub fn upscalers_here(nvidia: bool, dlss_answers: bool, fsr: bool) -> Vec<&'static str> {
    match (nvidia, dlss_answers, fsr) {
        (true, true, _) => vec!["dlss"],
        (false, _, true) => vec!["fsr"],
        _ => Vec::new(),
    }
}

/// [`apply`]'s two lists: the launcher's own choices, and the game's options.
pub type Applied = (Vec<(&'static str, String)>, Vec<(String, String)>);

/// Words of the options a proposal never changes, whatever it says (textures, distances, levels of
/// detail, memory budgets and limits): the runtime never proposes them, and the launcher keeps
/// to it too.
const NEVER: [&str; 7] = ["texture", "lod", "distance", "budget", "stream", "imposter", "limit"];

/// A proposal's changes as the launcher keeps them: those of its own pages into its settings
/// (they are written to the game's files at each PLAY: the upscaler and its mode, the frame rate,
/// the frame generation) and the others into the game's `settings.ini` as they are. `ran`: the
/// upscaler the run had (`config.upscaler`), the family a new mode goes with; `nvidia`: the card's
/// maker, whose upscaler alone is taken (DLSS on NVIDIA, FSR elsewhere). Never a frame generation
/// but off, nor an option of [`NEVER`].
pub fn apply(sets: &[Set], s: &Settings, ran: Option<&str>, nvidia: bool) -> Applied {
    let mut ours = Vec::new();
    let mut game = Vec::new();
    let get = |key: &str| sets.iter().find(|x| x.key == key).map(|x| x.new.as_str());
    if get("upscaler").is_some() || get("upscaler_mode").is_some() {
        let (family, mode) = s.get("upscaler").split_once(' ').unwrap_or(("", ""));
        let by = get("upscaler").or(ran).unwrap_or(family);
        let mode = get("upscaler_mode").unwrap_or(mode);
        let makers = if nvidia { "dlss" } else { "fsr" };
        if by == makers && !mode.is_empty() {
            ours.push(("upscaler", format!("{by} {mode}")));
        }
    }
    for x in sets {
        let key = x.key.to_ascii_lowercase();
        match key.as_str() {
            "upscaler" | "upscaler_mode" => {}
            "frame_rate" if crate::bench::TARGETS.contains(&x.new.as_str()) || ["120", "240"].contains(&x.new.as_str()) => ours.push(("frame_rate", x.new.clone())),
            "frame_generation" if x.new == "off" => ours.push(("frame_generation", "off".to_owned())),
            "frame_rate" | "frame_generation" | "frame_generator" => {}
            _ if NEVER.iter().any(|w| key.contains(w)) => {}
            _ => game.push((x.key.clone(), x.new.clone())),
        }
    }
    (ours, game)
}

/// What a run ended with.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Measured or not (`status`), with its file and, where it measured, the proposal (or why none).
    Done { result: BenchResult, file: Option<PathBuf>, proposal: Option<Result<Proposal, String>>, scene: bool },
    /// Refused before anything ran (`game_running`, `no_space`, `bad_scene`...).
    Refused { code: String, why: String },
    /// The default scene not published yet.
    SceneNotYet,
    /// Stopped by the player.
    Stopped,
    Failed(String),
}

/// A run asked for on the page: what the thread needs.
pub struct Job {
    pub s: Settings,
    pub layer: Layer,
    pub gate: crate::dlssint8::Gate,
    /// From the default scene (else the player's save).
    pub scene: bool,
    /// `autoconfig` asked afterwards (this `clancy.exe` has it), at this target, in this language,
    /// with these upscalers.
    pub autoconfig: Option<(String, String, Vec<&'static str>)>,
    pub progress: Progress,
    pub stop: Arc<AtomicBool>,
}

/// The run of `job`, on a thread of its own: the scene, the benchmark (once more with the scene
/// fetched again where it was refused), then the proposal.
#[cfg_attr(test, allow(dead_code))]
pub fn run(job: &Job) -> Outcome {
    let home = &job.layer.home;
    let mut scene = None;
    if job.scene {
        match ensure_scene(home, &job.progress) {
            Ok(path) => scene = Some(path),
            Err(SceneError::NotYet) => return Outcome::SceneNotYet,
            Err(SceneError::Failed(why)) => return Outcome::Failed(why),
        }
    }
    let mut again = job.scene;
    loop {
        // Stopped while the scene came: nothing written, nothing started.
        if job.stop.load(Relaxed) {
            return Outcome::Stopped;
        }
        let out = home.join("benchmarks").join(format!("bench-{}.txt", crate::paths::stamp_now()));
        let _ = std::fs::create_dir_all(home.join("benchmarks"));
        let (code, stdout) = match measure(job, &benchmark_args(&out, scene.as_deref())) {
            Ok(done) => done,
            Err(e) => return Outcome::Failed(format!("{e:#}")),
        };
        if job.stop.load(Relaxed) {
            return Outcome::Stopped;
        }
        match read_printed(&stdout) {
            Some(Printed::Refused { code: c, .. }) if c == "bad_scene" && again => {
                // A scene the game would not take: fetched again, once.
                again = false;
                let _ = std::fs::remove_file(scene_path(home));
                match ensure_scene(home, &job.progress) {
                    Ok(path) => scene = Some(path),
                    Err(SceneError::NotYet) => return Outcome::SceneNotYet,
                    Err(SceneError::Failed(why)) => return Outcome::Failed(why),
                }
            }
            Some(Printed::Refused { code, why }) => return Outcome::Refused { code, why },
            Some(Printed::Result(result, file)) => {
                let file = file.or_else(|| out.is_file().then_some(out));
                let proposal = match (&job.autoconfig, &file) {
                    (Some((target, lang, ups)), Some(file)) if result.ok() => Some(propose(job, &autoconfig_args(lang, file, target, ups))),
                    _ => None,
                };
                return Outcome::Done { result, file, proposal, scene: job.scene };
            }
            None if code == Some(BAD_SCENE) => return Outcome::Failed("clancy.exe refused the scene".to_owned()),
            None => return Outcome::Failed(format!("clancy.exe benchmark ended ({code:?}) without a result; see logs\\benchmark.log")),
        }
    }
}

/// The benchmark run with `args`, stopped where the player asks (its game ends with it): its exit
/// code and stdout.
fn measure(job: &Job, args: &[String]) -> anyhow::Result<(Option<i32>, String)> {
    use std::io::Read;
    let mut child = crate::play::benchmark(&job.s, &job.layer, &job.gate, args)?;
    // The launcher closed meanwhile: the benchmark ends, and its game with it.
    crate::paths::end_with_launcher(&child);
    let mut stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no output of clancy.exe benchmark"))?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let code = loop {
        if job.stop.load(Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {}
            // Not known whether it runs: ended, so that the page is not freed over a running game.
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    Ok((code, reader.join().unwrap_or_default()))
}

/// `autoconfig` asked (a question: it writes nothing), its proposal or why there is none.
fn propose(job: &Job, args: &[String]) -> Result<Proposal, String> {
    let mut cmd = std::process::Command::new(&job.layer.exe);
    cmd.args(args).current_dir(&job.layer.home);
    for (k, v) in crate::play::helper_environment(&job.s, &job.layer) {
        cmd.env(k, v);
    }
    let out = crate::paths::question_output_within(&mut cmd, std::time::Duration::from_secs(60), 256 << 10).map_err(|e| e.to_string())?;
    read_proposal(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| String::from_utf8_lossy(&out.stderr).trim().chars().take(400).collect())
}

/// The numbers a result shows: its frame rate, 1% low, frame time at the 99th and the card's time,
/// each as printed (`None` where it has none).
pub fn figures(r: &BenchResult) -> [Option<&str>; 4] {
    [r.get("fps_avg"), r.get("fps_p1_low"), r.get("frame_ms_p99"), r.get("card_ms_avg")]
}

/// The keys of a result for the page's list of what it ran with.
pub fn ran_with(r: &BenchResult) -> HashMap<&str, &str> {
    ["resolution", "card", "config.upscaler", "config.upscaler_mode", "config.frame_rate", "config.frame_generation", "place", "scene_sha256"]
        .into_iter()
        .filter_map(|k| r.get(k).map(|v| (k, v)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESULT: &str = "D3D12 runtime: asking Windows for SDK version 616\nformat\tclancy-benchmark\nversion\t1\nstatus\tok\nfps_avg\t47.3\nfps_p1_low\t31.0\nframe_ms_p99\t29.8\ncard_ms_avg\t17.2\nresolution\t2560x1440\nconfig.upscaler\tfsr\nconfig.upscaler_mode\tquality\nplace\tdeadbeef\nshare_code\tCLB1-abc\nresult\tC:\\Clancy\\benchmarks\\bench-1.txt\n";

    #[test]
    fn a_result_is_read_from_its_format_line_with_its_file() {
        let Some(Printed::Result(r, file)) = read_printed(RESULT) else { panic!("not read") };
        assert!(r.ok());
        assert_eq!(r.lines[0], ("format".to_owned(), "clancy-benchmark".to_owned()));
        assert_eq!(figures(&r), [Some("47.3"), Some("31.0"), Some("29.8"), Some("17.2")]);
        assert_eq!(r.get("share_code"), Some("CLB1-abc"));
        assert_eq!(file.as_deref(), Some(Path::new(r"C:\Clancy\benchmarks\bench-1.txt")));
        assert_eq!(ran_with(&r).get("config.upscaler_mode"), Some(&"quality"));
        // Not measured: its status, and no numbers.
        let Some(Printed::Result(r, _)) = read_printed("format\tclancy-benchmark\nversion\t1\nstatus\tno_world\n") else { panic!("not read") };
        assert!(!r.ok());
        assert_eq!(figures(&r), [None, None, None, None]);
        // A later format, or none: not read.
        assert_eq!(read_printed("format\tclancy-benchmark\nversion\t2\nstatus\tok\n"), None);
        assert_eq!(read_printed("usage: clancy ...\n"), None);
    }

    #[test]
    fn a_refusal_is_read_with_its_code() {
        assert_eq!(
            read_printed("error\tgame_running\ta game is running\n"),
            Some(Printed::Refused { code: "game_running".into(), why: "a game is running".into() })
        );
        assert_eq!(read_printed("error\tbad_scene\n"), Some(Printed::Refused { code: "bad_scene".into(), why: String::new() }));
    }

    #[test]
    fn the_benchmark_is_asked_for_its_file_and_the_scene_only_where_chosen() {
        let out = Path::new(r"C:\Clancy\benchmarks\bench-1.txt");
        assert_eq!(benchmark_args(out, None), ["benchmark", "--out", r"C:\Clancy\benchmarks\bench-1.txt"]);
        let zip = scene_path(Path::new(r"C:\Clancy"));
        assert_eq!(zip, Path::new(r"C:\Clancy\bench\scene\clancy-bench-scene-1.zip"));
        assert_eq!(benchmark_args(out, Some(&zip))[3..], ["--scene".to_owned(), zip.display().to_string()]);
    }

    #[test]
    fn a_proposal_is_read_with_its_changes_and_notes() {
        let out = "D3D12 runtime: x\nautoconfig\t1\ntarget_fps\t60\nmeasured_fps\t47.3\npredicted_fps\t58.0\nreachable\tno\nbasis\testimated\nlimit\tgpu\n\
                   set\tshadow_quality\thigh\tultra\testimated\tgpu\tSofter shadow edges.\n\
                   set\tupscaler_mode\tbalanced\tquality\tmeasured\tgpu\tA little softer picture.\n\
                   note\tcosts_other\tThe costs were measured on an RX 7800 XT.\nnote\tshort\tIt gets to 58.\n";
        let p = read_proposal(out).unwrap();
        assert_eq!((p.target_fps.as_str(), p.measured_fps.as_str(), p.predicted_fps.as_str(), p.reachable), ("60", "47.3", "58.0", false));
        assert_eq!(p.sets.len(), 2);
        assert!(p.sets[0].estimated && !p.sets[1].estimated);
        assert_eq!(p.sets[1].effect, "A little softer picture.");
        assert_eq!(p.notes[1], ("short".to_owned(), "It gets to 58.".to_owned()));
        assert_eq!(read_proposal("set\tx\ty\tz\tmeasured\tgpu\te\n"), None);
    }

    #[test]
    fn autoconfig_is_asked_in_the_launchers_language_with_the_card_makers_upscaler() {
        let a = autoconfig_args("pt", Path::new(r"C:\b.txt"), "60", &upscalers_here(true, true, true));
        assert_eq!(a, ["--lang", "pt-BR", "autoconfig", "--from", r"C:\b.txt", "--target-fps", "60", "--upscalers", "dlss"]);
        // The maker's not here: none, never the runtime's own guess.
        assert_eq!(autoconfig_args("en", Path::new("r.txt"), "30", &[])[7..], ["--upscalers".to_owned(), "none".to_owned()]);
        assert_eq!(upscalers_here(true, false, true), Vec::<&str>::new(), "never FSR on an NVIDIA card");
        assert_eq!(upscalers_here(false, true, true), ["fsr"], "never DLSS on another card");
        assert_eq!(upscalers_here(false, false, false), Vec::<&str>::new());

    }

    #[test]
    fn a_proposal_goes_to_the_launchers_settings_or_the_games_file() {
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        let set = |key: &str, new: &str| Set { key: key.into(), new: new.into(), ..Set::default() };
        let (ours, game) = apply(&[set("upscaler_mode", "balanced"), set("shadow_quality", "high"), set("frame_rate", "60"), set("frame_generation", "off")], &s, Some("dlss"), true);
        assert_eq!(ours, [("upscaler", "dlss balanced".to_owned()), ("frame_rate", "60".to_owned()), ("frame_generation", "off".to_owned())]);
        assert_eq!(game, [("shadow_quality".to_owned(), "high".to_owned())]);
        // The upscaler and its mode both changed.
        s.set("upscaler", "game taa");
        let (ours, _) = apply(&[set("upscaler", "dlss"), set("upscaler_mode", "quality")], &s, Some("off"), true);
        assert_eq!(ours, [("upscaler", "dlss quality".to_owned())]);
        // A mode alone where the game's own ran: nothing to make of it.
        let (ours, _) = apply(&[set("upscaler_mode", "quality")], &s, Some("off"), true);
        assert!(ours.is_empty());
        // FSR kept from before on an NVIDIA card (it ran as DLSS): the new mode goes with DLSS.
        s.set("upscaler", "fsr quality");
        let (ours, _) = apply(&[set("upscaler_mode", "balanced")], &s, Some("dlss"), true);
        assert_eq!(ours, [("upscaler", "dlss balanced".to_owned())]);
        // Never another maker's upscaler, a frame generation but off, a texture, a distance or a budget.
        let (ours, game) = apply(
            &[set("upscaler", "fsr"), set("frame_generation", "2x"), set("texture_detail", "1 level down"), set("object_detail_distance", "0.5"), set("grass_lod", "low"), set("Stream_Budget", "2000"), set("frame_rate", "15")],
            &s,
            Some("dlss"),
            true,
        );
        assert!(ours.is_empty() && game.is_empty(), "{ours:?} {game:?}");
        let (ours, _) = apply(&[set("upscaler", "dlss"), set("upscaler_mode", "quality")], &s, Some("fsr"), false);
        assert!(ours.is_empty(), "never DLSS on another card");
    }
}
